use super::*;

struct Pe<'a> {
    r: Reader<'a>,
    base: u64,
    wide: bool,
    /// (address relative to base, memory size, file offset, file size)
    map: Vec<(u64, u64, u64, u64)>,
}

impl Pe<'_> {
    fn offset(&self, rva: u64) -> Result<u64, LoadError> {
        for &(addr, _, offset, size) in &self.map {
            if rva >= addr && rva - addr < size {
                return Ok(offset + (rva - addr));
            }
        }
        err(format!("address 0x{rva:x} is not stored in the file"))
    }

    /// The opposite: the address of a place in the file.
    fn address(&self, place: u64) -> Option<u64> {
        self.map.iter().find(|m| place >= m.2 && place - m.2 < m.3).map(|m| m.0 + (place - m.2))
    }
}

pub fn load(bytes: &[u8]) -> Result<Image, LoadError> {
    let r = Reader(bytes);
    let pe_at = u64::from(r.u32(0x3c)?);
    if r.bytes(pe_at, 4)? != b"PE\0\0" {
        return err("this is a DOS program, not a Windows PE file");
    }
    let coff = pe_at + 4;
    // Libraries of .NET with machine code for a system have its mark in the
    // number of the processor: that of Linux, or of macOS.
    let machine = r.u16(coff)?;
    let marked = [0x7b79, 0x4644].map(|mark| machine ^ mark).into_iter().find(|m| [0x14c, 0x8664, 0xaa64].contains(m));
    let arch = match marked.unwrap_or(machine) {
        0x14c => Arch::X86,
        0x8664 => Arch::X64,
        0xaa64 => Arch::Arm64,
        other => Arch::Other(other),
    };
    let section_count = u64::from(r.u16(coff + 2)?);
    let symbol_table = u64::from(r.u32(coff + 8)?);
    let symbol_count = u64::from(r.u32(coff + 12)?);
    let optional_size = u64::from(r.u16(coff + 16)?);
    let characteristics = r.u16(coff + 18)?;
    let optional = coff + 20;
    let wide = match r.u16(optional)? {
        0x10b => false,
        0x20b => true,
        _ => return err("unknown PE header type"),
    };
    let entry = u64::from(r.u32(optional + 16)?);
    let base = if wide { r.u64(optional + 24)? } else { u64::from(r.u32(optional + 28)?) };
    let directories = optional + if wide { 112 } else { 96 };
    let directory_count = u64::from(r.u32(directories - 4)?);
    let directory = |i: u64| -> (u64, u64) {
        if i >= directory_count {
            return (0, 0);
        }
        let at = directories + i * 8;
        (r.u32(at).unwrap_or(0).into(), r.u32(at + 4).unwrap_or(0).into())
    };

    let mut pe = Pe { r, base, wide, map: Vec::new() };
    let mut sections = Vec::new();
    let string_table = symbol_table + symbol_count * 18;
    for i in 0..section_count {
        let at = optional + optional_size + i * 40;
        let raw_name = r.bytes(at, 8)?;
        let len = raw_name.iter().position(|&b| b == 0).unwrap_or(8);
        let mut name = String::from_utf8_lossy(&raw_name[..len]).into_owned();
        // Long names are stored as `/offset` into the symbol string table.
        if let Some(offset) = name.strip_prefix('/').and_then(|n| n.parse::<u64>().ok()) {
            name = r.name(string_table + offset);
        }
        let mem_size = u64::from(r.u32(at + 8)?);
        let addr = u64::from(r.u32(at + 12)?);
        let file_size = u64::from(r.u32(at + 16)?);
        let offset = u64::from(r.u32(at + 20)?);
        let flags = r.u32(at + 36)?;
        let stored = if mem_size == 0 { file_size } else { file_size.min(mem_size) };
        pe.map.push((addr, mem_size.max(stored), offset, stored));
        sections.push(Section {
            name,
            addr: base.wrapping_add(addr),
            size: mem_size.max(stored),
            data: r.bytes(offset, stored).unwrap_or(&[]).to_vec(),
            write: flags & 0x8000_0000 != 0,
            exec: flags & 0x2000_0000 != 0,
        });
    }

    let mut image = Image {
        format: Format::Pe,
        arch,
        abi: match arch {
            Arch::X86 => Abi::X86,
            Arch::Arm64 => Abi::WinArm64,
            _ => Abi::Win64,
        },
        library: characteristics & 0x2000 != 0,
        guarded: r.u16(optional + 70)? & 0x4000 != 0,
        entry: (entry != 0).then(|| base.wrapping_add(entry)),
        base,
        sections,
        symbols: Vec::new(),
        imports: BTreeMap::new(),
        exports: Vec::new(),
        libraries: Vec::new(),
        unwind: Vec::new(),
        protected: Vec::new(),
        pushed: BTreeMap::new(),
        pieces: Vec::new(),
        got: None,
        settled: (0, 0),
        pointers: BTreeSet::new(),
        debug: BTreeMap::new(),
        build: Vec::new(),
        origin: Default::default(),
        dotnet: Some(directory(14).0).filter(|d| *d != 0).map(|d| base.wrapping_add(d)),
        resources: Default::default(),
        texts: BTreeMap::new(),
        types: Vec::new(),
        told: Default::default(),
    };

    // The program itself never uses these.
    let (symbols, sections) = std::mem::take(&mut image.sections).into_iter().partition(|s| s.name.starts_with(".debug_"));
    image.sections = sections;
    image.debug = symbols.into_iter().map(|s: Section| (s.name, s.data)).collect();
    if symbol_table != 0 {
        coff_symbols(&pe, &mut image, symbol_table, symbol_count, string_table);
    }
    image.build = build(&pe, directory(6)).unwrap_or_default();
    if let Some(symbols) = symbols_inside(&pe, directory(6)) {
        image.debug.insert(crate::dotnet::names::PORTABLE.to_string(), symbols);
    }
    if let Ok(table) = pe.offset(directory(2).0) {
        image.resources = resources::load(r, table, &|a| pe.offset(a));
    }
    // A damaged table is skipped: the rest of the file is still useful.
    let _ = load_imports(&pe, &mut image, directory(1).0);
    load_copied_addresses(&mut image);
    let _ = load_exports(&pe, &mut image, directory(0));
    if arch == Arch::X64 {
        let _ = load_unwind(&pe, &mut image, directory(3));
    } else if arch == Arch::Arm64 {
        let _ = load_unwind_arm64(&pe, &mut image, directory(3));
    } else {
        // Programs made with MinGW.
        for f in super::frames::read(&image) {
            image.unwind.push((f.start, f.end));
            image.protected.extend(f.handler);
            image.pushed.extend(f.pushed);
        }
    }
    Ok(image)
}

