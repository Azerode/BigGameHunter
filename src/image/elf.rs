use super::*;

const PT_LOAD: u32 = 1;
const PT_DYNAMIC: u32 = 2;
const SHT_SYMTAB: u32 = 2;
const SHT_NOBITS: u32 = 8;
const SHF_WRITE: u64 = 1;
const SHF_ALLOC: u64 = 2;
const SHF_EXEC: u64 = 4;

struct Segment {
    offset: u64,
    addr: u64,
    file_size: u64,
    mem_size: u64,
    flags: u32,
}

struct Elf<'a> {
    r: Reader<'a>,
    wide: bool,
    segments: Vec<Segment>,
}

impl Elf<'_> {
    fn word(&self, offset: u64) -> Result<u64, LoadError> {
        self.r.uint(offset, if self.wide { 8 } else { 4 })
    }

    fn file_offset(&self, addr: u64) -> Option<u64> {
        let s = self.segments.iter().find(|s| addr >= s.addr && addr - s.addr < s.file_size)?;
        s.offset.checked_add(addr - s.addr)
    }

    fn symbols(&self, table: u64, count: u64, names: u64) -> Vec<RawSymbol> {
        let entry = if self.wide { 24 } else { 16 };
        let mut out = Vec::new();
        for i in 0..count {
            let at = table.saturating_add(i * entry);
            let Ok(name) = self.r.u32(at) else { break };
            let fields = if self.wide {
                (self.r.uint(at + 4, 1), self.r.u16(at + 6), self.r.u64(at + 8), self.r.u64(at + 16))
            } else {
                (self.r.uint(at + 12, 1), self.r.u16(at + 14), self.r.uint(at + 4, 4), self.r.uint(at + 8, 4))
            };
            let (Ok(info), Ok(section), Ok(addr), Ok(size)) = fields else { break };
            out.push(RawSymbol {
                name: self.r.name(names.saturating_add(u64::from(name))),
                info: info as u8,
                section,
                addr,
                size,
            });
        }
        out
    }
}

struct RawSymbol {
    name: String,
    info: u8,
    section: u16,
    addr: u64,
    size: u64,
}

impl RawSymbol {
    fn defined(&self) -> Option<Symbol> {
        let kind = match self.info & 15 {
            1 => SymbolKind::Object,
            2 | 10 => SymbolKind::Function,
            _ => return None,
        };
        if self.section == 0 || self.name.is_empty() {
            return None;
        }
        // Drop version suffixes such as `stdout@GLIBC_2.2.5`.
        let name = self.name.split('@').next().unwrap_or_default().to_string();
        Some(Symbol { name, addr: self.addr, size: self.size, kind })
    }
}

