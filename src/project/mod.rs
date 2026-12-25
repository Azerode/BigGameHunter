//! What a user decides about a program: names, types, structures, comments.
//!
//! A project is a text file with one decision on each line, so that people can
//! read, correct and compare it. It can come from somebody else, so it is read
//! with the same care as a program.

mod declaration;

pub use declaration::{declaration, structure, Declaration, System};

use crate::model::is_identifier;
use std::collections::BTreeMap;
use std::fmt::Write as _;

const HEADER: &str = "BigGameHunter project 1";

/// Largest number of decisions, and longest line.
const MOST: usize = 200_000;
const LONGEST: usize = 100_000;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Project {
    /// Size and hash of the program it belongs to.
    pub program: (u64, u64),
    /// Definitions in C, by tag such as `struct packet`, in the order they need.
    pub structures: Vec<(String, String)>,
    /// Name or declaration in C of each function and variable, by address.
    pub functions: BTreeMap<u64, String>,
    pub variables: BTreeMap<u64, String>,
    /// Name of each type that the program describes itself, by address.
    pub types: BTreeMap<u64, String>,
    pub comments: BTreeMap<u64, String>,
    /// For each function, new names of its parameters and local variables.
    pub locals: BTreeMap<u64, BTreeMap<String, String>>,
    /// The feature of a function, by its name. `none` takes it out of all.
    pub features: BTreeMap<u64, String>,
    /// Other names for groups of functions, by their short name.
    pub groups: BTreeMap<String, String>,
}

/// Tells programs apart. This is no protection against a forged one.
pub fn fingerprint(program: &[u8]) -> (u64, u64) {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for chunk in program.chunks(8) {
        let word = chunk.iter().rev().fold(0, |v, &b| v << 8 | u64::from(b));
        hash = (hash ^ word).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        hash ^= hash >> 32;
    }
    (program.len() as u64, hash)
}

fn address(word: &str) -> Result<u64, String> {
    let hex = word.strip_prefix("0x").and_then(|h| u64::from_str_radix(h, 16).ok());
    hex.ok_or(format!("`{}` is not an address such as 0x401000", printable(word)))
}

fn printable(text: &str) -> String {
    let short: String = text.chars().take(80).collect();
    short.escape_debug().to_string()
}

fn first_word(text: &str) -> (&str, &str) {
    let text = text.trim();
    let end = text.find(char::is_whitespace).unwrap_or(text.len());
    (&text[..end], text[end..].trim_start())
}

impl Project {
    pub fn new(program: &[u8]) -> Project {
        Project { program: fingerprint(program), ..Project::default() }
    }

    pub fn parse(text: &str) -> Result<Project, String> {
        let mut out = Project::default();
        let mut lines = text.lines().map(str::trim).enumerate();
        if lines.next().map(|l| l.1.trim_start_matches('\u{feff}')) != Some(HEADER) {
            return Err(format!("this is not a project: its first line should be `{HEADER}`"));
        }
        let mut owner = false;
        for (i, line) in lines.filter(|l| !l.1.is_empty() && !l.1.starts_with('#')) {
            let failed = |e: String| format!("line {}: {e}", i + 1);
            if let ("program", rest) = first_word(line) {
                let (size, hash) = first_word(rest);
                let known = size.parse().ok().zip(u64::from_str_radix(hash, 16).ok());
                out.program = known.ok_or_else(|| failed("a size and a hash were expected".into()))?;
                owner = true;
                continue;
            }
            out.set(line).map_err(failed)?;
        }
        if !owner {
            return Err("this project does not say which program it belongs to".into());
        }
        Ok(out)
    }

