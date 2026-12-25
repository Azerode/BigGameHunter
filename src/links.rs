//! Commands that go from the C to the machine code and back: instructions under
//! each line, calls, and search.

use crate::commands::{json, text, Answer, Request};
use crate::json::Json;
use bgh::decompile::{decompile, Called, Link, Output, SourceFile};
use bgh::model::{Function, Program};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// Shortest string of the data worth showing.
const SHORTEST: usize = 4;
/// Longest part of a string or line that is shown.
const LONGEST: usize = 160;

/// The function that contains an instruction.
fn owner(program: &Program, addr: u64) -> Option<&Function> {
    let before = program.functions.range(..=addr).rev().take(8).map(|f| f.1);
    before.into_iter().find(|f| f.code.contains_key(&addr)).or_else(|| program.functions.values().find(|f| f.code.contains_key(&addr)))
}

/// The C with the machine code of each line under it.
pub fn with_code(program: &Program, file: &SourceFile) -> String {
    let links: BTreeMap<usize, &Link> = file.links.iter().map(|l| (l.line, l)).collect();
    let mut out = String::with_capacity(file.text.len() * 2);
    for (i, line) in file.text.lines().enumerate() {
        let _ = writeln!(out, "{line}");
        let Some(link) = links.get(&(i + 1)) else { continue };
        // The start of a function says nothing more than its address.
        if !line.starts_with(' ') {
            continue;
        }
        let pad: String = line.chars().take_while(|c| *c == ' ').collect();
        for a in &link.addresses {
            if let Some(insn) = owner(program, *a).and_then(|f| f.code.get(a)) {
                let _ = writeln!(out, "{pad}//   0x{a:x}  {insn}");
            }
        }
    }
    out
}

fn list<'a>(calls: &BTreeMap<u64, Vec<&'a Called>>, function: u64) -> Vec<&'a Called> {
    calls.get(&function).cloned().unwrap_or_default()
}

pub fn calls(program: &Program, chosen: Option<&Function>, options: &Request) -> Answer {
    // Any function can call the chosen one, so the whole program is needed.
    let output = decompile(program, None);
    let shown: Vec<&Function> = match chosen {
        Some(f) => vec![f],
        None => program.own_functions().collect(),
    };
    let mut from: BTreeMap<u64, Vec<&Called>> = BTreeMap::new();
    let mut to: BTreeMap<u64, Vec<&Called>> = BTreeMap::new();
    for c in &output.calls {
        from.entry(c.from).or_default().push(c);
        if let Some(t) = c.to {
            to.entry(t).or_default().push(c);
        }
    }
    let name = |a: u64| program.functions.get(&a).map_or(String::new(), |f| f.name.clone());
    if options.json {
        return json(Json::list(shown, |f| {
            let calls = Json::list(list(&from, f.addr), |c| {
                let mut fields = vec![("name", Json::text(&c.name)), ("site", Json::address(c.site))];
                fields.extend(c.to.map(|t| ("address", Json::address(t))));
                Json::Object(fields)
            });
            let callers = Json::list(list(&to, f.addr), |c| {
                Json::Object(vec![("name", Json::text(name(c.from))), ("site", Json::address(c.site)), ("address", Json::address(c.from))])
            });
            Json::Object(vec![("name", Json::text(&f.name)), ("address", Json::address(f.addr)), ("calls", calls), ("called_by", callers)])
        }));
    }
    let mut out = String::new();
    for f in shown {
        let _ = writeln!(out, "{}, at 0x{:x}", f.name, f.addr);
        // One line for each name, with every place.
        let mut write = |title: &str, items: Vec<(String, u64)>| {
            let mut sites: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for (name, site) in items {
                sites.entry(name).or_default().push(format!("0x{site:x}"));
            }
            for (name, sites) in sites {
                let _ = writeln!(out, "  {title:<10} {name} at {}", sites.join(", "));
            }
        };
        write("calls", list(&from, f.addr).into_iter().map(|c| (c.name.clone(), c.site)).collect());
        write("called by", list(&to, f.addr).into_iter().map(|c| (name(c.from), c.site)).collect());
        out.push('\n');
    }
    text(out)
}

/// Something that contains the text.
struct Found {
    kind: &'static str,
    address: Option<u64>,
    text: String,
    /// Functions that use it, or the one that contains it.
    functions: Vec<String>,
    line: Option<usize>,
}

pub fn search(program: &Program, chosen: Option<&Function>, options: &Request) -> Answer {
    let wanted = options.text.to_lowercase();
    if wanted.is_empty() {
        return Answer { error: Some("which text?".into()), ..Answer::default() };
    }
    let only = chosen.map(|f| BTreeSet::from([f.addr]));
    let output = decompile(program, only.as_ref());
    let mut found = Vec::new();
    if chosen.is_none() {
        names(program, &output, &wanted, &mut found);
        strings(program, &output, &wanted, &mut found);
    }
    lines(program, chosen, &output, &wanted, &mut found);
    if options.json {
        return json(Json::list(found, |f| {
            let mut fields = vec![("kind", Json::text(f.kind)), ("text", Json::text(f.text))];
            fields.extend(f.address.map(|a| ("address", Json::address(a))));
            fields.extend(f.line.map(|l| ("line", Json::Number(l as u64))));
            fields.push(("functions", Json::list(f.functions, Json::text)));
            Json::Object(fields)
        }));
    }
    let mut out = String::new();
    for f in &found {
        let address = f.address.map_or(String::new(), |a| format!("0x{a:x}"));
        let place = match (f.line, &f.functions[..]) {
            (Some(l), [name, ..]) => format!("  (line {l}, in {name})"),
            (_, []) => String::new(),
            (_, names) => format!("  (used by {})", names.join(", ")),
        };
        let _ = writeln!(out, "{:<9} {address:<14} {}{place}", f.kind, f.text);
    }
    if found.is_empty() {
        let _ = writeln!(out, "nothing contains `{}`", options.text);
    }
    text(out)
}

