//! A program that is open in the window: what is found where.

use crate::view::View;
use std::collections::{BTreeSet, HashMap};

/// Most results that a search shows.
pub const MOST_HITS: usize = 1000;

pub struct Document {
    pub view: View,
    pub warnings: Vec<String>,
    /// Start of each line of the source.
    lines: Vec<usize>,
    by_address: HashMap<u64, usize>,
    by_name: HashMap<String, usize>,
    /// Header, then what the source says before the first function.
    data: Vec<String>,
    /// Functions of `view`, by first line.
    order: Vec<usize>,
}

/// What the window shows at one time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Function(usize),
    Data,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub kind: &'static str,
    pub text: String,
    /// Where it is, in words.
    pub place: String,
    pub page: Page,
    /// Line of the page.
    pub line: Option<usize>,
}

impl Document {
    pub fn new(view: View, warnings: Vec<String>) -> Document {
        let mut lines = vec![0];
        lines.extend(view.source.match_indices('\n').map(|m| m.0 + 1).filter(|i| *i < view.source.len()));
        let by_address = view.functions.iter().enumerate().map(|(i, f)| (f.addr, i)).collect();
        let by_name = view.functions.iter().enumerate().map(|(i, f)| (f.name.clone(), i)).collect();
        let mut order: Vec<usize> = (0..view.functions.len()).filter(|&i| view.functions[i].lines.1 > 0).collect();
        order.sort_by_key(|&i| view.functions[i].lines);
        let first = order.first().map_or(lines.len(), |&i| view.functions[i].lines.0);
        let data = view.header.lines().chain([""]).chain(view.source.lines().take(first)).map(str::to_string).collect();
        Document { view, warnings, lines, by_address, by_name, data, order }
    }

    pub fn function(&self, addr: u64) -> Option<usize> {
        self.by_address.get(&addr).copied()
    }

    /// A function by the name that the C gives it, when the window can show it.
    pub fn named(&self, name: &str) -> Option<usize> {
        self.by_name.get(name).copied()
    }

    /// The function to show first.
    pub fn start(&self) -> Page {
        let main = ["main", "WinMain", "wmain", "wWinMain", "DllMain"].iter().find_map(|n| self.named(n));
        let own = |found: &str| self.view.functions.iter().position(|f| f.own && f.lines.1 > 0 && (found.is_empty() || f.found == found));
        let first = main.or_else(|| own("start-up code")).or_else(|| own("export")).or_else(|| own(""));
        first.map_or(Page::Data, Page::Function)
    }

    /// Number of lines of a page.
    pub fn length(&self, page: Page) -> usize {
        match page {
            Page::Function(f) => self.view.functions[f].lines.1,
            Page::Data => self.data.len(),
        }
    }

    pub fn line(&self, page: Page, line: usize) -> &str {
        match page {
            Page::Function(f) => self.source_line(self.view.functions[f].lines.0 + line),
            Page::Data => self.data.get(line).map_or("", String::as_str),
        }
    }

    fn source_line(&self, line: usize) -> &str {
        let Some(&start) = self.lines.get(line) else { return "" };
        let end = self.lines.get(line + 1).copied().unwrap_or(self.view.source.len());
        self.view.source[start..end].trim_end_matches(['\n', '\r'])
    }

    /// Instructions behind a line of a page.
    pub fn addresses(&self, page: Page, line: usize) -> &[u64] {
        let Page::Function(f) = page else { return &[] };
        let line = self.view.functions[f].lines.0 + line;
        self.view.links.binary_search_by_key(&line, |l| l.0).map_or(&[], |i| &self.view.links[i].1)
    }

    /// Lines of a page that come from an instruction.
    pub fn lines_of(&self, page: Page, addr: u64) -> BTreeSet<usize> {
        let Page::Function(f) = page else { return BTreeSet::new() };
        let (first, length) = self.view.functions[f].lines;
        let from = self.view.links.partition_point(|l| l.0 < first);
        let inside = self.view.links[from..].iter().take_while(|l| l.0 < first + length);
        inside.filter(|l| l.1.contains(&addr)).map(|l| l.0 - first).collect()
    }

    pub fn name(&self, page: Page) -> &str {
        match page {
            Page::Function(f) => &self.view.functions[f].name,
            Page::Data => "Data and types",
        }
    }

    /// Functions that call this one, then those that it calls: name, page when
    /// it can be shown, and address of the call.
    pub fn callers(&self, function: usize) -> Vec<(String, Option<usize>, u64)> {
        let addr = self.view.functions[function].addr;
        let calls = self.view.calls.iter().filter(|c| c.to == Some(addr));
        calls.filter_map(|c| self.function(c.from).map(|f| (self.view.functions[f].name.clone(), Some(f), c.site))).collect()
    }

    pub fn callees(&self, function: usize) -> Vec<(String, Option<usize>, u64)> {
        let addr = self.view.functions[function].addr;
        let calls = self.view.calls.iter().filter(|c| c.from == addr);
        calls.map(|c| (c.name.clone(), c.to.and_then(|t| self.function(t)), c.site)).collect()
    }

    /// The function that a line of the source belongs to.
    fn owner(&self, line: usize) -> Option<usize> {
        let after = self.order.partition_point(|&f| self.view.functions[f].lines.0 <= line);
        let f = *self.order.get(after.checked_sub(1)?)?;
        let (first, length) = self.view.functions[f].lines;
        (line < first + length).then_some(f)
    }

    /// First line of a page that contains a text.
    fn first_line(&self, page: Page, text: &str) -> Option<usize> {
        (0..self.length(page)).find(|&l| self.line(page, l).contains(text))
    }

    pub fn search(&self, wanted: &str) -> Vec<Hit> {
        let wanted = wanted.to_lowercase();
        let mut out = Vec::new();
        if wanted.trim().is_empty() {
            return out;
        }
        let matches = |t: &str| t.to_lowercase().contains(&wanted);
        for (i, f) in self.view.functions.iter().enumerate().filter(|(_, f)| f.own && matches(&f.name)) {
            out.push(Hit { kind: "function", text: f.name.clone(), place: format!("0x{:x}", f.addr), page: Page::Function(i), line: None });
        }
        for (kind, data) in [("variable", &self.view.variables), ("string", &self.view.strings)] {
            for d in data.iter().filter(|d| matches(&d.text)) {
                // Only the start: the C can cut or join strings.
                let text = d.text.trim_matches('"');
                let start: String = text.chars().take(24).collect();
                let mut used = false;
                for f in d.users.iter().filter_map(|u| self.function(*u)).filter(|&f| self.view.functions[f].lines.1 > 0) {
                    let page = Page::Function(f);
                    let place = format!("used by {}", self.view.functions[f].name);
                    out.push(Hit { kind, text: d.text.clone(), place, page, line: self.first_line(page, &start) });
                    used = true;
                }
                if !used {
                    let line = self.first_line(Page::Data, &start);
                    out.push(Hit { kind, text: d.text.clone(), place: format!("0x{:x}", d.addr), page: Page::Data, line });
                }
            }
            if out.len() > MOST_HITS {
                break;
            }
        }
        for (i, line) in self.view.source.lines().enumerate() {
            if out.len() > MOST_HITS {
                break;
            }
            if let Some(f) = Some(line).filter(|l| l.starts_with(' ') && matches(l)).and_then(|_| self.owner(i)) {
                let first = self.view.functions[f].lines.0;
                let place = format!("{}, line {}", self.view.functions[f].name, i - first + 1);
                out.push(Hit { kind: "line", text: line.trim().to_string(), place, page: Page::Function(f), line: Some(i - first) });
            }
        }
        out
    }
}
