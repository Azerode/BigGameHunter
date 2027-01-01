//! The structures that the functions of Windows and Linux receive, such as the
//! `RECT` of `GetWindowRect` and the `struct stat` of `stat`.

use super::constants;
use crate::ctype::{parse_type, CType, Prototype};
use crate::image::{Abi, Format, Image};
use crate::packs::Structure;
use crate::symbols::{Field, Record};
use std::collections::{BTreeSet, HashMap};
use std::sync::OnceLock;

/// Written by `tools/structures.py`, which explains its form.
const TEXT: &str = include_str!("structures.txt");

/// Names of the systems in the lists, in the order of the numbers that differ.
const SYSTEMS: [&str; 3] = ["64", "32", "a64"];

fn system(abi: Abi) -> usize {
    match abi {
        Abi::X86 => 1,
        Abi::Arm64 => 2,
        _ => 0,
    }
}

#[derive(Default)]
struct Table {
    /// The size and the fields, as text, for each system.
    records: HashMap<String, [Option<(bool, &'static str)>; 3]>,
    /// By the name that symbols use, such as `struct tagRECT`.
    usual: HashMap<String, String>,
    headers: HashMap<String, &'static str>,
    /// Names for the variables.
    short: HashMap<String, String>,
    uses: HashMap<&'static str, Vec<(usize, String)>>,
}

fn table(format: Format) -> &'static Table {
    static WINDOWS: OnceLock<Table> = OnceLock::new();
    static LINUX: OnceLock<Table> = OnceLock::new();
    match format {
        Format::Pe => WINDOWS.get_or_init(read),
        Format::Elf => LINUX.get_or_init(read_linux),
    }
}

/// The functions of Linux have their structures in their declarations.
fn read_linux() -> Table {
    let mut out = Table::default();
    let mut header = "";
    for line in super::LINUX.lines().skip(1) {
        let Some((first, rest)) = line.split_once(' ') else { continue };
        if first == "#" {
            header = rest;
        } else if first == "+" {
            out.headers.extend(rest.split(' ').map(|n| (n.replace('~', " "), header)));
        } else if first.starts_with(['=', '|']) {
            out.record(first, rest);
        }
    }
    for (name, (_, text)) in super::linux().iter().chain(super::library()) {
        let Some((head, params)) = text.split_once('(') else { continue };
        let types = std::iter::once(head.trim_end_matches(name)).chain(params.trim_end_matches(')').split(','));
        let types = types.map(|t| t.replace("const ", "").replace('*', "").trim().to_string());
        let places: Vec<(usize, String)> = types.enumerate().filter(|(_, t)| out.records.contains_key(t)).collect();
        if !places.is_empty() {
            out.uses.insert(name, places);
        }
    }
    out
}

fn read() -> Table {
    let mut out = Table::default();
    let mut header = "";
    for line in TEXT.lines().skip(1) {
        let Some((first, rest)) = line.split_once(' ') else { continue };
        if first == "#" {
            header = rest;
        } else if first.starts_with(['=', '|']) {
            out.record(first, rest);
        } else {
            let places = rest.split(' ').filter_map(|w| w.split_once(':'));
            let places: Vec<(usize, String)> = places.filter_map(|(n, t)| Some((n.parse().ok()?, t.replace('~', " ")))).collect();
            for (_, t) in &places {
                out.declared_by(t.trim_end_matches('*'), header);
            }
            out.uses.insert(first, places);
        }
    }
    out
}

impl Table {
    fn record(&mut self, kind: &str, rest: &'static str) {
        let Some((names, body)) = rest.split_once(' ') else { return };
        let (name, tag) = names.split_once('=').map_or((names, None), |(n, t)| (n, Some(t)));
        let name = name.replace('~', " ");
        let union = kind.starts_with('|');
        let places = self.records.entry(name.clone()).or_default();
        for (i, system) in SYSTEMS.iter().enumerate() {
            if kind.len() == 1 || &kind[1..] == *system {
                places[i] = Some((union, body));
            }
        }
        if let Some(tag) = tag {
            self.usual.insert(format!("{} {tag}", if union { "union" } else { "struct" }), name.clone());
        }
        self.short.insert(name.clone(), variable(&name));
    }

    /// Notes the header of a structure and of what it contains.
    fn declared_by(&mut self, name: &str, header: &'static str) {
        if self.headers.contains_key(name) || !self.records.contains_key(name) {
            return;
        }
        self.headers.insert(name.to_string(), header);
        for inner in self.inside(name) {
            self.declared_by(&inner, header);
        }
    }

