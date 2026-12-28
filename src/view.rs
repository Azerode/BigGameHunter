//! Everything the window shows about a program, as the restricted process
//! sends it. That process may have been taken over by the file under study, so
//! `decode` accepts nothing that would break the window.

use bgh::features::{Feature, Member};
use bgh::outline::Line;

/// Announces the format, so that two versions never mix.
const MAGIC: &[u8] = b"BGH view 9\n";

#[derive(Debug, Default, PartialEq)]
pub struct View {
    /// Size and hash of the program, for a new project.
    pub program: (u64, u64),
    /// A .NET program: the functions are inside classes, and the source has
    /// everything.
    pub managed: bool,
    /// What `bgh identify` says.
    pub summary: String,
    pub functions: Vec<ShownFunction>,
    pub source: String,
    pub header: String,
    /// Lines of the source, counted from 0, in order, and their instructions.
    pub links: Vec<(usize, Vec<u64>)>,
    pub strings: Vec<ShownData>,
    pub variables: Vec<ShownData>,
    pub calls: Vec<ShownCall>,
    /// What has a name in a .NET program.
    pub items: Vec<ShownItem>,
    /// The variables of each function of a .NET program.
    pub locals: Vec<(u64, Vec<String>)>,
    pub features: Vec<Feature>,
    pub triggers: Vec<Finding>,
    /// Behaviours, traces and texts that the program hides.
    pub behaviours: Vec<Finding>,
    /// The parts and the windows that the program describes, with a title.
    pub forms: Vec<(String, Vec<Line>)>,
    /// The classes, in the same way.
    pub classes: Vec<(String, Vec<Line>)>,
    /// The functions by class, by name.
    pub groups: Vec<ShownGroup>,
}

/// A class, or what the language has instead, and its functions.
#[derive(Debug, Default, PartialEq)]
pub struct ShownGroup {
    /// As the author wrote it.
    pub name: String,
    /// What the names of its functions start with.
    pub short: String,
    /// What to say above its functions.
    pub about: String,
    /// First line in the source and number of lines, when the source has the
    /// whole class in one place.
    pub lines: (usize, usize),
    pub members: Vec<u64>,
}

/// A menu item, a button or another start of a feature. Also the evidence of a
/// behaviour, or a trace.
#[derive(Debug, Default, PartialEq)]
pub struct Finding {
    pub id: String,
    pub group: String,
    pub title: String,
    /// Says more about the group, or about this one.
    pub note: String,
    /// Functions and instructions where its code starts.
    pub places: Vec<(u64, u64)>,
}

#[derive(Debug, Default, PartialEq)]
pub struct ShownFunction {
    pub addr: u64,
    pub name: String,
    pub found: String,
    /// Not from a library or the compiler.
    pub own: bool,
    /// First line in the source and number of lines, when it has some.
    pub lines: (usize, usize),
    pub code: Vec<ShownInsn>,
}

#[derive(Debug, Default, PartialEq)]
pub struct ShownInsn {
    pub addr: u64,
    pub text: String,
    /// Another function that it leads to.
    pub target: Option<u64>,
}

/// A string or a variable, and the functions that use it.
#[derive(Debug, Default, PartialEq)]
pub struct ShownData {
    pub addr: u64,
    pub text: String,
    pub users: Vec<u64>,
}

#[derive(Debug, Default, PartialEq)]
pub struct ShownCall {
    pub from: u64,
    pub site: u64,
    pub name: String,
    pub to: Option<u64>,
}

/// A type, a method or another member that the user can name.
#[derive(Debug, Default, PartialEq)]
pub struct ShownItem {
    pub addr: u64,
    /// The word that decisions about it start with.
    pub kind: ItemKind,
    /// As the source shows it.
    pub name: String,
    /// The line that declares it, counted from 0.
    pub line: Option<u64>,
    /// Instructions that use it.
    pub uses: Vec<u64>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub enum ItemKind {
    #[default]
    Function,
    Variable,
    Type,
}

struct Writer(Vec<u8>);

impl Writer {
    fn number(&mut self, n: u64) {
        self.0.extend(n.to_le_bytes());
    }