pub fn load(bytes: &[u8]) -> Result<Image, LoadError> {
    let r = Reader(bytes);
    let wide = match r.uint(4, 1)? {
        1 => false,
        2 => true,
        _ => return err("unknown ELF class"),
    };
    if r.uint(5, 1)? != 1 {
        return err("big-endian ELF files are not supported");
    }
    let kind = r.u16(16)?;
    let arch = match r.u16(18)? {
        3 => Arch::X86,
        62 => Arch::X64,
        183 => Arch::Arm64,
        other => Arch::Other(other),
    };
    let mut elf = Elf { r, wide, segments: Vec::new() };
    let w: u64 = if wide { 8 } else { 4 };
    let entry = elf.word(24)?;
    let ph_offset = elf.word(24 + w)?;
    let sh_offset = elf.word(24 + 2 * w)?;
    let sizes = 24 + 3 * w + 4;
    let (ph_size, ph_count) = (u64::from(r.u16(sizes + 2)?), u64::from(r.u16(sizes + 4)?));
    let (sh_size, sh_count) = (u64::from(r.u16(sizes + 6)?), u64::from(r.u16(sizes + 8)?));
    let sh_names = u64::from(r.u16(sizes + 10)?);

    let mut dynamic = None;
    for i in 0..ph_count {
        let at = ph_offset.saturating_add(i * ph_size);
        let Ok(kind) = r.u32(at) else { break };
        let field = |n: u64| elf.word(at.saturating_add(if wide { 8 + n * 8 } else { 4 + n * 4 }));
        let segment = Segment {
            offset: field(0)?,
            addr: field(1)?,
            file_size: field(3)?,
            mem_size: field(4)?,
            flags: r.u32(at + if wide { 4 } else { 24 })?,
        };
        match kind {
            PT_LOAD => elf.segments.push(segment),
            PT_DYNAMIC => dynamic = Some(segment),
            _ => {}
        }
    }

    let mut image = Image {
        format: Format::Elf,
        arch,
        abi: match arch {
            Arch::X86 => Abi::X86,
            Arch::Arm64 => Abi::Arm64,
            _ => Abi::SysV,
        },
        library: false,
        guarded: false,
        entry: (entry != 0).then_some(entry),
        base: elf.segments.iter().map(|s| s.addr).min().unwrap_or(0),
        sections: Vec::new(),
        symbols: Vec::new(),
        imports: BTreeMap::new(),
        exports: Vec::new(),
        libraries: Vec::new(),
        unwind: Vec::new(),
        pieces: Vec::new(),
        got: None,
        pointers: BTreeSet::new(),
        debug: BTreeMap::new(),
        build: Vec::new(),
        dotnet: None,
        resources: Default::default(),
        texts: BTreeMap::new(),
    };

    load_sections(&elf, &mut image, sh_offset, sh_size, sh_count, sh_names);
    if image.sections.is_empty() {
        // No usable section table: fall back to the loadable segments.
        for (i, s) in elf.segments.iter().enumerate() {
            let data = r.bytes(s.offset, s.file_size.min(s.mem_size)).unwrap_or(&[]).to_vec();
            image.sections.push(Section {
                name: format!("segment{i}"),
                addr: s.addr,
                size: s.mem_size,
                data,
                write: s.flags & 2 != 0,
                exec: s.flags & 1 != 0,
            });
        }
    }
    let interpreter = image.sections.iter().any(|s| s.name == ".interp");
    image.library = kind == 3 && !interpreter && entry == 0;
    if let Some(dynamic) = dynamic {
        load_dynamic(&elf, &mut image, &dynamic);
    }
    image.unwind = eh_frame(&image);
    if let Some(note) = image.sections.iter().find(|s| s.name == ".note.gnu.build-id") {
        image.build = note.data.get(16..).unwrap_or(&[]).to_vec();
    }
    Ok(image)
}

fn load_sections(elf: &Elf, image: &mut Image, offset: u64, size: u64, count: u64, names: u64) {
    let r = elf.r;
    let w: u64 = if elf.wide { 8 } else { 4 };
    let header = |i: u64| offset.saturating_add(i.saturating_mul(size));
    // name, type, flags, address, offset, size, link
    let read = |i: u64| -> Result<(u32, u32, u64, u64, u64, u64, u32), LoadError> {
        let at = header(i);
        Ok((
            r.u32(at)?,
            r.u32(at.saturating_add(4))?,
            elf.word(at.saturating_add(8))?,
            elf.word(at.saturating_add(8 + w))?,
            elf.word(at.saturating_add(8 + 2 * w))?,
            elf.word(at.saturating_add(8 + 3 * w))?,
            r.u32(at.saturating_add(8 + 4 * w))?,
        ))
    };
    if offset == 0 || size == 0 {
        return;
    }
    let name_table = read(names).map(|h| h.4).unwrap_or(0);
    for i in 0..count {
        let Ok((name, kind, flags, addr, file_offset, len, link)) = read(i) else { break };
        if kind == SHT_SYMTAB {
            if let Ok(strings) = read(u64::from(link)) {
                let entry = if elf.wide { 24 } else { 16 };
                let raw = elf.symbols(file_offset, len / entry, strings.4);
                image.symbols.extend(raw.iter().filter_map(RawSymbol::defined));
            }
        }
        if flags & SHF_ALLOC == 0 && len > 0 && kind != SHT_NOBITS {
            let name = r.name(name_table.saturating_add(u64::from(name)));
            if let Some(data) = r.bytes(file_offset, len).ok().and_then(|d| symbol_section(&name, d, flags, elf.wide)) {
                image.debug.insert(name.replacen(".zdebug", ".debug", 1), data);
            }
        }
        if flags & SHF_ALLOC == 0 || len == 0 {
            continue;
        }
        let data = if kind == SHT_NOBITS { &[][..] } else { r.bytes(file_offset, len).unwrap_or(&[]) };
        image.sections.push(Section {
            name: r.name(name_table.saturating_add(u64::from(name))),
            addr,
            size: len,
            data: data.to_vec(),
            write: flags & SHF_WRITE != 0,
            exec: flags & SHF_EXEC != 0,
        });
    }
    // Thread-local data has addresses that overlap ordinary sections.
    image.sections.retain(|s| s.name != ".tbss");
}

