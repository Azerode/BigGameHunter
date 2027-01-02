//! Writes the structures that the symbols describe, and values of their types.

use super::types::Shared;
use super::Context;
use crate::classes::shapes::padded;
use crate::ctype::CType;
use crate::image::Format;
use crate::symbols::{Field, Record, Symbols};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::Write;

/// Longest value of a global variable written in the source, in bytes.
pub const VALUE_LIMIT: u64 = 1 << 16;

/// Definitions of the structures named in `text`, and headers that declare the
/// others.
pub fn define(cx: &Context, shared: &Shared, texts: &[&str]) -> (String, BTreeSet<&'static str>) {
    let symbols = &cx.program.symbols;
    let owners = symbols.lists.iter().flat_map(|(list, l)| l.values.iter().map(move |v| (v.0.as_str(), list.as_str()))).collect();
    let mut out = Definitions { owners, lists: BTreeSet::new(), cx, shared, headers: BTreeSet::new(), declared: BTreeSet::new(), mentioned: BTreeSet::new(), pointed: Vec::new(), text: String::new() };
    out.used(texts);
    while let Some(name) = out.pointed.pop() {
        out.define(&name, 0);
    }
    let mut forward = String::new();
    for name in &out.lists {
        forward.push_str(&named_values(symbols, name));
    }
    for name in out.declared.union(&out.mentioned) {
        let record = symbols.records.get(name);
        if name.contains(' ') {
            let _ = writeln!(forward, "{name};");
        } else {
            let kind = if record.is_some_and(|r| r.union) { "union" } else { "struct" };
            let _ = writeln!(forward, "typedef {} {name};", tag(symbols, kind, name));
        }
    }
    if !out.text.is_empty() {
        let _ = write!(forward, "{}", out.text);
    }
    (forward, out.headers)
}

/// Definition of a type whose values have names.
fn named_values(symbols: &Symbols, name: &str) -> String {
    let l = &symbols.lists[name];
    let t = l.number;
    let mut next = Some(0);
    let values: String = l
        .values
        .iter()
        .map(|(value, n)| {
            let n = if t.1 { super::ir::sign_extend(*n, t.0) } else { *n as i64 };
            // Without a number, each one follows the one before.
            let text = match n {
                _ if next == Some(n) => format!("    {value},\n"),
                10.. if n as u64 & (n as u64 - 1) == 0 => format!("    {value} = 0x{n:x},\n"),
                _ => format!("    {value} = {n},\n"),
            };
            next = n.checked_add(1);
            text
        })
        .collect();
    match name.contains(' ') {
        true => format!("\n{name} {{\n{values}}};\n"),
        false if t.0 == 4 => format!("\ntypedef enum {{\n{values}}} {name};\n"),
        false => format!("\ntypedef {} {name};\nenum {{\n{values}}};\n", CType::Int(t.0, t.1).name()),
    }
}

/// Tag for a structure known only by its typedef.
fn tag(symbols: &Symbols, kind: &str, name: &str) -> String {
    let mut tag = format!("{kind} {name}");
    while ["struct", "union"].iter().any(|k| symbols.records.contains_key(&tag.replacen(kind, k, 1))) {
        tag.push('_');
    }
    tag
}

struct Definitions<'a> {
    cx: &'a Context<'a>,
    /// The list of each named value.
    owners: HashMap<&'a str, &'a str>,
    lists: BTreeSet<String>,
    shared: &'a Shared,
    headers: BTreeSet<&'static str>,
    declared: BTreeSet<String>,
    /// Structures whose content does not matter.
    mentioned: BTreeSet<String>,
    /// Structures that were only pointed to, to define afterwards.
    pointed: Vec<String>,
    text: String,
}

/// A structure that is only a part of another one, without a name of its own.
fn unnamed<'a>(symbols: &'a Symbols, f: &Field) -> Option<&'a Record> {
    match &f.t {
        CType::Record(n) if f.name.is_empty() => symbols.records.get(n),
        _ => None,
    }
}

