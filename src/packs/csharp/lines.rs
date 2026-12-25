//! The text of the result, line by line, with the instructions behind each.

use crate::decompile::Link;

/// Comes before the addresses of a line inside a text. Texts of the program
/// never have it as such.
const MARK: char = '\u{1}';

#[derive(Default)]
pub struct Lines {
    pub text: String,
    /// Number of lines so far.
    pub count: usize,
    pub links: Vec<Link>,
    /// Address, first line and number of lines of each method.
    pub methods: Vec<(u64, usize, usize)>,
    /// Address and line of what else has a name: types, fields, properties.
    pub items: Vec<(u64, usize)>,
    pub indent: usize,
}

impl Lines {
    /// Adds a text of one or more lines.
    pub fn push(&mut self, text: &str, mut addresses: Vec<u64>) {
        addresses.sort_unstable();
        addresses.dedup();
        for (i, line) in text.split('\n').enumerate() {
            let (line, marks) = line.split_once(MARK).unwrap_or((line, ""));
            if !line.is_empty() {
                self.text.extend(std::iter::repeat_n("    ", self.indent));
                self.text.push_str(line);
            }
            self.text.push('\n');
            self.count += 1;
            if i > 0 {
                addresses = marks.split(' ').filter_map(|a| u64::from_str_radix(a, 16).ok()).collect();
            }
            if !addresses.is_empty() {
                self.links.push(Link { line: self.count, addresses: std::mem::take(&mut addresses) });
            }
        }
    }

    /// The lines as one text for `push`, which finds the instructions of each
    /// again.
    pub fn marked(&self, margin: &str) -> String {
        let mut links = self.links.iter().peekable();
        let mut out = String::new();
        for (i, line) in self.text.lines().enumerate() {
            if !line.is_empty() {
                out.push_str(margin);
                out.push_str(line);
            }
            while let Some(l) = links.next_if(|l| l.line == i + 1) {
                out.push(MARK);
                out.push_str(&l.addresses.iter().map(|a| format!("{a:x}")).collect::<Vec<_>>().join(" "));
            }
            out.push('\n');
        }
        out
    }

    /// The next line gives its name to what is known by this address.
    pub fn names(&mut self, address: u64) {
        self.items.push((address, self.count));
    }

    pub fn line(&mut self, text: &str) {
        self.push(text, Vec::new());
    }

    /// An empty line, except at the start of a block.
    pub fn space(&mut self) {
        if !self.text.is_empty() && !self.text.ends_with("{\n") && !self.text.ends_with("\n\n") {
            self.line("");
        }
    }

    pub fn open(&mut self) {
        self.line("{");
        self.indent += 1;
    }

    pub fn close(&mut self, end: &str) {
        self.indent -= 1;
        self.line(&format!("}}{end}"));
    }

    /// Adds other lines, further to the right.
    pub fn append(&mut self, other: Lines) {
        let start = self.count;
        self.methods.extend(other.methods.iter().map(|m| (m.0, m.1 + start, m.2)));
        self.items.extend(other.items.iter().map(|i| (i.0, i.1 + start)));
        for line in other.text.lines() {
            self.line(line);
        }
        self.links.extend(other.links.into_iter().map(|l| Link { line: l.line + start, ..l }));
    }
}
