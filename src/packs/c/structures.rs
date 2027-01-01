//! The structures that the functions of Windows receive, such as the `RECT` of
//! `GetWindowRect`.

use super::constants;
use crate::ctype::{parse_type, CType, Prototype};
use crate::image::{Abi, Format, Image};
use crate::packs::Structure;
use crate::symbols::{Field, Record};
use std::collections::{BTreeSet, HashMap};
use std::sync::OnceLock;

/// Written by `tools/structures.py`, which explains its form.
const TEXT: &str = include_str!("structures.txt");

#[derive(Default)]
struct Table {
    /// The size and the fields, as text, for x64 and then x86.
    records: HashMap<String, [Option<(bool, &'static str)>; 2]>,
    /// By the name that symbols use, such as `struct tagRECT`.
    usual: HashMap<String, String>,
    headers: HashMap<String, &'static str>,
    /// Names for the variables.
    short: HashMap<String, String>,
    uses: HashMap<&'static str, Vec<(usize, String)>>,
}

fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(read)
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
        for (i, system) in ["64", "32"].into_iter().enumerate() {
            if kind.len() == 1 || kind.ends_with(system) {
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
    let name = name.strip_prefix("WIN32_").unwrap_or(name);
    // Those that exist for both kinds of texts.
    let plain = name.strip_suffix(['A', 'W']).filter(|n| !n.is_empty() && name.ends_with('W') || n.ends_with("INFO") || n.ends_with("DATA") || n.ends_with("CLASS") || n.ends_with("EX"));
    plain.unwrap_or(name).trim_matches('_').to_lowercase()
}

/// A number given once, or for x64 and then x86.
fn number(text: &str, abi: Abi) -> Option<u64> {
    let (wide, narrow) = text.split_once('/').unwrap_or((text, text));
    if abi == Abi::X86 { narrow } else { wide }.parse().ok()
}

/// A type of a field, such as `RECT *` or `wchar_t[260]`.
fn field_type(text: &str, abi: Abi) -> Option<CType> {
    let (base, counts) = text.split_once('[').map_or((text, None), |(b, c)| (b, Some(c)));
    let mut t = parse_type(base, abi)?;
    lead(&mut t);
    let counts: Vec<u64> = counts.into_iter().flat_map(|c| c.split(['[', ']'])).filter_map(|c| c.parse().ok()).collect();
    Some(counts.into_iter().rev().fold(t, |t, n| CType::Array(Box::new(t), n)))
}

/// Gives their fields to the structures that are only known by name.
fn lead(t: &mut CType) {
    match t {
        CType::Pointer(to) => lead(to),
        CType::Named(n) if table().records.contains_key(n) => *t = CType::Record(n.clone()),
        _ => {}
    }
}

/// The description of a structure for one kind of processor.
fn record(structure: &str, abi: Abi) -> Option<Record> {
    let (union, body) = table().records.get(structure)?[usize::from(abi == Abi::X86)]?;
    let size = number(body.split(';').next()?, abi)?;
    let field = |(name, place, t): (&str, &str, &str)| {
        let mut parts = place.split(':');
        let offset = number(parts.next()?, abi)?;
        let bits = parts.next().and_then(|first| Some((first.parse().ok()?, parts.next()?.parse().ok()?)));
        let t = if abi == Abi::X86 { t.replace("wchar_t", "unsigned short") } else { t.to_string() };
        let t = match field_type(&t, abi)? {
            CType::Int(size, signed) => constants::field(structure, name, size, signed).unwrap_or(CType::Int(size, signed)),
            t => t,
        };
        Some(Field { name: name.to_string(), offset, t, bits })
    };
    Some(Record { union, size, fields: fields(body).filter_map(field).collect() })
}

/// The header that declares a structure, and its usual name.
pub fn header(name: &str) -> Option<(&'static str, &'static str)> {
    let table = table();
    let usual = table.usual.get(name).map_or(name, |n| n);
    let (usual, _) = table.records.get_key_value(usual)?;
    Some((table.headers.get(usual)?, usual))
}

/// Says which parameters of a function are structures.
pub fn apply(p: &mut Prototype, image: &Image) {
    let Some(places) = table().uses.get(p.name.as_str()).filter(|_| image.format == Format::Pe) else { return };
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

/// The structures that a function needs, with those inside them.
pub fn of(function: &str, image: &Image) -> Vec<Structure> {
    let table = table();
    let Some(places) = table.uses.get(function).filter(|_| image.format == Format::Pe) else { return Vec::new() };
    let mut names: Vec<String> = places.iter().map(|p| p.1.trim_end_matches('*').to_string()).collect();
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    while let Some(name) = names.pop() {
        if !seen.insert(name.clone()) {
            continue;
        }
        names.extend(table.inside(&name));
        if let Some(record) = record(&name, image.abi) {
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
        let places = |name: &str, abi| record(name, abi).unwrap().fields.iter().map(|f| f.offset).collect::<Vec<_>>();
        assert_eq!(places("MSG", Abi::Win64), [0, 8, 16, 24, 32, 36]);
        assert_eq!(places("MSG", Abi::X86), [0, 4, 8, 12, 16, 20]);
        let found = record("WIN32_FIND_DATAW", Abi::Win64).unwrap();
        assert_eq!(found.fields[8].t, CType::Array(Box::new(CType::Int(2, false)), 260));
        assert_eq!(header("struct tagRECT"), Some(("windows.h", "RECT")));
        assert_eq!(header("struct tagNOTHING"), None);
    }

    #[test]
    fn all_of_them_can_be_read() {
        let table = table();
        assert!(table.records.len() > 1000 && table.uses.len() > 2000);
        for (name, systems) in &table.records {
            for (abi, known) in [Abi::Win64, Abi::X86].into_iter().zip(systems) {
                let Some((_, body)) = known else { continue };
                let r = record(name, abi).unwrap();
                assert!(r.fields.len() == fields(body).count() && !r.fields.is_empty(), "{name}");
                assert!(r.fields.iter().all(|f| f.offset <= r.size), "{name}");
            }
        }
        assert!(table.uses.values().flatten().all(|(_, t)| table.headers.contains_key(t.trim_end_matches('*'))));
    }

    #[test]
    fn variables_have_short_names() {
        let names = ["RECT", "WIN32_FIND_DATAW", "STARTUPINFOA", "WNDCLASSEXW", "struct sockaddr", "PROCESS_INFORMATION"];
        assert_eq!(names.map(variable), ["rect", "find_data", "startupinfo", "wndclassex", "sockaddr", "process_information"]);
    }
}
