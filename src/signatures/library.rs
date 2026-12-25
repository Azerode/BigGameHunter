//! Reads the functions of static libraries: archives of ELF or COFF objects.

use super::{Change, Kind, Target};
use crate::image::{err, Arch, Format, LoadError, Reader};
use std::collections::{BTreeMap, HashMap};

/// One function of a library, before it becomes a signature.
#[derive(Debug, Clone)]
pub struct Code {
    /// Names of the function, the first one is the best.
    pub names: Vec<String>,
    pub bytes: Vec<u8>,
    pub changes: Vec<Change>,
}

#[derive(Debug)]
pub struct Library {
    pub target: Target,
    pub functions: Vec<Code>,
    /// Other names of functions and data that the whole library can use.
    pub aliases: HashMap<String, String>,
}

/// What symbols say about a place in an object file.
struct Symbol {
    name: String,
    section: usize,
    at: u64,
    size: u64,
    function: bool,
    /// Finds the real function when the program starts.
    chooses: bool,
    global: bool,
}

#[derive(Default)]
struct Object {
    target: Option<Target>,
    /// Content of the sections that hold code.
    code: BTreeMap<usize, Vec<u8>>,
    symbols: Vec<Symbol>,
    /// Section, place, type, symbol, and what is added to its address.
    moves: Vec<(usize, u64, u32, usize, Option<i64>)>,
}

/// Reads an archive, or a single object file. `known` tells which names the
/// reader knows best.
pub fn read(bytes: &[u8], known: &dyn Fn(&str) -> bool) -> Result<Library, LoadError> {
    let mut objects = Vec::new();
    if bytes.starts_with(b"!<arch>\n") {
        let r = Reader(bytes);
        let mut at = 8;
        while let Ok(header) = r.bytes(at, 60) {
            let size = std::str::from_utf8(&header[48..58]).ok().and_then(|s| s.trim().parse::<u64>().ok());
            let Some(size) = size else { return err("the archive is damaged") };
            // Archives can end early when a download was cut.
            let Ok(member) = r.bytes(at + 60, size) else { return err("the archive is truncated") };
            objects.extend(object(member));
            at = (at + 60 + size).next_multiple_of(2);
        }
    } else {
        objects.extend(object(bytes));
    }
    let mut targets = objects.iter().filter_map(|o| o.target);
    let Some(target) = targets.next() else { return err("this file contains no object file for x64, x86 or ARM64") };
    if targets.any(|t| t != target) {
        return err("this library is made for several processors");
    }
    let mut out = Library { target, functions: Vec::new(), aliases: HashMap::new() };
    for o in &objects {
        functions(o, target, known, &mut out);
    }
    Ok(out)
}

fn object(bytes: &[u8]) -> Option<Object> {
    let r = Reader(bytes);
    let read = if bytes.starts_with(b"\x7fELF") { elf(r) } else { coff(r) };
    read.ok().filter(|o| o.target.is_some())
}