    /// The structures that one contains or leads to.
    fn inside(&self, name: &str) -> Vec<String> {
        let bodies = self.records.get(name).into_iter().flatten().flatten();
        let types = bodies.flat_map(|b| fields(b.1)).map(|f| f.2.split(['*', '[']).next().unwrap_or_default().trim().to_string());
        types.filter(|t| self.records.contains_key(t)).collect()
    }
}

/// The name, the place and the type of each field.
fn fields(body: &'static str) -> impl Iterator<Item = (&'static str, &'static str, &'static str)> {
    let parts = body.split("; ").skip(1);
    parts.filter_map(|p| p.split_once(' ').and_then(|(name, rest)| rest.split_once(' ').map(|(place, t)| (name, place, t))))
}

/// The name of a variable: `find_data` for `WIN32_FIND_DATAW`.
fn variable(name: &str) -> String {
    let name = name.trim_start_matches("struct ").trim_start_matches("union ");
    // A function has the same name as these.
    if let Some(other) = [("stat", "info"), ("stat64", "info"), ("sigaction", "action"), ("sigset_t", "signals")].iter().find(|o| o.0 == name) {
        return other.1.to_string();
    }
    let name = name.strip_prefix("WIN32_").unwrap_or(name);
    // Those that exist for both kinds of texts.
    let plain = name.strip_suffix(['A', 'W']).filter(|n| !n.is_empty() && name.ends_with('W') || n.ends_with("INFO") || n.ends_with("DATA") || n.ends_with("CLASS") || n.ends_with("EX"));
    plain.unwrap_or(name).trim_matches('_').to_lowercase()
}

/// A number given once, or for each system.
fn number(text: &str, abi: Abi) -> Option<u64> {
    text.split('/').nth(system(abi)).or_else(|| text.split('/').next())?.parse().ok()
}

/// A type of a field, such as `RECT *` or `wchar_t[260]`.
fn field_type(text: &str, format: Format, abi: Abi) -> Option<CType> {
    let (base, counts) = text.split_once('[').map_or((text, None), |(b, c)| (b, Some(c)));
    let mut t = parse_type(base, abi)?;
    lead(&mut t, format);
    let counts: Vec<u64> = counts.into_iter().flat_map(|c| c.split(['[', ']'])).filter_map(|c| c.parse().ok()).collect();
    Some(counts.into_iter().rev().fold(t, |t, n| CType::Array(Box::new(t), n)))
}

/// Gives their fields to the structures that are only known by name.
fn lead(t: &mut CType, format: Format) {
    match t {
        CType::Pointer(to) => lead(to, format),
        CType::Named(n) if table(format).records.contains_key(n) => *t = CType::Record(n.clone()),
        _ => {}
    }
}

/// The description of a structure for one kind of processor.
fn record(structure: &str, format: Format, abi: Abi) -> Option<Record> {
    let (union, body) = table(format).records.get(structure)?[system(abi)]?;
    let size = number(body.split(';').next()?, abi)?;
    let field = |(name, place, t): (&str, &str, &str)| {
        let mut parts = place.split(':');
        let offset = number(parts.next()?, abi)?;
        let bits = parts.next().and_then(|first| Some((first.parse().ok()?, parts.next()?.parse().ok()?)));
        let t = if format == Format::Pe && abi == Abi::X86 { t.replace("wchar_t", "unsigned short") } else { t.to_string() };
        let t = match field_type(&t, format, abi)? {
            CType::Int(size, signed) => constants::field(structure, name, size, signed, format).unwrap_or(CType::Int(size, signed)),
            t => t,
        };
        Some(Field { name: name.to_string(), offset, t, bits })
    };
    Some(Record { union, size, fields: fields(body).filter_map(field).collect() })
}

/// The header that declares a structure, and its usual name.
pub fn header(name: &str, format: Format) -> Option<(&'static str, &'static str)> {
    let table = table(format);
    let usual = table.usual.get(name).map_or(name, |n| n);
    let (usual, _) = table.records.get_key_value(usual)?;
    Some((table.headers.get(usual)?, usual))
}

/// Says which parameters of a function are structures.
pub fn apply(p: &mut Prototype, image: &Image) {
    if image.format == Format::Elf {
        return std::iter::once(&mut p.result).chain(&mut p.params).for_each(|t| lead(t, Format::Elf));
    }
    let Some(places) = table(Format::Pe).uses.get(p.name.as_str()) else { return };
    for (place, text) in places {
        let t = match place.checked_sub(1) {
            Some(i) => p.params.get_mut(i),
            None => Some(&mut p.result),
        };
        let Some(t) = t else { continue };
        let stars = text.matches('*').count();
        let unknown = (0..stars).fold(CType::Void.pointer(), |t, _| t.pointer());
        if *t == unknown {
            let name = text.trim_end_matches('*').to_string();
            *t = (0..=stars).fold(CType::Record(name), |t, _| t.pointer());
        }
    }
}

/// What `struct sockaddr` really is, by its kind.
const NETWORKS: [(u64, &str); 3] = [(1, "struct sockaddr_un"), (2, "struct sockaddr_in"), (10, "struct sockaddr_in6")];

pub fn told_by_first(structure: &str, value: u64, image: &Image) -> Option<&'static str> {
    let known = structure == "struct sockaddr" && image.format == Format::Elf;
    NETWORKS.iter().find(|n| known && n.0 == value).map(|n| n.1)
}

