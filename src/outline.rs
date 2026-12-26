//! What some languages keep in the program about its source: the parts that it
//! was made of, their windows with their controls, and the functions that
//! answer their events. A language pack fills it in.

use crate::image::Image;
use crate::objects::Objects;

#[derive(Debug, Clone, Default)]
pub struct Outline {
    /// Name of the project.
    pub name: String,
    pub parts: Vec<Part>,
    /// In the order of their addresses.
    pub functions: Vec<Known>,
    /// Where the code of the author is. The rest is made of tables.
    pub code: (u64, u64),
    /// Parts that have all the functions between two addresses, in order.
    pub owners: Vec<(u64, u64, String)>,
    /// Why the code itself cannot be shown, when it is not machine code.
    pub unreadable: Option<String>,
    /// The classes that the code uses.
    pub objects: Objects,
}

/// A file of the source.
#[derive(Debug, Clone, Default)]
pub struct Part {
    pub name: String,
    /// `form`, `module` and so on.
    pub kind: &'static str,
    /// The window, when it has one.
    pub window: Option<Control>,
}

#[derive(Debug, Clone, Default)]
pub struct Control {
    pub name: String,
    pub kind: String,
    /// What the code calls it by in its form.
    pub number: u8,
    /// Position among the controls that share the same name.
    pub index: Option<u16>,
    /// An item of a menu.
    pub menu: bool,
    /// The text that the user sees, and the keys that do the same.
    pub text: String,
    pub keys: Option<String>,
    /// Names and values, as the reader sees them.
    pub properties: Vec<(String, String)>,
    pub handlers: Vec<Handler>,
    pub children: Vec<Control>,
}

/// An event, and the function that answers it.
#[derive(Debug, Clone)]
pub struct Handler {
    pub event: String,
    /// Nothing when the function is not machine code.
    pub function: Option<u64>,
    /// Only a part of the function is about this event.
    pub part: bool,
}

/// A function that the program describes.
#[derive(Debug, Clone)]
pub struct Known {
    pub addr: u64,
    pub name: String,
    /// What it does for the program, told to the reader.
    pub role: String,
}

/// A line of the description of a window.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub text: String,
    /// The function that the line is about. Its name ends the line.
    pub function: Option<u64>,
}

impl Line {
    /// The whole line. `name` gives the function at an address.
    pub fn write(&self, name: &dyn Fn(u64) -> String) -> String {
        match self.function {
            Some(f) => format!("{} {}", self.text, name(f)),
            None => self.text.clone(),
        }
    }
}

/// Pages one after the other, with a blank line between them.
pub fn text(pages: &[(String, Vec<Line>)], name: &dyn Fn(u64) -> String) -> String {
    let page = |(_, lines): &(String, Vec<Line>)| lines.iter().map(|l| l.write(name) + "\n").collect::<String>();
    pages.iter().map(page).collect::<Vec<String>>().join("\n")
}

impl Outline {
    pub fn known(&self, addr: u64) -> Option<&Known> {
        let at = self.functions.binary_search_by_key(&addr, |k| k.addr).ok()?;
        Some(&self.functions[at])
    }

    /// Whether an address can be the start of a function of the author.
    pub fn has_code(&self, addr: u64) -> bool {
        (self.code.0..self.code.1).contains(&addr)
    }

    /// Name of the part that a function comes from.
    pub fn owner(&self, addr: u64) -> Option<&str> {
        let i = self.owners.partition_point(|o| o.0 <= addr).checked_sub(1)?;
        let (_, end, name) = &self.owners[i];
        (addr < *end).then_some(name)
    }

    pub fn windows(&self) -> impl Iterator<Item = (&Part, &Control)> {
        self.parts.iter().filter_map(|p| Some((p, p.window.as_ref()?)))
    }

    /// What to show, each page with its title: the names of the parts by kind,
    /// then the windows.
    pub fn pages(&self) -> Vec<(String, Vec<Line>)> {
        let title = if self.name.is_empty() { "Windows of the program".to_string() } else { format!("Project {}", self.name) };
        let mut parts = vec![title.clone()];
        let mut kinds: Vec<&str> = Vec::new();
        for p in self.parts.iter() {
            if !kinds.contains(&p.kind) {
                kinds.push(p.kind);
            }
        }
        for kind in kinds {
            let names: Vec<&str> = self.parts.iter().filter(|p| p.kind == kind).map(|p| p.name.as_str()).collect();
            parts.push(format!("    {kind}: {}", names.join(", ")));
        }
        let parts = parts.into_iter().map(|text| Line { text, function: None }).collect();
        let first = (if self.name.is_empty() { title } else { self.name.clone() }, parts);
        std::iter::once(first).chain(self.windows().map(|(p, w)| (p.title(), w.lines()))).collect()
    }

    /// Whether the program has something that this module can describe.
    pub fn of(image: &Image) -> Option<Outline> {
        crate::packs::select(image).0.outline(image)
    }
}

impl Part {
    /// Its name, with its kind when the name can be a number.
    fn title(&self) -> String {
        if ["dialog", "menu"].contains(&self.kind) { format!("{} {}", self.kind, self.name) } else { self.name.clone() }
    }
}

impl Control {
    /// The name with the position, for controls that share it.
    pub fn full_name(&self) -> String {
        match self.index {
            Some(i) => format!("{}({i})", self.name),
            None => self.name.clone(),
        }
    }

    /// This control and all those inside, from top to bottom.
    pub fn all(&self) -> Vec<&Control> {
        let (mut out, mut waiting) = (Vec::new(), vec![self]);
        while let Some(c) = waiting.pop() {
            out.push(c);
            waiting.extend(c.children.iter().rev());
        }
        out
    }

    /// The control as text, one line for each fact.
    pub fn lines(&self) -> Vec<Line> {
        let mut out = Vec::new();
        let mut waiting = vec![(self, 0)];
        while let Some((c, depth)) = waiting.pop() {
            let margin = "    ".repeat(depth);
            let mut add = |text: String, function| out.push(Line { text: format!("{margin}{text}"), function });
            add(format!("{} {}", c.kind, c.full_name()).trim_end().to_string(), None);
            for (property, value) in &c.properties {
                add(format!("    {property} = {value}"), None);
            }
            for h in &c.handlers {
                let unknown = match h.function {
                    None => " code that is not read",
                    Some(_) if h.part => " part of",
                    Some(_) => "",
                };
                add(format!("    on {}:{unknown}", h.event), h.function);
            }
            waiting.extend(c.children.iter().rev().map(|child| (child, depth + 1)));
        }
        out
    }
}

/// Text between quotes, on one line.
pub fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '"' | '\\' => out.extend(['\\', c]),
            c if c.is_control() => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out + "\""
}