/// Functions that use an address between two others.
fn users(program: &Program, output: &Output, start: u64, end: u64) -> Vec<String> {
    let first = output.uses.partition_point(|u| u.0 < start);
    let functions: BTreeSet<u64> = output.uses[first..].iter().take_while(|u| u.0 < end).map(|u| u.1).collect();
    functions.into_iter().filter_map(|a| Some(program.functions.get(&a)?.name.clone())).collect()
}

fn names(program: &Program, output: &Output, wanted: &str, found: &mut Vec<Found>) {
    let matches = |name: &str| name.to_lowercase().contains(wanted);
    let mut callers: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for c in output.calls.iter().filter(|c| matches(&c.name)) {
        let from = program.functions.get(&c.from).map(|f| f.name.clone());
        callers.entry(&c.name).or_default().extend(from);
    }
    let own: BTreeSet<u64> = program.own_functions().map(|f| f.addr).collect();
    for f in program.functions.values().filter(|f| own.contains(&f.addr) && matches(&f.name)) {
        let functions = callers.remove(f.name.as_str()).unwrap_or_default().into_iter().collect();
        found.push(Found { kind: "function", address: Some(f.addr), text: f.name.clone(), functions, line: None });
    }
    for (name, functions) in callers {
        found.push(Found { kind: "library", address: None, text: name.to_string(), functions: functions.into_iter().collect(), line: None });
    }
    let placed = |a: &u64| program.image.section_at(*a).is_some_and(|s| !s.exec);
    for (addr, (name, size)) in program.objects.iter().filter(|o| placed(o.0) && matches(&o.1 .0)) {
        let functions = users(program, output, *addr, addr + size.max(&1));
        found.push(Found { kind: "variable", address: Some(*addr), text: name.clone(), functions, line: None });
    }
}

/// Printable texts of the data, in one byte or two for each letter.
fn strings(program: &Program, output: &Output, wanted: &str, found: &mut Vec<Found>) {
    let plain = |b: u8| matches!(b, b' '..=b'~' | b'\t' | b'\n' | b'\r') || b >= 0x80;
    for s in program.image.sections.iter().filter(|s| !s.exec) {
        let bytes = program.image.bytes_at(s.addr);
        let bytes = &bytes[..bytes.len().min(usize::try_from(s.size).unwrap_or(usize::MAX))];
        let mut add = |start: usize, end: usize, text: &str| {
            if text.chars().count() >= SHORTEST && text.to_lowercase().contains(wanted) {
                let (from, to) = (s.addr + start as u64, s.addr + end as u64);
                let functions = users(program, output, from, to);
                found.push(Found { kind: "string", address: Some(from), text: shorten(&format!("{text:?}")), functions, line: None });
            }
        };
        let mut at = 0;
        while at < bytes.len() {
            let length = bytes[at..].iter().take_while(|b| plain(**b)).count();
            if length >= SHORTEST {
                if let Ok(text) = std::str::from_utf8(&bytes[at..at + length]) {
                    add(at, at + length, text);
                }
            }
            at += length + 1;
        }
        let wide = |at: usize| bytes.get(at..at + 2).is_some_and(|b| b[1] == 0 && plain(b[0]) && b[0] < 0x80);
        let mut at = 0;
        while at < bytes.len() {
            let length = (at..bytes.len()).step_by(2).take_while(|&a| wide(a)).count();
            if length >= SHORTEST {
                let text: String = (0..length).map(|i| char::from(bytes[at + 2 * i])).collect();
                add(at, at + 2 * length, &text);
            }
            // Windows and compilers put them at even addresses.
            at += 2 * length + 2;
        }
    }
}

fn lines(program: &Program, chosen: Option<&Function>, output: &Output, wanted: &str, found: &mut Vec<Found>) {
    for file in &output.files {
        let links: BTreeMap<usize, &Link> = file.links.iter().map(|l| (l.line, l)).collect();
        for (i, line) in file.text.lines().enumerate() {
            let Some(link) = links.get(&(i + 1)).filter(|_| line.starts_with(' ') && line.to_lowercase().contains(wanted)) else { continue };
            let function = owner(program, link.addresses[0]);
            if chosen.is_some_and(|c| function.is_some_and(|f| f.addr != c.addr)) {
                continue;
            }
            found.push(Found {
                kind: "line",
                address: link.addresses.first().copied(),
                text: shorten(line.trim()),
                functions: function.map(|f| f.name.clone()).into_iter().collect(),
                line: Some(i + 1),
            });
        }
    }
}

fn shorten(text: &str) -> String {
    match text.char_indices().nth(LONGEST) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text.to_string(),
    }
}