/// Symbols inside a program that say they are larger are not read.
const LARGEST_SYMBOLS: usize = 1 << 28;

/// Size and place in the file of the first entry of a kind, in the list of what
/// helps to debug.
fn for_debuggers(pe: &Pe, (table, size): (u64, u64), kind: u32) -> Option<(u64, u64)> {
    let at = pe.offset(table).ok()?;
    let entry = (0..(size / 28).min(100)).map(|i| at + i * 28).find(|e| pe.r.u32(e + 12).ok() == Some(kind))?;
    Some((u64::from(pe.r.u32(entry + 16).ok()?), u64::from(pe.r.u32(entry + 24).ok()?)))
}

/// The symbols that .NET compilers can put inside the program.
fn symbols_inside(pe: &Pe, directory: (u64, u64)) -> Option<Vec<u8>> {
    let (size, data) = for_debuggers(pe, directory, 17)?;
    let packed = pe.r.bytes(data, size).ok()?;
    let length = u32::from_le_bytes(packed.get(4..8)?.try_into().ok()?);
    let whole = packed.starts_with(b"MPDB").then(|| crate::symbols::inflate(&packed[8..], (length as usize).min(LARGEST_SYMBOLS)))?;
    whole.filter(|w| w.len() == length as usize)
}

/// Number that this program shares with its symbols.
fn build(pe: &Pe, directory: (u64, u64)) -> Option<Vec<u8>> {
    let (_, data) = for_debuggers(pe, directory, 2)?;
    (pe.r.bytes(data, 4).ok()? == b"RSDS").then(|| pe.r.bytes(data + 4, 16).ok().map(<[u8]>::to_vec))?
}