    fn text(&mut self, t: &str) {
        self.number(t.len() as u64);
        self.0.extend(t.as_bytes());
    }

    fn option(&mut self, n: Option<u64>) {
        self.0.push(u8::from(n.is_some()));
        self.number(n.unwrap_or(0));
    }

    fn list<T>(&mut self, items: &[T], mut write: impl FnMut(&mut Writer, &T)) {
        self.number(items.len() as u64);
        items.iter().for_each(|i| write(self, i));
    }
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn number(&mut self) -> Option<u64> {
        let (n, rest) = self.0.split_first_chunk::<8>()?;
        self.0 = rest;
        Some(u64::from_le_bytes(*n))
    }

    fn size(&mut self) -> Option<usize> {
        usize::try_from(self.number()?).ok()
    }

    fn flag(&mut self) -> Option<bool> {
        let (f, rest) = self.0.split_first()?;
        self.0 = rest;
        (*f < 2).then_some(*f == 1)
    }

    fn kind(&mut self) -> Option<ItemKind> {
        let (kind, rest) = self.0.split_first()?;
        self.0 = rest;
        [ItemKind::Function, ItemKind::Variable, ItemKind::Type].into_iter().find(|k| *k as u8 == *kind)
    }

    /// Characters that move the text around or cannot be drawn are replaced.
    fn text(&mut self) -> Option<String> {
        let size = self.size()?;
        let (text, rest) = self.0.split_at_checked(size)?;
        self.0 = rest;
        let hidden = |c: char| c.is_control() && c != '\n' || matches!(c, '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
        Some(String::from_utf8_lossy(text).chars().map(|c| if hidden(c) { '\u{fffd}' } else { c }).collect())
    }

    fn option(&mut self) -> Option<Option<u64>> {
        let (some, n) = (self.flag()?, self.number()?);
        Some(some.then_some(n))
    }

    /// Never reserves memory for what a wrong length announces.
    fn list<T>(&mut self, mut read: impl FnMut(&mut Self) -> Option<T>) -> Option<Vec<T>> {
        let count = self.size()?;
        let mut out = Vec::new();
        for _ in 0..count {
            out.push(read(self)?);
        }
        Some(out)
    }
}

impl View {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer(MAGIC.to_vec());
        w.number(self.program.0);
        w.number(self.program.1);
        w.0.push(u8::from(self.managed));
        for t in [&self.summary, &self.source, &self.header] {
            w.text(t);
        }
        w.list(&self.functions, |w, f| {
            w.number(f.addr);
            w.text(&f.name);
            w.text(&f.found);
            w.0.push(u8::from(f.own));
            w.number(f.lines.0 as u64);
            w.number(f.lines.1 as u64);
            w.list(&f.code, |w, i| {
                w.number(i.addr);
                w.text(&i.text);
                w.option(i.target);
            });
        });
        w.list(&self.links, |w, l| {
            w.number(l.0 as u64);
            w.list(&l.1, |w, a| w.number(*a));
        });
        for data in [&self.strings, &self.variables] {
            w.list(data, |w, d| {
                w.number(d.addr);
                w.text(&d.text);
                w.list(&d.users, |w, a| w.number(*a));
            });
        }
        w.list(&self.calls, |w, c| {
            w.number(c.from);
            w.number(c.site);
            w.text(&c.name);
            w.option(c.to);
        });
        w.list(&self.items, |w, i| {
            w.number(i.addr);
            w.0.push(i.kind as u8);
            w.text(&i.name);
            w.option(i.line);
            w.list(&i.uses, |w, a| w.number(*a));
        });
        w.list(&self.locals, |w, l| {
            w.number(l.0);
            w.list(&l.1, |w, n| w.text(n));
        });
        w.list(&self.features, |w, g| {
            w.text(&g.id);
            w.text(&g.title);
            w.list(&g.members, |w, m| {
                w.number(m.addr);
                w.0.push(u8::from(m.deduced));
                w.list(&m.evidence, |w, e| w.text(e));
            });
        });
        for findings in [&self.triggers, &self.behaviours] {
            w.list(findings, |w, t| {
                [&t.id, &t.group, &t.title, &t.note].into_iter().for_each(|text| w.text(text));
                w.list(&t.places, |w, (function, at)| {
                    w.number(*function);
                    w.number(*at);
                });
            });
        }
        for pages in [&self.forms, &self.classes] {
            w.list(pages, |w, (title, lines)| {
            w.text(title);
            w.list(lines, |w, l| {
                w.text(&l.text);
                w.option(l.function);
            });
            });
        }
        w.list(&self.groups, |w, g| {
            [&g.name, &g.short, &g.about].into_iter().for_each(|t| w.text(t));
            w.number(g.lines.0 as u64);
            w.number(g.lines.1 as u64);
            w.list(&g.members, |w, m| w.number(*m));
        });
        w.0
    }

