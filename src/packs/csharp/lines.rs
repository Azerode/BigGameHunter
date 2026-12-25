//! The text of the result, line by line, with the instructions behind each.

use crate::decompile::Link;

#[derive(Default)]
pub struct Lines {
    pub text: String,
    /// Number of lines so far.
    pub count: usize,
    pub links: Vec<Link>,
    /// Address, first line and number of lines of each method.
    pub methods: Vec<(u64, usize, usize)>,
    pub indent: usize,
}

impl Lines {
    /// Adds a text of one or more lines.
    pub fn push(&mut self, text: &str, mut addresses: Vec<u64>) {
        addresses.sort_unstable();
        addresses.dedup();
        for (i, line) in text.split('\n').enumerate() {
            if !line.is_empty() {
                self.text.extend(std::iter::repeat_n("    ", self.indent));
                self.text.push_str(line);
            }
            self.text.push('\n');
            self.count += 1;
            if i == 0 && !addresses.is_empty() {
                self.links.push(Link { line: self.count, addresses: std::mem::take(&mut addresses) });
            }
        }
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
        for line in other.text.lines() {
            self.line(line);
        }
        self.links.extend(other.links.into_iter().map(|l| Link { line: l.line + start, ..l }));
    }
}