fn coff_symbols(pe: &Pe, image: &mut Image, table: u64, count: u64, strings: u64) {
    let r = pe.r;
    let mut i = 0;
    while i < count {
        let at = table + i * 18;
        let Ok(raw) = r.bytes(at, 18) else { break };
        let auxiliary = u64::from(raw[17]);
        i += 1 + auxiliary;
        let name = if raw[..4] == [0; 4] {
            r.name(strings + r.uint(at + 4, 4).unwrap_or(0))
        } else {
            let len = raw[..8].iter().position(|&b| b == 0).unwrap_or(8);
            String::from_utf8_lossy(&raw[..len]).into_owned()
        };
        let value = u64::from(u32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]));
        let section = i16::from_le_bytes([raw[12], raw[13]]);
        let class = raw[16];
        let is_function = raw[15] == 0x02 || (raw[14] == 0x20 && raw[15] == 0);
        // Only external and static symbols that belong to a section.
        if section <= 0 || !matches!(class, 2 | 3) || name.is_empty() || name.starts_with('.') {
            continue;
        }
        let Some(home) = image.sections.get(section as usize - 1) else { continue };
        let kind = match (is_function, home.exec) {
            (true, _) => SymbolKind::Function,
            (false, false) => SymbolKind::Object,
            // Labels inside code are not functions.
            (false, true) => continue,
        };
        let addr = home.addr.wrapping_add(value);
        let name = if image.arch == Arch::X86 { undecorated(&name) } else { name };
        image.symbols.push(Symbol { name, addr, size: 0, kind });
    }
}

/// x86 compilers add `_` before C names, and `@8` after those of functions that
/// remove 8 bytes of parameters. A leading `@` marks `fastcall`.
pub(crate) fn undecorated(name: &str) -> String {
    if let Some(import) = name.strip_prefix("__imp_") {
        return format!("__imp_{}", undecorated(import));
    }
    let plain = name.strip_prefix(['_', '@']).unwrap_or(name);
    match plain.rsplit_once('@') {
        Some((n, bytes)) if !n.is_empty() && !bytes.is_empty() && bytes.bytes().all(|b| b.is_ascii_digit()) => n.to_string(),
        _ => plain.to_string(),
    }
}

fn load_imports(pe: &Pe, image: &mut Image, table: u64) -> Result<(), LoadError> {
    if table == 0 {
        return Ok(());
    }
    let r = pe.r;
    let step = if pe.wide { 8 } else { 4 };
    for i in 0.. {
        let at = pe.offset(table + i * 20)?;
        let lookup = u64::from(r.u32(at)?);
        let name = u64::from(r.u32(at + 12)?);
        let slots = u64::from(r.u32(at + 16)?);
        if name == 0 || slots == 0 {
            break;
        }
        let library = r.name(pe.offset(name)?);
        let lookup = if lookup == 0 { slots } else { lookup };
        for n in 0.. {
            let value = r.uint(pe.offset(lookup + n * step)?, step)?;
            if value == 0 {
                break;
            }
            let by_ordinal = value >> (step * 8 - 1) == 1;
            let name = if by_ordinal {
                format!("{}_ordinal_{}", library.split('.').next().unwrap_or("lib"), value & 0xffff)
            } else {
                r.name(pe.offset(value & 0x7fff_ffff)? + 2)
            };
            let slot = pe.base.wrapping_add(slots + n * step);
            image.imports.insert(slot, Import { name, library: library.clone() });
        }
        image.libraries.push(library);
    }
    Ok(())
}

/// Programs of MinGW correct some places themselves when they start: those that
/// must have the address of an imported variable, which only the import table
/// has. Such a place is then the same as an entry of that table.
fn load_copied_addresses(image: &mut Image) {
    /// What comes before the list: two zeros and the version.
    const START: [u8; 12] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0];
    let word = u32::from(image.abi.word());
    let mut found = Vec::new();
    for s in image.sections.iter().filter(|s| !s.write && !s.exec) {
        let starts = s.data.windows(START.len()).enumerate().step_by(4).filter(|w| w.1 == START);
        for (at, _) in starts {
            // The entry of the table, the place, and the number of bits.
            let entries = s.data[at + START.len()..].chunks_exact(12).map(|e| [0, 4, 8].map(|i| u32::from_le_bytes([e[i], e[i + 1], e[i + 2], e[i + 3]])));
            for [slot, place, bits] in entries {
                let [slot, place] = [slot, place].map(|a| image.base.wrapping_add(a.into()));
                let Some(import) = image.imports.get(&slot) else { break };
                if bits == word * 8 && image.read_uint(place, word.into()) == Some(slot) {
                    found.push((place, import.clone()));
                }
            }
        }
    }
    image.imports.extend(found);
}