    pub fn decode(bytes: &[u8]) -> Result<View, String> {
        View::read(bytes).ok_or_else(|| "the analysis process gave an answer that makes no sense".to_string())
    }

    fn read(bytes: &[u8]) -> Option<View> {
        let mut r = Reader(bytes.strip_prefix(MAGIC)?);
        let program = (r.number()?, r.number()?);
        let managed = r.flag()?;
        let (summary, source, header) = (r.text()?, r.text()?, r.text()?);
        let functions = r.list(|r| {
            Some(ShownFunction {
                addr: r.number()?,
                name: r.text()?,
                found: r.text()?,
                own: r.flag()?,
                lines: (r.size()?, r.size()?),
                code: r.list(|r| Some(ShownInsn { addr: r.number()?, text: r.text()?, target: r.option()? }))?,
            })
        })?;
        let links = r.list(|r| Some((r.size()?, r.list(Reader::number)?)))?;
        let mut data = || r.list(|r| Some(ShownData { addr: r.number()?, text: r.text()?, users: r.list(Reader::number)? }));
        let (strings, variables) = (data()?, data()?);
        let calls = r.list(|r| Some(ShownCall { from: r.number()?, site: r.number()?, name: r.text()?, to: r.option()? }))?;
        let items = r.list(|r| Some(ShownItem { addr: r.number()?, kind: r.kind()?, name: r.text()?, line: r.option()?, uses: r.list(Reader::number)? }))?;
        let locals = r.list(|r| Some((r.number()?, r.list(Reader::text)?)))?;
        let member = |r: &mut Reader| Some(Member { addr: r.number()?, deduced: r.flag()?, evidence: r.list(Reader::text)? });
        let features = r.list(|r| Some(Feature { id: r.text()?, title: r.text()?, members: r.list(member)? }))?;
        let place = |r: &mut Reader| Some((r.number()?, r.number()?));
        let mut findings = || r.list(|r| Some(Finding { id: r.text()?, group: r.text()?, title: r.text()?, note: r.text()?, places: r.list(place)? }));
        let (triggers, behaviours) = (findings()?, findings()?);
        let mut pages = || r.list(|r| Some((r.text()?, r.list(|r| Some(Line { text: r.text()?, function: r.option()? }))?)));
        let (forms, classes) = (pages()?, pages()?);
        let groups = r.list(|r| Some(ShownGroup { name: r.text()?, short: r.text()?, about: r.text()?, lines: (r.size()?, r.size()?), members: r.list(Reader::number)? }))?;
        let count = source.lines().count();
        let inside = |(first, length): (usize, usize)| first.checked_add(length).is_some_and(|end| end <= count);
        let ordered = links.is_sorted_by(|a, b| a.0 < b.0) && links.last().is_none_or(|l| l.0 < count);
        let sorted = functions.is_sorted_by(|a, b| a.addr < b.addr) && functions.iter().all(|f| f.code.is_sorted_by(|a, b| a.addr < b.addr));
        let whole = r.0.is_empty() && ordered && sorted && functions.iter().all(|f| inside(f.lines)) && groups.iter().all(|g| inside(g.lines));
        whole.then_some(View { program, managed, summary, functions, source, header, links, strings, variables, calls, items, locals, features, triggers, behaviours, forms, classes, groups })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> View {
        let code = vec![ShownInsn { addr: 16, text: "ret".into(), target: None }, ShownInsn { addr: 17, text: "jmp 0x20".into(), target: Some(32) }];
        View {
            program: (7, 8),
            managed: true,
            summary: "Format  ELF".into(),
            functions: vec![ShownFunction { addr: 16, name: "é".into(), found: "symbol".into(), own: true, lines: (1, 2), code }],
            source: "a\nb\nc\n".into(),
            header: String::new(),
            links: vec![(1, vec![16, 17])],
            strings: vec![ShownData { addr: 99, text: "hello".into(), users: vec![16] }],
            variables: Vec::new(),
            calls: vec![ShownCall { from: 16, site: 17, name: "f".into(), to: Some(32) }],
            items: vec![ShownItem { addr: 5, kind: ItemKind::Type, name: "Box".into(), line: Some(1), uses: vec![17] }],
            locals: vec![(16, vec!["count".into()])],
            features: vec![Feature { id: "network".into(), title: "Network".into(), members: vec![Member { addr: 16, evidence: vec!["calls connect".into()], deduced: true }] }],
            triggers: vec![Finding { id: "menu-1-2".into(), group: "menu 1".into(), title: "File > Open".into(), note: String::new(), places: vec![(16, 17)] }],
            behaviours: vec![Finding { group: "Watches".into(), title: "calls f".into(), note: "why".into(), places: vec![(16, 17)], ..Finding::default() }],
            classes: vec![("Shape".into(), vec![Line { text: "class Shape".into(), function: None }])],
            groups: vec![ShownGroup { name: "Zoo.Box".into(), short: "Zoo.Box".into(), about: "class".into(), lines: (0, 3), members: vec![16] }],
            forms: vec![("Main".into(), vec![Line { text: "on Load:".into(), function: Some(16) }, Line { text: "Width = 7".into(), function: None }])],
        }
    }

    #[test]
    fn a_view_survives_the_pipe() {
        let view = example();
        assert_eq!(View::decode(&view.encode()).unwrap(), view);
        assert_eq!(View::decode(&View::default().encode()).unwrap(), View::default());
        let odd = View { summary: "a\u{202e}b\x1b".into(), ..View::default() };
        assert_eq!(View::decode(&odd.encode()).unwrap().summary, "a\u{fffd}b\u{fffd}");
    }

    #[test]
    fn wrong_answers_are_refused() {
        let good = example().encode();
        for end in 0..good.len() {
            assert!(View::decode(&good[..end]).is_err(), "{end} bytes were accepted");
        }
        // Any change gives an error or a view that still holds together.
        for i in 0..good.len() {
            for value in [0, 1, 0x7f, 0xff] {
                let mut bad = good.clone();
                bad[i] = value;
                if let Ok(v) = View::decode(&bad) {
                    let count = v.source.lines().count();
                    assert!(v.functions.iter().map(|f| f.lines).chain(v.groups.iter().map(|g| g.lines)).all(|l| l.0 + l.1 <= count) && v.links.iter().all(|l| l.0 < count));
                }
            }
        }
        let outside = View { functions: vec![ShownFunction { lines: (2, 2), ..ShownFunction::default() }], ..example() };
        assert!(View::decode(&outside.encode()).is_err());
    }
}