/// Content of a section with symbols, decompressed.
fn symbol_section(name: &str, data: &[u8], flags: u64, wide: bool) -> Option<Vec<u8>> {
    const SHF_COMPRESSED: u64 = 0x800;
    let old = name.starts_with(".zdebug_");
    if !old && !name.starts_with(".debug_") {
        return None;
    }
    let r = Reader(data);
    let (size, start) = if old {
        (r.bytes(4, 8).ok()?.iter().fold(0, |v, b| v << 8 | u64::from(*b)), 12)
    } else if flags & SHF_COMPRESSED != 0 {
        // Only `zlib` is known here.
        if r.u32(0) != Ok(1) {
            return None;
        }
        if wide { (r.u64(8).ok()?, 24) } else { (r.uint(4, 4).ok()?, 12) }
    } else {
        return Some(data.to_vec());
    };
    // This format never shrinks data more than about a thousand times.
    let limit = size.min(data.len() as u64 * 1100) as usize;
    crate::symbols::zlib(data.get(start..)?, limit)
}

fn load_dynamic(elf: &Elf, image: &mut Image, dynamic: &Segment) {
    let r = elf.r;
    let w: u64 = if elf.wide { 8 } else { 4 };
    let mut tags: BTreeMap<u64, u64> = BTreeMap::new();
    let mut needed = Vec::new();
    for i in 0..dynamic.file_size / (2 * w) {
        let at = dynamic.offset.saturating_add(i * 2 * w);
        let (Ok(tag), Ok(value)) = (elf.word(at), elf.word(at.saturating_add(w))) else { break };
        match tag {
            0 => break,
            1 => needed.push(value),
            _ => {
                tags.insert(tag, value);
            }
        }
    }
    let at = |tag: u64| tags.get(&tag).and_then(|&addr| elf.file_offset(addr));
    let (Some(strings), Some(symbols)) = (at(5), at(6)) else { return };
    image.libraries = needed.iter().map(|n| r.name(strings.saturating_add(*n))).collect();

    let string_size = tags.get(&10).copied().unwrap_or(0);
    // The symbol count is not stored. The string table normally follows it.
    let count = strings.checked_sub(symbols).unwrap_or(string_size) / if elf.wide { 24 } else { 16 };
    let table = elf.symbols(symbols, count, strings);
    image.exports = table.iter().filter_map(RawSymbol::defined).collect();
    if image.symbols.is_empty() {
        image.symbols = image.exports.clone();
    }

    image.got = tags.get(&3).copied().filter(|_| image.arch == Arch::X86);
    // x86 files keep the addend at the place to change, others in the table.
    let (table_tag, size_tag, entry_size) = if elf.wide { (7, 8, 24) } else { (17, 18, 8) };
    for (table_tag, size) in [(table_tag, tags.get(&size_tag)), (23, tags.get(&2))] {
        let (Some(base), Some(&size)) = (at(table_tag), size) else { continue };
        for i in 0..size / entry_size {
            let entry = base.saturating_add(i * entry_size);
            let (Ok(place), Ok(info)) = (elf.word(entry), elf.word(entry.saturating_add(w))) else { break };
            let addend = if elf.wide {
                r.u64(entry.saturating_add(16)).unwrap_or(0)
            } else {
                image.read_uint(place, 4).unwrap_or(0)
            };
            let (kind, symbol) =
                if elf.wide { (info as u32, info >> 32) } else { (info as u32 & 0xff, info >> 8) };
            // The same few kinds of entries have other numbers on ARM64.
            let kind = match (image.arch, kind) {
                (Arch::Arm64, 257) => 1,
                (Arch::Arm64, 1025) => 6,
                (Arch::Arm64, 1026) => 7,
                (Arch::Arm64, 1027) => 8,
                (Arch::Arm64, _) => 0,
                (_, k) => k,
            };
            // The addend of an import slot is the address of its stub.
            let addend = if !elf.wide && kind != 1 && kind != 8 { 0 } else { addend };
            match (kind, table.get(symbol as usize)) {
                // Relative: the loader stores base + addend, and we load at the preferred base.
                (8, _) => patch(image, place, addend),
                (1 | 6 | 7, Some(s)) if s.section != 0 => patch(image, place, s.addr.wrapping_add(addend)),
                (1 | 6 | 7, Some(s)) => {
                    let name = s.name.split('@').next().unwrap_or_default().to_string();
                    image.imports.insert(place, Import { name, library: String::new() });
                }
                _ => {}
            }
        }
    }
}