fn load_exports(pe: &Pe, image: &mut Image, (table, size): (u64, u64)) -> Result<(), LoadError> {
    if table == 0 {
        return Ok(());
    }
    let r = pe.r;
    let at = pe.offset(table)?;
    let count = u64::from(r.u32(at + 24)?);
    let functions = u64::from(r.u32(at + 28)?);
    let names = u64::from(r.u32(at + 32)?);
    let ordinals = u64::from(r.u32(at + 36)?);
    for i in 0..count {
        let name = r.name(pe.offset(u64::from(r.u32(pe.offset(names + i * 4)?)?))?);
        let ordinal = u64::from(r.u16(pe.offset(ordinals + i * 2)?)?);
        let rva = u64::from(r.u32(pe.offset(functions + ordinal * 4)?)?);
        // An address inside the export table is a forwarder to another library.
        if rva >= table && rva < table + size {
            continue;
        }
        let addr = pe.base.wrapping_add(rva);
        let kind = if image.is_code(addr) { SymbolKind::Function } else { SymbolKind::Object };
        image.exports.push(Symbol { name, addr, size: 0, kind });
    }
    Ok(())
}

fn load_unwind(pe: &Pe, image: &mut Image, (table, size): (u64, u64)) -> Result<(), LoadError> {
    for i in 0..size / 12 {
        let at = pe.offset(table + i * 12)?;
        let start = u64::from(pe.r.u32(at)?);
        let end = u64::from(pe.r.u32(at + 4)?);
        let info = pe.offset(u64::from(pe.r.u32(at + 8)?))?;
        // Chained entries describe a part of another function.
        let chained = pe.r.uint(info, 1)? >> 3 & 4 != 0;
        if start < end {
            let list = if chained { &mut image.pieces } else { &mut image.unwind };
            let (start, end) = (pe.base.wrapping_add(start), pe.base.wrapping_add(end));
            list.push((start, end));
            image.protected.extend(protected(pe, info, start, end));
        }
    }
    Ok(())
}

/// The part of an unwind record of x64 that waits for exceptions.
fn protected(pe: &Pe, info: u64, start: u64, end: u64) -> Option<Protected> {
    let byte = |i: u64| pe.r.uint(info + i, 1).ok();
    if byte(0)? >> 3 & 3 == 0 {
        return None;
    }
    let at = info + 4 + byte(2)?.next_multiple_of(2) * 2;
    let frame = byte(3)?;
    let place = |at: u64| pe.address(at).map(|a| pe.base.wrapping_add(a));
    let handler = pe.base.wrapping_add(pe.r.u32(at).ok()?.into());
    Some(Protected { start, end, handler, data: place(at + 4)?, frame: (frame & 15 != 0).then_some((frame as u8 & 15, (frame as u32 >> 4) * 16)) })
}

/// The same for ARM64, whose records start with sizes.
fn protected_arm64(pe: &Pe, info: u64, start: u64, end: u64) -> Option<Protected> {
    let head = pe.r.u32(info).ok()?;
    if head >> 20 & 1 == 0 {
        return None;
    }
    let (mut at, mut ends, mut codes) = (info + 4, head >> 22 & 31, head >> 27);
    if ends == 0 && codes == 0 {
        let more = pe.r.u32(at).ok()?;
        (at, ends, codes) = (at + 4, more & 0xffff, more >> 16 & 0xff);
    }
    // With this mark, the first number is not the size of a list.
    let ends = if head >> 21 & 1 == 0 { ends } else { 0 };
    let at = at + u64::from(ends + codes) * 4;
    let handler = pe.base.wrapping_add(pe.r.u32(at).ok()?.into());
    Some(Protected { start, end, handler, data: pe.base.wrapping_add(pe.address(at + 4)?), frame: None })
}

/// Entries hold the start of a function, and either its length or the address
/// of a longer record that starts with it.
fn load_unwind_arm64(pe: &Pe, image: &mut Image, (table, size): (u64, u64)) -> Result<(), LoadError> {
    for i in 0..size / 8 {
        let at = pe.offset(table + i * 8)?;
        let start = u64::from(pe.r.u32(at)?);
        let info = pe.r.u32(at + 4)?;
        let words = match info & 3 {
            0 => {
                let info = pe.offset(info.into())?;
                let words = pe.r.u32(info)? & 0x3ffff;
                let first = pe.base.wrapping_add(start);
                image.protected.extend(protected_arm64(pe, info, first, first.saturating_add(u64::from(words) * 4)));
                words
            }
            1 => info >> 2 & 0x7ff,
            // A part of another function.
            _ => continue,
        };
        if words > 0 {
            let start = pe.base.wrapping_add(start);
            image.unwind.push((start, start.saturating_add(u64::from(words) * 4)));
        }
    }
    Ok(())
}
