//! Writes the classes for the reader: first the whole hierarchy, then one page
//! for each class.

use super::{Class, Classes, Kind, Slot};
use crate::model::Program;
use crate::outline::Line;
use std::collections::{BTreeMap, HashSet};

/// The pages, each with its title.
pub fn pages(program: &Program) -> Vec<(String, Vec<Line>)> {
    let classes = &program.classes;
    if classes.list.is_empty() {
        return Vec::new();
    }
    let mut functions: BTreeMap<usize, Vec<(Kind, u64)>> = BTreeMap::new();
    for (addr, m) in &classes.methods {
        functions.entry(m.class).or_default().push((m.kind, *addr));
    }
    let mut order: Vec<usize> = (0..classes.list.len()).collect();
    order.sort_by_key(|c| classes.list[*c].name.as_str());
    let w = Writer { program, classes, functions };
    let first = ("Hierarchy".to_string(), w.hierarchy(&order));
    std::iter::once(first).chain(order.iter().filter(|c| !classes.list[**c].elsewhere).map(|c| (classes.list[*c].name.clone(), w.page(*c)))).collect()
}

/// The first line of the page of each class, by name.
pub(super) fn headings(program: &Program) -> BTreeMap<&str, String> {
    let w = Writer { program, classes: &program.classes, functions: BTreeMap::new() };
    program.classes.list.iter().map(|c| (c.name.as_str(), w.heading(c))).collect()
}

struct Writer<'a> {
    program: &'a Program,
    classes: &'a Classes,
    functions: BTreeMap<usize, Vec<(Kind, u64)>>,
}

fn plain(text: String) -> Line {
    Line { text, function: None }
}

impl Writer<'_> {
    /// Each class under the ones that it is based on.
    fn hierarchy(&self, order: &[usize]) -> Vec<Line> {
        /// A class can be under several others, and those too.
        const LONGEST: usize = 200_000;
        let mut children: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for &c in order {
            for b in &self.classes.list[c].bases {
                let list = children.entry(b.class).or_default();
                if !list.contains(&c) {
                    list.push(c);
                }
            }
        }
        let mut out = vec![plain("Classes, each one under those that it is based on".into())];
        let mut written: HashSet<usize> = HashSet::new();
        let mut stack: Vec<(usize, usize)> = order.iter().rev().filter(|c| self.classes.list[**c].bases.is_empty()).map(|c| (*c, 1)).collect();
        while let Some((c, depth)) = stack.pop().filter(|_| out.len() < LONGEST) {
            let class = &self.classes.list[c];
            let mut text = format!("{}{}", "    ".repeat(depth), class.name);
            if class.elsewhere {
                text.push_str(" (of a library)");
            }
            let below = children.get(&c).map_or(&[][..], Vec::as_slice);
            // Those below were written the first time.
            if !written.insert(c) && !below.is_empty() {
                text.push_str(" (see above)");
            } else if depth < 50 {
                stack.extend(below.iter().rev().map(|b| (*b, depth + 1)));
            }
            out.push(plain(text));
        }
        out
    }

    fn page(&self, c: usize) -> Vec<Line> {
        let class = &self.classes.list[c];
        let mut out = vec![plain(self.heading(class))];
        let own = self.functions.get(&c).map_or(&[][..], Vec::as_slice);
        for (kind, title) in [(Kind::Constructor, "Creates it:"), (Kind::Destructor, "Destroys it:"), (Kind::Deleter, "Destroys it and gives its memory back:")] {
            let mut found: Vec<u64> = own.iter().filter(|f| f.0 == kind).map(|f| f.1).collect();
            if kind == Kind::Constructor {
                found.extend(self.named_constructors(class));
                found.sort_unstable();
                found.dedup();
            }
            out.extend(found.into_iter().map(|f| Line { text: format!("    {title}"), function: Some(f) }));
        }
        for (table, t) in class.tables.iter().enumerate() {
            if t.address == 0 {
                out.push(plain("    Virtual methods, seen in the classes based on it".into()));
                out.extend(self.classes.labels(c, table).iter().enumerate().map(|(i, l)| plain(format!("        {i}: {l}"))));
                continue;
            }
            let place = if t.offset == 0 { String::new() } else { format!(", for its part at +{}", t.offset) };
            out.push(plain(format!("    Virtual methods{place} (table at 0x{:x})", t.address)));
            for (i, s) in t.slots.iter().enumerate().skip(self.classes.words.len()) {
                out.push(self.slot(c, t.offset, i, s));
            }
        }
        out
    }

    /// Constructors that only the symbols tell.
    fn named_constructors<'a>(&'a self, class: &'a Class) -> impl Iterator<Item = u64> + 'a {
        let name = format!("{}_constructor", class.short);
        let known = &self.classes.methods;
        let named = move |f: &&crate::model::Function| f.forwards.is_none() && !known.contains_key(&f.addr) && f.name == name;
        self.program.functions.values().filter(move |f| class.short.len() < f.name.len()).filter(named).map(|f| f.addr)
    }

    fn heading(&self, class: &Class) -> String {
        let bases = class.bases.iter().map(|b| {
            let place = match b.offset {
                Some(0) => String::new(),
                Some(at) => format!(" (at +{at})"),
                None => " (at a place that changes)".into(),
            };
            let words = [(!b.public, "private "), (b.shared, "virtual ")].iter().filter(|w| w.0).map(|w| w.1).collect::<String>();
            format!("{words}{}{place}", self.classes.list[b.class].name)
        });
        let bases: Vec<String> = bases.collect();
        let start = if bases.is_empty() { String::new() } else { format!(" : {}", bases.join(", ")) };
        format!("class {}{start}", class.name)
    }

    fn slot(&self, c: usize, offset: i64, position: usize, s: &Slot) -> Line {
        let start = format!("        {}", position - self.classes.words.len());
        match s {
            Slot::Abstract => plain(format!("{start}: abstract, left to the classes based on this one")),
            Slot::Empty => plain(format!("{start}: none")),
            Slot::Import(name) => plain(format!("{start}: {} (of a library)", self.program.pack.readable(name).map_or(name.clone(), |r| r.1))),
            Slot::Code(a) => {
                let (root, _) = self.classes.origin(c, offset, position);
                let owner = self.classes.methods.get(a).map(|m| m.class);
                let from = match owner {
                    Some(o) if o != c => format!(", from {}", self.classes.list[o].name),
                    None if self.program.raw_name(*a).is_none() => ", also used by other classes".into(),
                    None => String::new(),
                    _ if root != c => format!(", replaces that of {}", self.classes.list[root].name),
                    _ => String::new(),
                };
                Line { text: format!("{start}{from}:"), function: self.program.functions.contains_key(a).then_some(*a) }
            }
        }
    }
}
