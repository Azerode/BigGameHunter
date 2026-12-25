//! A program that is open in the window: what is found where.

use super::code;
use super::edit::Rename;
use crate::view::{ItemKind, ShownItem, View};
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
    /// Functions of a .NET program that each instruction calls.
    by_site: HashMap<u64, Vec<usize>>,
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

/// Number of spaces at the start of a line.
fn indent(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// The name that the source uses for a method: the last part of the full one,
/// or its class for what makes an object.
fn short_name(name: &str) -> &str {
    if let Some(class) = name.strip_suffix("..ctor") {
        let class = class.rsplit('.').next().unwrap_or(class);
        return class.split('`').next().unwrap_or(class);
    }
    let short = name.rsplit('.').next().unwrap_or(name);
    ["get_", "set_", "add_", "remove_"].iter().find_map(|p| short.strip_prefix(p)).unwrap_or(short)
}

/// Methods by the last part of their name, when only one has it.
fn short_names(view: &View) -> HashMap<String, usize> {
    let mut out: HashMap<String, Option<usize>> = HashMap::new();
    for (i, f) in view.functions.iter().enumerate() {
        let short = short_name(&f.name);
        let place = |i: usize| view.functions[i].lines;
        // The two methods of a property are at the same place.
        out.entry(short.to_string()).and_modify(|o| *o = o.filter(|o| place(*o) == place(i))).or_insert(Some(i));
    }
    out.into_iter().filter_map(|(name, i)| Some((name, i?))).collect()
}

impl Document {
    pub fn new(view: View, warnings: Vec<String>) -> Document {
        let mut lines = vec![0];
        lines.extend(view.source.match_indices('\n').map(|m| m.0 + 1).filter(|i| *i < view.source.len()));
        let by_address: HashMap<u64, usize> = view.functions.iter().enumerate().map(|(i, f)| (f.addr, i)).collect();
        let by_name = if view.managed { short_names(&view) } else { view.functions.iter().enumerate().map(|(i, f)| (f.name.clone(), i)).collect() };
        let mut by_site: HashMap<u64, Vec<usize>> = HashMap::new();
        for c in view.calls.iter().filter(|_| view.managed) {
            by_site.entry(c.site).or_default().extend(c.to.and_then(|t| by_address.get(&t)));
        }
        let mut order: Vec<usize> = (0..view.functions.len()).filter(|&i| view.functions[i].lines.1 > 0).collect();
        order.sort_by_key(|&i| view.functions[i].lines);
        let first = order.first().map_or(lines.len(), |&i| view.functions[i].lines.0);
        let data = if view.managed {
            view.source.lines().map(str::to_string).collect()
        } else {
            view.header.lines().chain([""]).chain(view.source.lines().take(first)).map(str::to_string).collect()
        };
        Document { view, warnings, lines, by_address, by_name, by_site, data, order }
    }

    pub fn function(&self, addr: u64) -> Option<usize> {
        self.by_address.get(&addr).copied()
    }

    /// A function by the name that the C gives it, when the window can show it.
    pub fn named(&self, name: &str) -> Option<usize> {
        self.by_name.get(name).copied()
    }

    /// The function that a name in a line leads to.
    pub fn target(&self, page: Page, line: usize, name: &str) -> Option<usize> {
        let sites = self.addresses(page, line);
        if !self.view.managed || sites.is_empty() {
            return self.named(name);
        }
        // Many methods have the same name, so what the line calls decides.
        let called = sites.iter().filter_map(|s| self.by_site.get(s)).flatten().copied();
        called.into_iter().find(|&f| short_name(&self.view.functions[f].name) == name)
    }

    /// The function to show first.
    pub fn start(&self) -> Page {
        let main = ["main", "WinMain", "wmain", "wWinMain", "DllMain"].iter().find_map(|n| self.named(n));
        let own = |found: &str| self.view.functions.iter().position(|f| f.own && f.lines.1 > 0 && (found.is_empty() || f.found == found));
        let main = main.or_else(|| own("entry point").filter(|_| self.view.managed));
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
            Page::Function(f) => {
                let first = self.view.functions[f].lines.0;
                let text = self.source_line(first + line);
                // What is inside a class starts at the left here.
                let deep = if self.view.managed { indent(self.source_line(first)) } else { 0 };
                &text[deep.min(indent(text))..]
            }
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
        let line = match page {
            Page::Function(f) => self.view.functions[f].lines.0 + line,
            Page::Data if self.view.managed => line,
            Page::Data => return &[],
        };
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

    /// Titles of the groups that a function is in.
    pub fn features(&self, addr: u64) -> Vec<&str> {
        let mine = self.view.features.iter().filter(|g| g.members.iter().any(|m| m.addr == addr));
        mine.map(|g| g.title.as_str()).collect()
    }

    pub fn name(&self, page: Page) -> &str {
        match page {
            Page::Function(f) => &self.view.functions[f].name,
            Page::Data => self.everything(),
        }
    }

    /// The name of the page that is not about one function.
    pub fn everything(&self) -> &'static str {
        if self.view.managed { "Whole program" } else { "Data and types" }
    }

    /// First line of the C of a function, without its comments.
    fn signature(&self, function: usize) -> impl Iterator<Item = &str> {
        let page = Page::Function(function);
        (0..self.length(page)).map(move |l| self.line(page, l)).skip_while(|l| l.starts_with("//")).take_while(|l| *l != "{")
    }

    pub fn prototype(&self, function: usize) -> Option<String> {
        let text = self.signature(function).collect::<Vec<_>>().join(" ");
        Some(text).filter(|t| !t.is_empty())
    }

    /// Whether a name belongs to a parameter.
    pub fn is_parameter(&self, function: usize, name: &str) -> bool {
        self.signature(function).any(|l| code::parts(l, &|_| false).iter().any(|p| p.1 == name))
    }

    /// The declaration of a global variable, as the header gives it.
    pub fn global(&self, name: &str) -> Option<String> {
        let lines = self.data.iter().filter_map(|l| l.strip_prefix("extern "));
        let mut mine = lines.filter(|l| code::parts(l, &|_| false).iter().any(|p| p.1 == name));
        mine.next().map(|l| l.trim_end_matches(';').to_string())
    }

    /// Where a comment about a line goes: its instruction, or the function.
    pub fn commented(&self, page: Page, line: usize, known: impl Fn(u64) -> bool) -> Option<u64> {
        if self.view.managed {
            return self.commented_item(page, line, known);
        }
        let Page::Function(f) = page else { return None };
        // A line without instructions, such as a comment, leads to the next one.
        let at = (line..self.length(page)).map(|l| self.addresses(page, l)).find(|a| !a.is_empty());
        let head = (0..=line).all(|l| self.line(page, l).starts_with("//"));
        match at {
            Some(a) if !head => a.iter().copied().find(|a| known(*a)).or(a.first().copied()),
            _ => Some(self.view.functions[f].addr),
        }
    }

    /// The line of the source, counted from 0, behind a line of a page of a
    /// .NET program.
    fn source_place(&self, page: Page, line: usize) -> usize {
        match page {
            Page::Function(f) => self.view.functions[f].lines.0 + line,
            Page::Data => line,
        }
    }

    /// What a name in a line of a .NET program stands for. Many members share
    /// a name, so what the line declares or uses decides.
    pub fn item(&self, page: Page, line: usize, name: &str) -> Option<&ShownItem> {
        let name = name.trim_start_matches('@');
        let all: Vec<&ShownItem> = self.view.items.iter().filter(|i| i.name == name).collect();
        let place = self.source_place(page, line) as u64;
        let sites = self.addresses(page, line);
        let declared = || all.iter().find(|i| i.line == Some(place));
        let used = || all.iter().find(|i| i.uses.iter().any(|u| sites.contains(u)));
        declared().or_else(used).or(all.first().filter(|_| all.len() == 1)).copied()
    }

    /// The method that a line of a .NET program belongs to.
    pub fn method(&self, page: Page, line: usize) -> Option<usize> {
        match page {
            Page::Function(f) => Some(f),
            Page::Data => self.owner(line),
        }
    }

    /// Whether a method of a .NET program has a variable of this name.
    pub fn has_local(&self, function: usize, name: &str) -> bool {
        let addr = self.view.functions[function].addr;
        self.view.locals.iter().any(|l| l.0 == addr && l.1.iter().any(|n| n == name))
    }

    /// What a method of a .NET program is a part of: itself, or a property.
    pub fn whole_item(&self, function: usize) -> Option<&ShownItem> {
        let f = &self.view.functions[function];
        let itself = self.view.items.iter().find(|i| i.addr == f.addr);
        let inside = |i: &&ShownItem| i.name == short_name(&f.name) && i.line.is_some_and(|l| (f.lines.0..f.lines.0 + f.lines.1).contains(&(l as usize)));
        itself.or_else(|| self.view.items.iter().find(inside))
    }

    /// Where a comment about a line of a .NET program goes: what it declares,
    /// its instruction, or the method.
    fn commented_item(&self, page: Page, line: usize, known: impl Fn(u64) -> bool) -> Option<u64> {
        let line = (line..self.length(page)).find(|l| !self.line(page, *l).trim_start().starts_with("//"))?;
        let place = self.source_place(page, line) as u64;
        let declared = self.view.items.iter().filter(|i| i.line == Some(place)).map(|i| i.addr);
        let all: Vec<u64> = declared.chain(self.addresses(page, line).iter().copied()).collect();
        let method = || if let Page::Function(f) = page { Some(self.view.functions[f].addr) } else { None };
        all.iter().copied().find(|a| known(*a)).or(all.first().copied()).or_else(method)
    }

    /// The same program where something has another name, until the analysis
    /// says the same.
    pub fn renamed(self, change: &Rename) -> Document {
        let Document { mut view, warnings, .. } = self;
        let (old, new) = (&change.old, &change.new);
        let lines = change.function.map(|a| view.functions.iter().find(|f| f.addr == a).map_or((0, 0), |f| f.lines));
        let rename = |text: &str| {
            let mut out = String::with_capacity(text.len());
            for line in text.lines() {
                if line.contains(old.as_str()) { out.push_str(&code::renamed(line, old, new)) } else { out.push_str(line) }
                out.push('\n');
            }
            out
        };
        if let Some((first, count)) = lines {
            let mut starts = vec![0];
            starts.extend(view.source.match_indices('\n').map(|m| m.0 + 1));
            let at = |l: usize| starts.get(l).copied().unwrap_or(view.source.len());
            let (from, to) = (at(first), at(first + count));
            let middle = rename(&view.source[from..to]);
            view.source.replace_range(from..to, &middle);
        } else {
            view.source = rename(&view.source);
            view.header = rename(&view.header);
            let note = format!("  ; {old}");
            for f in &mut view.functions {
                for i in f.code.iter_mut().filter(|i| i.text.ends_with(&note)) {
                    i.text.truncate(i.text.len() - old.len());
                    i.text.push_str(new);
                }
            }
            let names = view.functions.iter_mut().map(|f| &mut f.name);
            let names = names.chain(view.variables.iter_mut().map(|v| &mut v.text)).chain(view.calls.iter_mut().map(|c| &mut c.name));
            names.filter(|n| *n == old).for_each(|n| n.clone_from(new));
        }
        Document::new(view, warnings)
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
        for i in self.view.items.iter().filter(|i| matches(&i.name)) {
            // Those with code are already there.
            if let Some(line) = i.line.filter(|_| self.function(i.addr).is_none()) {
                let kind = if i.kind == ItemKind::Type { "type" } else { "member" };
                out.push(Hit { kind, text: i.name.clone(), place: format!("0x{:x}", i.addr), page: Page::Data, line: Some(line as usize) });
            }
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