    /// Adds or replaces one decision, written as in the file. `remove` in front
    /// of it takes it away.
    pub fn set(&mut self, line: &str) -> Result<(), String> {
        if line.len() > LONGEST {
            return Err("this line is too long".into());
        }
        if line.contains(['\n', '\r']) {
            return Err("a decision is written on one line".into());
        }
        let count = self.structures.len() + self.functions.len() + self.variables.len() + self.types.len() + self.comments.len() + self.locals.len() + self.features.len() + self.groups.len();
        if count > MOST {
            return Err("this project is too large".into());
        }
        let (kind, rest) = first_word(line);
        if kind == "remove" {
            return self.remove(rest);
        }
        if matches!(kind, "struct" | "union") {
            let tag = declaration::tag(line).ok_or("this structure has no name")?;
            if !line.contains('{') {
                return Err(format!("`{tag}` needs its fields between braces"));
            }
            match self.structures.iter_mut().find(|s| s.0 == tag) {
                Some(s) => s.1 = line.trim().to_string(),
                None => self.structures.push((tag, line.trim().to_string())),
            }
            return Ok(());
        }
        if kind == "group" {
            let (id, title) = first_word(rest);
            if id.is_empty() || title.is_empty() {
                return Err("a group needs its short name, then its new name".into());
            }
            self.groups.insert(id.to_string(), title.to_string());
            return Ok(());
        }
        if !matches!(kind, "function" | "variable" | "type" | "comment" | "local" | "feature") {
            return Err(format!("`{}` is not known. Lines start with function, variable, type, local, comment, feature, group, struct or union", printable(kind)));
        }
        let (at, rest) = first_word(rest);
        let at = address(at)?;
        if rest.is_empty() {
            return Err(format!("nothing follows the address of this {kind}"));
        }
        match kind {
            "function" => drop(self.functions.insert(at, rest.to_string())),
            "variable" => drop(self.variables.insert(at, rest.to_string())),
            "type" => drop(self.types.insert(at, rest.to_string())),
            "comment" => drop(self.comments.insert(at, rest.to_string())),
            "feature" => drop(self.features.insert(at, rest.to_string())),
            _ => {
                let (old, new) = first_word(rest);
                // The first name comes from the program, which has its own rules.
                if !is_identifier(new) {
                    return Err(format!("`{}` cannot be a name", printable(new)));
                }
                let names = self.locals.entry(at).or_default();
                if names.len() >= MOST {
                    return Err("this function has too many names".into());
                }
                names.insert(old.to_string(), new.to_string());
            }
        }
        Ok(())
    }

    fn remove(&mut self, line: &str) -> Result<(), String> {
        let (kind, rest) = first_word(line);
        let absent = || format!("the project has no such {}", printable(kind));
        if matches!(kind, "struct" | "union") {
            let tag = declaration::tag(line).ok_or("which structure?")?;
            let i = self.structures.iter().position(|s| s.0 == tag).ok_or_else(absent)?;
            self.structures.remove(i);
            return Ok(());
        }
        let (at, name) = first_word(rest);
        let gone = match kind {
            "group" => self.groups.remove(at).is_some(),
            "feature" => self.features.remove(&address(at)?).is_some(),
            "function" => self.functions.remove(&address(at)?).is_some(),
            "variable" => self.variables.remove(&address(at)?).is_some(),
            "type" => self.types.remove(&address(at)?).is_some(),
            "comment" => self.comments.remove(&address(at)?).is_some(),
            "local" => {
                let at = address(at)?;
                let names = self.locals.get_mut(&at).ok_or_else(absent)?;
                let gone = names.remove(name).is_some();
                if names.is_empty() {
                    self.locals.remove(&at);
                }
                gone
            }
            _ => return Err(format!("`{}` is not known", printable(kind))),
        };
        if gone { Ok(()) } else { Err(absent()) }
    }