fn patch(image: &mut Image, addr: u64, value: u64) {
    let word = usize::from(image.abi.word());
    if let Some(s) = image.sections.iter_mut().find(|s| s.contains(addr)) {
        image.pointers.insert(addr);
        let at = (addr - s.addr) as usize;
        if let Some(slot) = s.data.get_mut(at..at.saturating_add(word)) {
            slot.copy_from_slice(&value.to_le_bytes()[..word]);
        }
    }
}

/// Reads function ranges from `.eh_frame`, which survives symbol stripping.
fn eh_frame(image: &Image) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    let Some(section) = image.sections.iter().find(|s| s.name == ".eh_frame") else { return out };
    let r = Reader(&section.data);
    let mut at = 0u64;
    while let Ok(len) = r.u32(at) {
        if len == 0 || len == u32::MAX {
            break;
        }
        let id_at = at + 4;
        let next = id_at + u64::from(len);
        let Ok(id) = r.u32(id_at) else { break };
        if id != 0 {
            // Only the encoding used by every x64 toolchain: 4 bytes, relative to the field.
            if pointer_encoding(&r, id_at.wrapping_sub(u64::from(id))) == Some(0x1b) {
                let field = id_at + 4;
                if let (Ok(start), Ok(size)) = (r.u32(field), r.u32(field + 4)) {
                    let start = section.addr.wrapping_add(field).wrapping_add(start as i32 as u64);
                    if image.is_code(start) {
                        out.push((start, start.saturating_add(u64::from(size))));
                    }
                }
            }
        }
        at = next;
    }
    out
}

fn pointer_encoding(r: &Reader, cie: u64) -> Option<u8> {
    let augmentation_at = cie.checked_add(9)?;
    let augmentation = r.name(augmentation_at);
    let mut at = augmentation_at + augmentation.len() as u64 + 1;
    // Skip code alignment, data alignment, return register and augmentation length.
    for _ in 0..4 {
        while r.uint(at, 1).ok()? & 0x80 != 0 {
            at += 1;
        }
        at += 1;
    }
    for c in augmentation.chars().skip(1) {
        match c {
            'R' => return r.uint(at, 1).ok().map(|b| b as u8),
            'L' => at += 1,
            'P' => at += 1 + if r.uint(at, 1).ok()? & 7 == 4 { 8 } else { 4 },
            _ => {}
        }
    }
    None
}