/// The structures that a function needs, with those inside them.
pub fn of(function: &str, image: &Image) -> Vec<Structure> {
    let table = table(image.format);
    let Some(places) = table.uses.get(function) else { return Vec::new() };
    let mut names: Vec<String> = places.iter().map(|p| p.1.trim_end_matches('*').to_string()).collect();
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    while let Some(name) = names.pop() {
        if !seen.insert(name.clone()) {
            continue;
        }
        names.extend(table.inside(&name));
        if name == "struct sockaddr" {
            names.extend(NETWORKS.iter().map(|n| n.1.to_string()));
        }
        if let Some(record) = record(&name, image.format, image.abi) {
            out.push(Structure { short: table.short.get(&name).map_or("", |s| s), name, record });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structures_have_the_layout_of_each_system() {
        let places = |name: &str, abi| record(name, Format::Pe, abi).unwrap().fields.iter().map(|f| f.offset).collect::<Vec<_>>();
        assert_eq!(places("MSG", Abi::Win64), [0, 8, 16, 24, 32, 36]);
        assert_eq!(places("MSG", Abi::X86), [0, 4, 8, 12, 16, 20]);
        let found = record("WIN32_FIND_DATAW", Format::Pe, Abi::Win64).unwrap();
        assert_eq!(found.fields[8].t, CType::Array(Box::new(CType::Int(2, false)), 260));
        assert_eq!(header("struct tagRECT", Format::Pe), Some(("windows.h", "RECT")));
        assert_eq!(header("struct tagNOTHING", Format::Pe), None);
        let size = |abi| record("struct stat", Format::Elf, abi).unwrap().size;
        assert_eq!([Abi::SysV, Abi::X86, Abi::Arm64].map(size), [144, 88, 128]);
        assert_eq!(header("struct re_pattern_buffer", Format::Elf), Some(("regex.h", "regex_t")));
    }

    #[test]
    fn all_of_them_can_be_read() {
        let [windows, linux] = [Format::Pe, Format::Elf].map(table);
        assert!(windows.records.len() > 1000 && windows.uses.len() > 2000 && linux.records.len() > 150 && linux.uses.len() > 400);
        for (format, abis) in [(Format::Pe, [Abi::Win64, Abi::X86, Abi::Win64]), (Format::Elf, [Abi::SysV, Abi::X86, Abi::Arm64])] {
            let table = table(format);
            for (name, systems) in &table.records {
                for (abi, known) in abis.into_iter().zip(systems) {
                    let Some((_, body)) = known else { continue };
                    let r = record(name, format, abi).unwrap();
                    assert!(r.fields.len() == fields(body).count() && !r.fields.is_empty(), "{name}");
                    assert!(r.fields.iter().all(|f| f.offset <= r.size), "{name}");
                }
            }
            for (_, t) in table.uses.values().flatten() {
                assert!(table.headers.contains_key(t.trim_end_matches('*')), "{t}");
            }
        }
    }

    #[test]
    fn variables_have_short_names() {
        let names = ["RECT", "WIN32_FIND_DATAW", "STARTUPINFOA", "WNDCLASSEXW", "struct sockaddr", "PROCESS_INFORMATION"];
        assert_eq!(names.map(variable), ["rect", "find_data", "startupinfo", "wndclassex", "sockaddr", "process_information"]);
    }
}