    /// The file. The same decisions always give the same text.
    pub fn write(&self) -> String {
        let mut out = format!("{HEADER}\nprogram {} {:016x}\n", self.program.0, self.program.1);
        if !self.structures.is_empty() {
            out.push('\n');
        }
        for (_, text) in &self.structures {
            let _ = writeln!(out, "{text}");
        }
        if !self.groups.is_empty() {
            out.push('\n');
        }
        for (id, title) in &self.groups {
            let _ = writeln!(out, "group {id} {title}");
        }
        let addresses = self.functions.keys().chain(self.variables.keys()).chain(self.types.keys()).chain(self.comments.keys()).chain(self.locals.keys()).chain(self.features.keys());
        let addresses: std::collections::BTreeSet<u64> = addresses.copied().collect();
        for at in addresses {
            out.push('\n');
            for (kind, list) in [("function", &self.functions), ("variable", &self.variables), ("type", &self.types), ("comment", &self.comments), ("feature", &self.features)] {
                if let Some(text) = list.get(&at) {
                    let _ = writeln!(out, "{kind} 0x{at:x} {text}");
                }
            }
            for (old, new) in self.locals.get(&at).into_iter().flatten() {
                let _ = writeln!(out, "local 0x{at:x} {old} {new}");
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ctype::CType;
    use crate::image::{Abi, Format};
    use crate::symbols::Symbols;

    const X64: System = System { abi: Abi::SysV, format: Format::Elf };

    #[test]
    fn a_project_keeps_what_it_is_told() {
        let mut p = Project::new(b"program");
        for line in [
            "struct packet { int kind; char *text; struct packet *next; };",
            "function 0x401136 int read_packet(struct packet *p, int size)",
            "comment 0x401136 Called once for each message.",
            "variable 0x404040 int packet_count",
            "local 0x401136 v1 total",
        ] {
            p.set(line).unwrap();
        }
        let text = p.write();
        assert_eq!(Project::parse(&text).unwrap(), p);
        // Editors for Windows change the ends of lines, and add a mark.
        assert_eq!(Project::parse(&format!("\u{feff}{}", text.replace('\n', "\r\n"))).unwrap(), p);
        p.set("function 0x401136 other").unwrap();
        p.set("remove local 0x401136 v1").unwrap();
        p.set("remove struct packet").unwrap();
        assert!(p.set("remove struct packet").is_err());
        assert_eq!((p.functions[&0x401136].as_str(), p.locals.len(), p.structures.len()), ("other", 0, 0));
    }

    #[test]
    fn mistakes_name_their_line() {
        let head = "BigGameHunter project 1\nprogram 7 1f\n";
        for (line, expected) in [
            ("funtion 0x1 a", "line 3: `funtion` is not known"),
            ("function main a", "line 3: `main` is not an address"),
            ("function 0x1", "line 3: nothing follows"),
            ("local 0x1 v1 2x", "line 3: `2x` cannot be a name"),
            ("struct a", "line 3: `struct a` needs its fields"),
        ] {
            let error = Project::parse(&format!("{head}{line}\n")).unwrap_err();
            assert!(error.starts_with(expected), "{error}");
        }
        assert!(Project::parse("something").is_err());
        assert!(Project::parse("BigGameHunter project 1\n").is_err());
    }

    #[test]
    fn declarations_are_read_as_in_c() {
        let mut symbols = Symbols::for_words_of(8);
        let known = |n: &str| n == "FILE";
        let (name, record) = structure("struct item { char tag; long long size; struct item *next; short pairs[2][3]; };", X64, &symbols, &known).unwrap();
        let places: Vec<u64> = record.fields.iter().map(|f| f.offset).collect();
        assert_eq!((name.as_str(), places, record.size), ("struct item", vec![0, 8, 16, 24], 40));
        symbols.records.insert(name, record);
        for (text, back) in [
            ("unsigned long int count", "uint64_t count"),
            ("const char *const names[4]", "char *names[4]"),
            ("uint8_t *p;", "uint8_t *p"),
            ("struct item all[3]", "struct item all[3]"),
            ("FILE *log", "FILE *log"),
            ("int (*compare)(const void *, const void *)", "void (*compare)()"),
        ] {
            let Declaration::Variable(v) = declaration(text, X64, &symbols, &known).unwrap() else { panic!("{text}") };
            assert_eq!(v.t.declare(&v.name), back);
        }
        let f = declaration("struct item *find(struct item *list, int, char name[], ...)", X64, &symbols, &known).unwrap();
        let Declaration::Function { name, result, params, variadic } = f else { panic!() };
        assert_eq!((name.as_str(), result.name().as_str(), params.len(), variadic), ("find", "struct item *", 3, true));
        assert_eq!(params[2].t, CType::Char.pointer());
        for wrong in ["int", "int 2x", "int a b", "f(int", "int f(int", "int f(void x)", "Unknown *p", "struct item f(int a)", "int a[b]", "int if", "void v", "int f(int a, int a)", "int $", "long double long f"] {
            assert!(declaration(wrong, X64, &symbols, &known).is_err(), "{wrong} was accepted");
        }
        for wrong in ["struct a { struct a inside; };", "struct a { int x; int x; };", "struct a { };", "struct a { int x }", "struct a { int x[99999999999]; int y[99999999999]; int z[999999999999]; };"] {
            assert!(structure(wrong, X64, &symbols, &known).is_err(), "{wrong} was accepted");
        }
    }
}