impl Definitions<'_> {
    /// Defines what some texts of C mention.
    fn used(&mut self, texts: &[&str]) {
        // The same words come back all the time.
        let mut seen: HashSet<(&str, &str)> = HashSet::new();
        for text in texts {
            let mut before = "";
            for word in text.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty()) {
                let kind = if matches!(before, "struct" | "union" | "enum") { before } else { "" };
                before = word;
                // Numbers, such as the addresses in the marks of the lines.
                if word.starts_with(|c: char| c.is_ascii_digit()) || !seen.insert((kind, word)) {
                    continue;
                }
                if let Some(list) = self.owners.get(word) {
                    self.lists.insert(list.to_string());
                }
                if kind == "enum" {
                    self.list(&format!("enum {word}"));
                } else if kind.is_empty() {
                    self.named(word, 0);
                } else {
                    self.define(&format!("{kind} {word}"), 0);
                }
            }
        }
    }

    fn list(&mut self, name: &str) {
        if self.cx.program.symbols.lists.contains_key(name) {
            self.lists.insert(name.to_string());
        }
    }

    /// A table of methods. They only have addresses of other structures, that
    /// do not need to be defined.
    fn table(&mut self, text: &str) {
        let mut before = "";
        for word in text.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty()) {
            if matches!(before, "struct" | "union") {
                self.mentioned.insert(format!("{before} {word}"));
            } else {
                self.named(word, 0);
            }
            before = word;
        }
        self.text.push_str(text);
    }

    fn define(&mut self, name: &str, depth: usize) {
        let program = self.cx.program;
        if let Some(library) = program.pack.library_type(name, &program.image) {
            self.headers.insert(library.header);
            return;
        }
        if depth > 100 || !self.declared.insert(name.to_string()) {
            return;
        }
        if let Some(text) = self.cx.table(name, self.shared) {
            return self.table(&text);
        }
        let Some(record) = program.symbols.records.get(name) else { return };
        self.parts(record, depth);
        // Programs do not say which memory of a class is not used.
        let padded = self.cx.is_object(name).then(|| padded(record, &program.symbols, self.cx.most_aligned()));
        let record = padded.as_ref().unwrap_or(record);
        let kind = if record.union { "union" } else { "struct" };
        let head = if name.contains(' ') { name.to_string() } else { tag(&program.symbols, kind, name) };
        let body = self.body(record, 1);
        let natural = Layout::new(self.cx).natural(record);
        let _ = match natural {
            true => writeln!(self.text, "\n{head} {{\n{body}}};"),
            false => writeln!(self.text, "\n#pragma pack(push, 1)\n{head} {{\n{body}}};\n#pragma pack(pop)"),
        };
    }

    /// Writes first what the fields contain.
    fn parts(&mut self, record: &Record, depth: usize) {
        for f in &record.fields {
            if let Some(inner) = unnamed(&self.cx.program.symbols, f) {
                if depth < 100 {
                    self.parts(inner, depth + 1);
                }
                continue;
            }
            let mut t = &f.t;
            let mut direct = true;
            while let CType::Array(inner, _) | CType::Pointer(inner) = t {
                direct &= matches!(t, CType::Array(..));
                t = inner;
            }
            match t {
                CType::Record(n) if direct => self.define(n, depth + 1),
                CType::Record(n) => self.pointed.push(n.clone()),
                CType::Named(n) => self.named(n, depth + 1),
                CType::Listed(n, ..) => self.list(n),
                _ => {}
            }
        }
    }

    /// A type named by one word, or a structure whose content is not known.
    fn named(&mut self, name: &str, depth: usize) {
        self.list(name);
        let program = self.cx.program;
        let known = program.symbols.records.contains_key(name) || name.contains(' ') && !name.starts_with("long ");
        if known || program.pack.library_type(name, &program.image).is_some() {
            self.define(name, depth);
        }
    }

    fn body(&self, record: &Record, depth: usize) -> String {
        let symbols = &self.cx.program.symbols;
        let layout = Layout::new(self.cx);
        let natural = layout.natural(record);
        let pad = "    ".repeat(depth);
        let mut out = String::new();
        let mut bit = 0;
        let mut gaps = 0;
        let mut gap = |out: &mut String, from: u64, to: u64| {
            if natural || record.union || to <= from {
                return;
            }
            let loose = (8 - from % 8) % 8;
            let first = loose.min(to - from);
            if first > 0 {
                let _ = writeln!(out, "{pad}uint8_t : {first};");
            }
            let bytes = (to - from - first) / 8;
            if bytes > 0 {
                gaps += 1;
                let _ = writeln!(out, "{pad}uint8_t padding{gaps}[{bytes}];");
            }
            let rest = (to - from - first) % 8;
            if rest > 0 {
                let _ = writeln!(out, "{pad}uint8_t : {rest};");
            }
        };
        for (i, f) in record.fields.iter().enumerate() {
            let start = f.offset * 8 + f.bits.map_or(0, |b| u64::from(b.0));
            gap(&mut out, bit, start);
            if let Some((_, n)) = f.bits {
                let _ = writeln!(out, "{pad}{} : {n};", f.t.declare(&f.name));
                bit = start + u64::from(n);
                continue;
            }
            bit = start + symbols.size(&f.t) * 8;
            if let Some(inner) = unnamed(symbols, f).filter(|_| depth < 20) {
                let kind = if inner.union { "union" } else { "struct" };
                let _ = writeln!(out, "{pad}{kind} {{\n{}{pad}}};", self.body(inner, depth + 1));
                continue;
            }
            let text = match &f.t {
                CType::Array(t, 0) if i + 1 == record.fields.len() && i > 0 && !record.union => t.declare(&format!("{}[]", f.name)),
                t => t.declare(&f.name),
            };
            let _ = writeln!(out, "{pad}{text};");
        }
        gap(&mut out, bit, record.size * 8);
        out
    }
}