fn elf(r: Reader) -> Result<Object, LoadError> {
    let wide = r.uint(4, 1)? == 2;
    let arch = match (r.u16(18)?, r.uint(5, 1)?) {
        (3, 1) => Arch::X86,
        (62, 1) => Arch::X64,
        (183, 1) => Arch::Arm64,
        _ => return err("another processor"),
    };
    let mut out = Object { target: Some(Target { arch, format: Format::Elf }), ..Object::default() };
    let w: u64 = if wide { 8 } else { 4 };
    let table = r.uint(24 + 2 * w, w)?;
    let counts = 24 + 3 * w + 4 + 6;
    let (entry, count) = (u64::from(r.u16(counts)?), u64::from(r.u16(counts + 2)?));
    // Type, flags, offset, size, link, info.
    let mut sections = Vec::new();
    for i in 0..count {
        let at = table.saturating_add(i * entry);
        let word = |n: u64| r.uint(at + 8 + n * w, w);
        sections.push((r.u32(at + 4)?, word(0)?, word(2)?, word(3)?, r.u32(at + 8 + 4 * w)?, r.u32(at + 12 + 4 * w)?));
    }
    for (i, &(kind, flags, offset, size, link, applies)) in sections.iter().enumerate() {
        match kind {
            1 if flags & 4 != 0 => {
                out.code.insert(i, r.bytes(offset, size)?.to_vec());
            }
            2 => {
                let names = sections.get(link as usize).map_or(0, |s| s.2);
                let entry = if wide { 24 } else { 16 };
                for n in 0..size / entry {
                    let at = offset + n * entry;
                    let (info, section, value, size) = if wide {
                        (r.uint(at + 4, 1)?, r.u16(at + 6)?, r.u64(at + 8)?, r.u64(at + 16)?)
                    } else {
                        (r.uint(at + 12, 1)?, r.u16(at + 14)?, r.uint(at + 4, 4)?, r.uint(at + 8, 4)?)
                    };
                    out.symbols.push(Symbol {
                        name: r.name(names + u64::from(r.u32(at)?)),
                        section: section.into(),
                        at: value,
                        size,
                        function: matches!(info & 15, 2 | 10),
                        chooses: info & 15 == 10,
                        global: info >> 4 != 0,
                    });
                }
            }
            4 | 9 => {
                let entry = (if kind == 4 { 3 } else { 2 }) * w;
                for n in 0..size / entry {
                    let at = offset + n * entry;
                    let info = r.uint(at + w, w)?;
                    let (symbol, t) = if wide { (info >> 32, info as u32) } else { (info >> 8, info as u32 & 0xff) };
                    let added = if kind == 4 { Some(r.uint(at + 2 * w, w)? as i64) } else { None };
                    out.moves.push((applies as usize, r.uint(at, w)?, t, symbol as usize, added));
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

fn coff(r: Reader) -> Result<Object, LoadError> {
    let arch = match r.u16(0)? {
        0x14c => Arch::X86,
        0x8664 => Arch::X64,
        0xaa64 => Arch::Arm64,
        _ => return err("another processor"),
    };
    let mut out = Object { target: Some(Target { arch, format: Format::Pe }), ..Object::default() };
    let (table, count) = (u64::from(r.u32(8)?), u64::from(r.u32(12)?));
    let strings = table + count * 18;
    let first = 20 + u64::from(r.u16(16)?);
    for i in 0..u64::from(r.u16(2)?) {
        let at = first + i * 40;
        if r.u32(at + 36)? & 0x20 == 0 {
            continue;
        }
        let section = i as usize + 1;
        out.code.insert(section, r.bytes(r.u32(at + 20)?.into(), r.u32(at + 16)?.into())?.to_vec());
        let moves = u64::from(r.u32(at + 24)?);
        for n in 0..u64::from(r.u16(at + 32)?) {
            let at = moves + n * 10;
            out.moves.push((section, r.u32(at)?.into(), r.u16(at + 8)?.into(), r.u32(at + 4)? as usize, None));
        }
    }
    let mut skip = 0;
    for i in 0..count {
        let at = table + i * 18;
        let name = if r.u32(at)? == 0 { r.name(strings + u64::from(r.u32(at + 4)?)) } else { {
            let raw = r.bytes(at, 8)?;
            String::from_utf8_lossy(raw.split(|b| *b == 0).next().unwrap_or(raw)).into_owned()
        } };
        let class = r.uint(at + 16, 1)?;
        // Extra records are kept, because the other tables count them.
        let real = skip == 0;
        skip = if real { r.uint(at + 17, 1)? } else { skip - 1 };
        let name = if arch == Arch::X86 { crate::image::undecorated(&name) } else { name };
        out.symbols.push(Symbol {
            name: if real { name } else { String::new() },
            section: usize::from(r.u16(at + 12)?),
            at: r.u32(at + 8)?.into(),
            size: 0,
            function: real && r.u16(at + 14)? >> 4 == 2 && matches!(class, 2 | 3),
            chooses: false,
            global: matches!(class, 2 | 105),
        });
    }
    // Nothing gives the size: a function ends before the next one.
    let mut starts: Vec<(usize, u64)> = out.symbols.iter().filter(|s| s.function).map(|s| (s.section, s.at)).collect();
    starts.sort_unstable();
    for s in out.symbols.iter_mut().filter(|s| s.function) {
        let Some(code) = out.code.get(&s.section) else { continue };
        let next = starts.iter().find(|n| n.0 == s.section && n.1 > s.at).map_or(code.len() as u64, |n| n.1);
        let body = code.get(s.at as usize..next as usize).unwrap_or(&[]);
        s.size = without_padding(body, arch) as u64;
    }
    Ok(out)
}

/// Length of a function without the bytes that align the next one.
fn without_padding(code: &[u8], arch: Arch) -> usize {
    let mut end = 0;
    let mut at = 0;
    while at < code.len() {
        let (length, padding) = match arch {
            Arch::Arm64 => {
                let word = code.get(at..at + 4).map_or(0, |w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]));
                (4, matches!(word, 0 | 0xd503_201f))
            }
            _ => match crate::x64::decode(&code[at..], 0, arch == Arch::X64) {
                Some(i) => (i.end() as usize, matches!(i.name, "nop" | "int3")),
                None => return code.len(),
            },
        };
        at += length;
        if !padding {
            end = at.min(code.len());
        }
    }
    end
}

/// Most bytes of a function that does nothing, or only returns a constant.
const EMPTY: u64 = 8;

/// The public name that says most, among the names of one place.
fn rank(name: &str, global: bool, known: &dyn Fn(&str) -> bool) -> (bool, bool, usize, usize, String) {
    let inner = name.len() - name.trim_start_matches('_').len();
    (!known(name), !global, inner, name.len(), name.to_string())
}

fn functions(o: &Object, target: Target, known: &dyn Fn(&str) -> bool, out: &mut Library) {
    // Names of each place, the best first.
    let mut places: BTreeMap<(usize, u64), Vec<&Symbol>> = BTreeMap::new();
    for s in o.symbols.iter().filter(|s| s.section != 0 && s.section < 0xff00 && !s.name.is_empty()) {
        // Labels of the assembler, and names of sections, are no names.
        if s.function || s.global {
            places.entry((s.section, s.at)).or_default().push(s);
        }
    }
    for list in places.values_mut() {
        list.sort_by_key(|s| rank(&s.name, s.global, known));
        // An empty function often stands for several others, and a program can
        // replace each of them apart. They are not the same function.
        if list.iter().any(|s| s.function && (1..=EMPTY).contains(&s.size)) {
            continue;
        }
        for s in list.iter().filter(|s| s.global) {
            out.aliases.insert(s.name.clone(), list[0].name.clone());
        }
    }
    let mut moves: BTreeMap<usize, Vec<(u64, u32, usize, Option<i64>)>> = BTreeMap::new();
    for m in &o.moves {
        moves.entry(m.0).or_default().push((m.1, m.2, m.3, m.4));
    }
    for (&(section, at), list) in &places {
        let Some(f) = list.iter().filter(|s| s.function).max_by_key(|s| s.size) else { continue };
        let code = o.code.get(&section).and_then(|c| c.get(at as usize..at.checked_add(f.size)? as usize));
        let Some(code) = code.filter(|c| !c.is_empty()) else { continue };
        let mut names: Vec<String> = Vec::new();
        for s in list {
            let name = if f.chooses { format!("{}_resolver", s.name) } else { s.name.clone() };
            if !names.contains(&name) {
                names.push(name);
            }
        }
        let mut changes = Vec::new();
        for &(place, kind, symbol, added) in moves.get(&section).into_iter().flatten() {
            let Some(inside) = place.checked_sub(at).filter(|i| *i < f.size) else { continue };
            let Some((before, size, kind)) = describe(target, kind) else { continue };
            // What the reference counts from, besides the end of the field.
            let own = || code.get(inside as usize..inside as usize + 4).map_or(0, |b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]));
            let added = added.unwrap_or_else(|| i64::from(own()) - if target.format == Format::Pe && matches!(kind, Kind::Relative) { 4 } else { 0 });
            let distance = if matches!(kind, Kind::Relative | Kind::Table) { added + 4 } else { added };
            let to = o.symbols.get(symbol).and_then(|s| {
                if s.name.is_empty() || !s.global && !s.function {
                    // A section: another function can be at that place.
                    let place = (s.section, s.at.wrapping_add(distance as u64));
                    return places.get(&place).map(|l| l[0].name.clone());
                }
                (distance == 0).then(|| s.name.clone())
            });
            let start = inside.saturating_sub(before);
            changes.push(Change { at: start as u32, size: (inside - start + size).min(f.size - start) as u8, field: (inside - start) as u8, kind, to });
        }
        changes.sort_by_key(|c| c.at);
        out.functions.push(Code { names, bytes: code.to_vec(), changes });
    }
}

/// For a type of relocation: bytes before the field that linkers rewrite too,
/// size of the field, and how it leads to its target.
fn describe(target: Target, kind: u32) -> Option<(u64, u64, Kind)> {
    Some(match (target.format, target.arch, kind) {
        (_, _, 0) => return None,
        (Format::Elf, Arch::X64, 2 | 4) => (0, 4, Kind::Relative),
        (Format::Elf, Arch::X64, 1) => (0, 8, Kind::Absolute),
        (Format::Elf, Arch::X64, 10 | 11) => (0, 4, Kind::Absolute),
        // Reads of the table of addresses, which linkers turn into plain addresses.
        (Format::Elf, Arch::X64, 9 | 41) => (2, 4, Kind::Table),
        (Format::Elf, Arch::X64, 42) => (3, 4, Kind::Table),
        // Accesses to thread variables become shorter ones.
        (Format::Elf, Arch::X64, 19 | 20) => (4, 12, Kind::Other),
        (Format::Elf, Arch::X64, 22) => (3, 4, Kind::Other),
        (Format::Elf, Arch::X64, 34) => (3, 4, Kind::Other),
        (Format::Elf, Arch::X64, 35) => (0, 2, Kind::Other),
        (Format::Elf, Arch::X64, _) => (0, 4, Kind::Other),
        (Format::Elf, Arch::X86, 1) => (0, 4, Kind::Absolute),
        (Format::Elf, Arch::X86, 2 | 4) => (0, 4, Kind::Relative),
        (Format::Elf, Arch::X86, 3 | 43) => (2, 4, Kind::Other),
        (Format::Elf, Arch::X86, 15 | 16) => (2, 4, Kind::Other),
        (Format::Elf, Arch::X86, 18) => (3, 9, Kind::Other),
        (Format::Elf, Arch::X86, _) => (0, 4, Kind::Other),
        (Format::Elf, _, 282 | 283) => (0, 4, Kind::Branch),
        (Format::Elf, _, 257) => (0, 8, Kind::Absolute),
        (Format::Elf, _, _) => (0, 4, Kind::Other),
        (Format::Pe, Arch::X64, 1) => (0, 8, Kind::Absolute),
        (Format::Pe, Arch::X64, 2) => (0, 4, Kind::Absolute),
        (Format::Pe, Arch::X64, 4) => (0, 4, Kind::Relative),
        (Format::Pe, Arch::X86, 6) => (0, 4, Kind::Absolute),
        (Format::Pe, Arch::X86, 20) => (0, 4, Kind::Relative),
        (Format::Pe, Arch::Arm64, 3) => (0, 4, Kind::Branch),
        (Format::Pe, Arch::Arm64, 14) => (0, 8, Kind::Absolute),
        (Format::Pe, _, _) => (0, 4, Kind::Other),
    })
}