/// Positions that a C compiler gives to the fields.
struct Layout<'a> {
    symbols: &'a Symbols,
    /// Bits of different types share no memory, as Microsoft compilers do.
    apart: bool,
    most: u64,
}

impl<'a> Layout<'a> {
    fn new(cx: &'a Context) -> Layout<'a> {
        let apart = cx.program.image.format == Format::Pe;
        Layout { symbols: &cx.program.symbols, most: cx.most_aligned(), apart }
    }

    /// Whether the declaration alone gives the positions of the symbols.
    fn natural(&self, record: &Record) -> bool {
        let mut bit = 0;
        let mut most = 1;
        let mut size = 0;
        // Type of the bits before, and the end of its memory.
        let mut shared = (0, 0);
        for f in &record.fields {
            let align = self.symbols.alignment(&f.t, self.most);
            most = most.max(align);
            let mut start = if record.union { 0 } else { bit };
            let place;
            if let Some((first, n)) = f.bits {
                let unit = (self.symbols.size(&f.t) * 8).max(8);
                if self.apart && (shared.0 != unit || start + u64::from(n) > shared.1) {
                    start = start.max(shared.1).next_multiple_of(unit);
                    shared = (unit, start + unit);
                }
                place = if start % unit + u64::from(n) > unit { start.next_multiple_of(unit) } else { start };
                if place != f.offset * 8 + u64::from(first) {
                    return false;
                }
                bit = place + u64::from(n);
                size = size.max(shared.1);
            } else {
                start = if record.union { 0 } else { start.max(shared.1) };
                shared = (0, 0);
                place = start.next_multiple_of(align * 8);
                if place != f.offset * 8 {
                    return false;
                }
                bit = place + self.symbols.size(&f.t) * 8;
            }
            size = size.max(bit);
        }
        size.div_ceil(8).next_multiple_of(most) == record.size
    }
}

/// Text for the value of a global variable, or nothing when it is all zeros.
/// `scalar` writes one value that is not a structure, from its address.
pub fn value(cx: &Context, addr: u64, t: &CType, scalar: &dyn Fn(u64, u64, &CType) -> String) -> Option<String> {
    let symbols = &cx.program.symbols;
    if symbols.size(t) > VALUE_LIMIT {
        return None;
    }
    part(cx, addr, t, scalar, 0)
}

fn part(cx: &Context, addr: u64, t: &CType, scalar: &dyn Fn(u64, u64, &CType) -> String, depth: usize) -> Option<String> {
    let symbols = &cx.program.symbols;
    let image = &cx.program.image;
    if depth > 20 {
        return None;
    }
    match t {
        CType::Array(element, n) => {
            let size = symbols.size(element);
            if size == 0 {
                return None;
            }
            let n = (*n).min(VALUE_LIMIT / size);
            if **element == CType::Char {
                let bytes: Vec<u8> = (0..n).map(|i| image.read_uint(addr + i, 1).unwrap_or(0) as u8).collect();
                let end = bytes.iter().rposition(|b| *b != 0)? + 1;
                let text = std::str::from_utf8(&bytes[..end]).ok();
                if let Some(text) = text.filter(|t| end < bytes.len() && t.chars().all(|c| !c.is_control() || "\n\t\r".contains(c))) {
                    return Some(super::emit::quote(text));
                }
            }
            let values: Vec<Option<String>> = (0..n).map(|i| part(cx, addr + i * size, element, scalar, depth + 1)).collect();
            list(values, |_| zero(symbols, element))
        }
        CType::Record(name) => {
            let record = symbols.records.get(name)?;
            // The declaration also has the memory that nothing describes.
            let padded = cx.is_object(name).then(|| padded(record, symbols, cx.most_aligned()));
            let record = padded.as_ref().unwrap_or(record);
            if record.union {
                // The first member that shows all of the value.
                let used = (0..record.size).rev().find(|i| image.read_uint(addr + i, 1).is_some_and(|b| b != 0))? + 1;
                let members = || record.fields.iter().enumerate().filter(|f| f.1.bits.is_none());
                let mut whole = members().find(|f| symbols.size(&f.1.t) >= used)?;
                // A number that is not whole was stored as such.
                let float = members().find(|f| matches!(f.1.t, CType::Float(_)) && symbols.size(&f.1.t) >= used);
                if let (Some(float), CType::Int(size, _)) = (float, &whole.1.t) {
                    let v = image.read_uint(addr, u64::from(*size))?;
                    if symbols.size(&float.1.t) == u64::from(*size) && v >> (size * 8 - 12) & 0x7ff > 0x300 && v >> (size * 8 - 1) == 0 {
                        whole = float;
                    }
                }
                let value = part(cx, addr + whole.1.offset, &whole.1.t, scalar, depth + 1)?;
                return Some(match whole {
                    (0, _) => format!("{{{value}}}"),
                    (_, f) if f.name.is_empty() => return None,
                    (_, f) => format!("{{.{} = {value}}}", f.name),
                });
            }
            let values = record.fields.iter().map(|f| match f.bits {
                Some((first, n)) => {
                    let start = f.offset * 8 + u64::from(first);
                    let bytes = (start % 8 + u64::from(n)).div_ceil(8).min(8);
                    let raw = image.read_uint(addr + start / 8, bytes)? >> (start % 8);
                    let raw = raw & (u64::MAX >> (64 - u32::from(n.clamp(1, 64))));
                    let signed = f.t.is_signed() && n < 64 && raw >> (n - 1) & 1 == 1;
                    let value = if signed { raw as i64 - (1 << n) } else { raw as i64 };
                    let listed = matches!(f.t, CType::Listed(..));
                    (raw != 0).then(|| if listed { scalar(addr, value as u64, &f.t) } else { value.to_string() })
                }
                // C cannot give a value to an array without a length here.
                None if matches!(f.t, CType::Array(_, 0)) => None,
                None => part(cx, addr + f.offset, &f.t, scalar, depth + 1),
            });
            list(values.collect(), |i| zero(symbols, &record.fields[i].t))
        }
        t => {
            let size = symbols.size(t);
            let v = if size > 0 && size <= 8 { image.read_uint(addr, size)? } else { 0 };
            (v != 0).then(|| scalar(addr, v, t))
        }
    }
}

fn zero(symbols: &Symbols, t: &CType) -> String {
    match t {
        CType::Record(n) if symbols.records.contains_key(n) => "{0}".to_string(),
        CType::Array(..) => "{0}".to_string(),
        CType::Listed(list, ..) => symbols.lists.get(list).and_then(|l| l.name(0)).unwrap_or("0").to_string(),
        _ => "0".to_string(),
    }
}

/// Values between braces, without the zeros at the end.
fn list(values: Vec<Option<String>>, zero: impl Fn(usize) -> String) -> Option<String> {
    let last = values.iter().rposition(|v| v.is_some())?;
    let items: Vec<String> = values.into_iter().take(last + 1).enumerate().map(|(i, v)| v.unwrap_or_else(|| zero(i))).collect();
    let long = items.iter().map(|i| i.len() + 2).sum::<usize>() > 110;
    if !long {
        return Some(format!("{{{}}}", items.join(", ")));
    }
    let mut lines = vec![String::new()];
    for item in items {
        let line = lines.last_mut()?;
        if !line.is_empty() && line.len() + item.len() > 110 {
            lines.push(item);
        } else {
            if !line.is_empty() {
                line.push_str(", ");
            }
            line.push_str(&item);
        }
    }
    let lines: Vec<String> = lines.iter().map(|l| format!("    {},", l.replace('\n', "\n    "))).collect();
    Some(format!("{{\n{}\n}}", lines.join("\n")))
}

/// Addresses stored in a variable, with the place of each.
pub fn addresses(cx: &Context, addr: u64, t: &CType, out: &mut Vec<u64>, depth: usize) {
    let symbols = &cx.program.symbols;
    if depth > 20 || out.len() > 1 << 16 || symbols.size(t) > VALUE_LIMIT {
        return;
    }
    match t {
        CType::Array(element, n) => {
            let size = symbols.size(element);
            if size > 0 && !matches!(**element, CType::Char | CType::Int(..) | CType::Float(_)) {
                (0..*n).for_each(|i| addresses(cx, addr + i * size, element, out, depth + 1));
            }
        }
        CType::Record(name) => {
            let fields = symbols.records.get(name).map_or(&[][..], |r| &r.fields);
            fields.iter().for_each(|f| addresses(cx, addr + f.offset, &f.t, out, depth + 1));
        }
        CType::Pointer(_) | CType::Function | CType::Method(_) => {
            let word = u64::from(cx.program.image.abi.word());
            out.extend(cx.program.image.read_uint(addr, word).filter(|v| cx.program.image.is_address(addr, *v)));
        }
        _ => {}
    }
}
