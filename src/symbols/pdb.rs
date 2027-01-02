//! Reads PDB files, where Microsoft tools keep the symbols of a program.
//!
//! The file holds numbered streams, cut into blocks. One describes the types,
//! one lists the modules, and each module has a stream for its functions.

use super::{own_name, Moving, Place, Spot, Cursor, Field, FrameBase, FunctionSymbols, Local, NamedValues, Names, Record, Symbols, Variable};
use crate::ctype::CType;
use crate::image::{Arch, Image, Reader};
use crate::model::identifier;
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};

const MAGIC: &[u8] = b"Microsoft C/C\x2b\x2b MSF 7.00\r\n\x1aDS\0\0\0";
/// Longest chain of types inside types.
const DEPTH: usize = 40;

mod leaf {
    pub const MODIFIER: u16 = 0x1001;
    pub const POINTER: u16 = 0x1002;
    pub const PROCEDURE: u16 = 0x1008;
    pub const METHOD: u16 = 0x1009;
    pub const ARGUMENTS: u16 = 0x1201;
    pub const FIELDS: u16 = 0x1203;
    pub const BITS: u16 = 0x1205;
    pub const BASE: u16 = 0x1400;
    pub const VIRTUAL_BASE: u16 = 0x1401;
    pub const INDIRECT_BASE: u16 = 0x1402;
    pub const CONTINUED: u16 = 0x1404;
    pub const VIRTUAL_TABLE: u16 = 0x1409;
    pub const ENUMERATE: u16 = 0x1502;
    pub const ARRAY: u16 = 0x1503;
    pub const CLASS: u16 = 0x1504;
    pub const STRUCTURE: u16 = 0x1505;
    pub const UNION: u16 = 0x1506;
    pub const ENUM: u16 = 0x1507;
    pub const MEMBER: u16 = 0x150d;
    pub const STATIC_MEMBER: u16 = 0x150e;
    pub const OVERLOADED: u16 = 0x150f;
    pub const NESTED: u16 = 0x1510;
    pub const ONE_METHOD: u16 = 0x1511;
    pub const INTERFACE: u16 = 0x1519;
}

mod kind {
    pub const END: u16 = 0x0006;
    pub const FRAME: u16 = 0x1012;
    pub const THUNK: u16 = 0x1102;
    pub const BLOCK: u16 = 0x1103;
    pub const MANAGED_LOCAL: u16 = 0x1120;
    pub const GLOBAL_MANAGED: u16 = 0x112a;
    pub const LOCAL_MANAGED: u16 = 0x112b;
    pub const UDT: u16 = 0x1108;
    pub const FRAME_RELATIVE: u16 = 0x110b;
    pub const LOCAL_DATA: u16 = 0x110c;
    pub const GLOBAL_DATA: u16 = 0x110d;
    pub const PUBLIC: u16 = 0x110e;
    pub const LOCAL_FUNCTION: u16 = 0x110f;
    pub const GLOBAL_FUNCTION: u16 = 0x1110;
    pub const REGISTER_RELATIVE: u16 = 0x1111;
    pub const SEPARATED: u16 = 0x1132;
    pub const LOCAL: u16 = 0x113e;
    pub const IN_REGISTER: u16 = 0x1141;
    pub const IN_FRAME: u16 = 0x1142;
    pub const IN_WHOLE_FRAME: u16 = 0x1144;
    pub const NEAR_REGISTER: u16 = 0x1145;
    pub const INLINED: u16 = 0x114d;
    pub const INLINED_END: u16 = 0x114e;
    pub const FUNCTION_END: u16 = 0x114f;
}

/// The streams of a file.
struct Streams<'a> {
    r: Reader<'a>,
    block: u64,
    /// Size of each stream, and where the list of its blocks starts.
    list: Vec<(u64, usize)>,
    blocks: Vec<u32>,
}

impl<'a> Streams<'a> {
    fn open(bytes: &'a [u8]) -> Option<Streams<'a>> {
        if !bytes.starts_with(MAGIC) {
            return None;
        }
        let r = Reader(bytes);
        let at = MAGIC.len() as u64;
        let block = r.uint(at, 4).ok()?;
        if !block.is_power_of_two() || !(512..=1 << 16).contains(&block) {
            return None;
        }
        let size = r.uint(at + 12, 4).ok()?;
        let map = r.uint(at + 20, 4).ok()? * block;
        // The directory is itself cut into blocks, listed one after the other.
        let list: Option<Vec<u32>> = (0..size.div_ceil(block)).map(|i| r.uint(map + i * 4, 4).ok().map(|b| b as u32)).collect();
        let directory = gather(r, block, &list?, size)?;
        let mut words = directory.chunks_exact(4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]));
        let count = words.next()? as usize;
        if count > directory.len() / 4 {
            return None;
        }
        let sizes: Vec<u32> = words.by_ref().take(count).collect();
        let mut start = 0;
        let list = sizes
            .into_iter()
            .map(|size| {
                let size = if size == u32::MAX { 0 } else { u64::from(size) };
                let first = start;
                start += size.div_ceil(block) as usize;
                (size, first)
            })
            .collect();
        Some(Streams { r, block, list, blocks: words.collect() })
    }

    fn get(&self, n: u64) -> Option<Vec<u8>> {
        let &(size, first) = self.list.get(usize::try_from(n).ok()?)?;
        let count = size.div_ceil(self.block) as usize;
        gather(self.r, self.block, self.blocks.get(first..first.checked_add(count)?)?, size)
    }
}

impl Streams<'_> {
    /// One of the streams that the list of modules names at its end.
    fn other(&self, modules: &[u8], index: u64) -> Option<Vec<u8>> {
        let r = Reader(modules);
        // The lists before the one that names these streams.
        let sizes: Option<Vec<u64>> = [24, 28, 32, 36, 40, 52].into_iter().map(|at| r.uint(at, 4).ok()).collect();
        let list = 64 + sizes?.iter().sum::<u64>();
        self.get(r.uint(list + index * 2, 2).ok()?)
    }
}

/// Joins blocks. The result is never longer than the file.
fn gather(r: Reader, block: u64, blocks: &[u32], size: u64) -> Option<Vec<u8>> {
    if size > r.0.len() as u64 {
        return None;
    }
    let mut out = Vec::with_capacity(size as usize);
    for b in blocks {
        let rest = (size - out.len() as u64).min(block);
        out.extend_from_slice(r.bytes(u64::from(*b) * block, rest).ok()?);
    }
    (out.len() as u64 == size).then_some(out)
}

/// The number that a program and its symbols share.
pub fn build(bytes: &[u8]) -> Option<Vec<u8>> {
    Some(Streams::open(bytes)?.get(1)?.get(12..28)?.to_vec())
}

pub fn load(image: &Image, bytes: &[u8], out: &mut Symbols) {
    let Some(streams) = Streams::open(bytes) else { return };
    let types = streams.get(2).unwrap_or_default();
    let mut pdb = Pdb::new(&types, image);
    let _ = pdb.read(&streams, out);
    pdb.read_records(out);
    out.lists.append(&mut pdb.lists);
}

/// The stream of each module, and how many of its bytes are symbols.
fn module_streams(modules: &[u8]) -> Vec<(u64, u64)> {
    fn read(modules: &[u8], out: &mut Vec<(u64, u64)>) -> Option<()> {
        let r = Reader(modules);
        let end = 64 + r.uint(24, 4).ok()?;
        let mut at = 64;
        while at + 64 <= end {
            out.push((r.uint(at + 34, 2).ok()?, r.uint(at + 36, 4).ok()?));
            let mut c = Cursor { r, at: at + 64 };
            (c.text()?, c.text()?);
            at = c.at.next_multiple_of(4);
        }
        Some(())
    }
    let mut out = Vec::new();
    let _ = read(modules, &mut out);
    out
}

/// A local variable of a .NET method, and the code where it has this name.
#[derive(Debug)]
pub struct ManagedLocal {
    /// Row of the method in the tables of the program.
    pub method: u32,
    pub slot: u32,
    pub start: u32,
    pub end: u32,
    pub name: String,
}

/// The variables of the methods of a .NET program.
pub fn managed_locals(bytes: &[u8]) -> Vec<ManagedLocal> {
    let mut out = Vec::new();
    let Some(streams) = Streams::open(bytes) else { return out };
    let modules = streams.get(3).unwrap_or_default();
    for (stream, size) in module_streams(&modules) {
        let Some(mut data) = streams.get(stream) else { continue };
        data.truncate(size as usize);
        let mut method = (0, 0);
        // The parts of the method around the record, from the largest.
        let mut parts: Vec<(u32, u32)> = Vec::new();
        for (kind, data) in records(&data, 4) {
            let _ = managed(kind, &mut cursor(data), &mut method, &mut parts, &mut out);
        }
    }
    // Linkers can put the methods in another order, and say which.
    if let Some(order) = streams.other(&modules, 6).filter(|o| !o.is_empty()) {
        out.iter_mut().for_each(|l| l.method = Reader(&order).u32(u64::from(l.method) * 4).unwrap_or(0));
    }
    out
}

/// Reads a record. `method` is the row of the method and where its code starts.
fn managed(kind: u16, c: &mut Cursor, method: &mut (u32, u64), parts: &mut Vec<(u32, u32)>, out: &mut Vec<ManagedLocal>) -> Option<()> {
    match kind {
        kind::GLOBAL_MANAGED | kind::LOCAL_MANAGED => {
            (c.uint(8)?, c.uint(4)?);
            let size = c.uint(4)? as u32;
            c.uint(8)?;
            let token = c.uint(4)? as u32;
            *method = (token & 0xff_ffff, c.uint(4)?);
            *parts = vec![(0, size)];
        }
        kind::BLOCK => {
            c.uint(8)?;
            let size = c.uint(4)? as u32;
            let start = c.uint(4)?.saturating_sub(method.1) as u32;
            parts.push((start, start.saturating_add(size)));
        }
        kind::END => _ = parts.pop(),
        kind::MANAGED_LOCAL => {
            let slot = c.uint(4)? as u32;
            (c.uint(8)?, c.uint(4)?);
            let &(start, end) = parts.last()?;
            out.push(ManagedLocal { method: method.0, slot, start, end, name: name(c)? });
        }
        _ => {}
    }
    Some(())
}

/// Position and size of each record of a stream, with its kind.
fn records(data: &[u8], mut at: u64) -> Vec<(u16, &[u8])> {
    let r = Reader(data);
    let mut out = Vec::new();
    while let (Ok(length), Ok(kind)) = (r.uint(at, 2), r.uint(at + 2, 2)) {
        let Some(body) = length.checked_sub(2).and_then(|n| r.bytes(at + 4, n).ok()) else { break };
        out.push((kind as u16, body));
        at += 2 + length;
    }
    out
}

fn cursor(data: &[u8]) -> Cursor<'_> {
    Cursor { r: Reader(data), at: 0 }
}

/// A number stored in as few bytes as possible.
fn number(c: &mut Cursor) -> Option<u64> {
    let first = c.uint(2)?;
    let signed = |v: u64, bits: u32| ((v << (64 - bits)) as i64 >> (64 - bits)) as u64;
    Some(match first {
        0..=0x7fff => first,
        0x8000 => signed(c.uint(1)?, 8),
        0x8001 => signed(c.uint(2)?, 16),
        0x8002 => c.uint(2)?,
        0x8003 => signed(c.uint(4)?, 32),
        0x8004 => c.uint(4)?,
        0x8009 | 0x800a => c.uint(8)?,
        _ => return None,
    })
}

fn name(c: &mut Cursor) -> Option<String> {
    c.text().map(|t| String::from_utf8_lossy(t).into_owned())
}

/// Names that compilers give to structures without one.
/// Name of a type for the reader. The type of a field can have none of its own
/// and still be known by that field: `outer::<unnamed-type-field>`.
fn plain_name(name: &str) -> Option<String> {
    let by_field = name.strip_suffix('>').and_then(|n| n.split_once("::")).filter(|_| name.contains("::<unnamed-type-"));
    match by_field {
        Some((outer, rest)) if !is_unnamed(outer) => {
            let rest = rest.replace("<unnamed-tag>::", "").replace("<unnamed-type-", "").replace('>', "");
            Some(format!("{outer}::{rest}"))
        }
        _ => Some(name.to_string()).filter(|n| !is_unnamed(n)),
    }
}

fn is_unnamed(name: &str) -> bool {
    name.is_empty() || name.contains("<unnamed") || name.contains("<anonymous") || name.contains("__unnamed")
}

struct Pdb<'a> {
    types: Vec<(u16, &'a [u8])>,
    /// Number of the first type of the file. Smaller ones are built in.
    first: u32,
    arch: Arch,
    word: u8,
    /// Complete structures by name, for those that are only announced.
    complete: HashMap<String, u32>,
    /// Names given to structures without one, by type.
    typedefs: HashMap<u32, String>,
    known: HashMap<u32, CType>,
    names: Names,
    lists: BTreeMap<String, NamedValues>,
    waiting: Vec<(String, u32)>,
    sizes: HashMap<String, u64>,
}

/// What a type record says about a structure.
struct Shape {
    union: bool,
    announced: bool,
    fields: u32,
    size: u64,
    name: String,
    /// Tells apart structures of the same name.
    unique: String,
}

/// A type whose values have names.
struct Enumeration {
    announced: bool,
    /// What its values are.
    number: u32,
    fields: u32,
    name: String,
    unique: String,
}

/// Reads one value of an enumeration, or the place of the next ones.
fn named_value(c: &mut Cursor, out: &mut Vec<(String, u64)>, next: &mut Option<u32>) -> Option<()> {
    while c.r.uint(c.at, 1).ok()? >= 0xf0 {
        c.uint(1)?;
    }
    match c.uint(2)? as u16 {
        leaf::ENUMERATE => {
            c.uint(2)?;
            let value = number(c)?;
            out.push((identifier(&name(c)?), value));
        }
        leaf::CONTINUED => {
            c.uint(2)?;
            *next = Some(c.uint(4)? as u32);
        }
        _ => return None,
    }
    Some(())
}

impl<'a> Pdb<'a> {
    fn new(types: &'a [u8], image: &Image) -> Pdb<'a> {
        let r = Reader(types);
        let header = |at| r.uint(at, 4).unwrap_or(0);
        let mut out = Pdb {
            types: records(types, header(4).max(1)),
            first: header(8) as u32,
            arch: image.arch,
            word: image.abi.word(),
            complete: HashMap::new(),
            typedefs: HashMap::new(),
            known: HashMap::new(),
            names: Names::default(),
            lists: BTreeMap::new(),
            waiting: Vec::new(),
            sizes: HashMap::new(),
        };
        // Several modules can have their own version. The largest says most.
        let mut sizes: HashMap<String, u64> = HashMap::new();
        for i in 0..out.types.len() as u32 {
            let t = out.first.wrapping_add(i);
            if let Some(s) = out.shape(t).filter(|s| !s.announced && plain_name(&s.name).is_some()) {
                if sizes.get(&s.unique).is_none_or(|size| *size < s.size) {
                    sizes.insert(s.unique.clone(), s.size);
                    out.complete.insert(s.unique, t);
                }
            }
            if let Some(e) = out.enumeration(t).filter(|e| !e.announced && plain_name(&e.name).is_some()) {
                out.complete.entry(e.unique).or_insert(t);
            }
        }
        out
    }

    fn record(&self, t: u32) -> Option<(u16, Cursor<'a>)> {
        let &(kind, data) = self.types.get(t.checked_sub(self.first)? as usize)?;
        Some((kind, cursor(data)))
    }

    fn shape(&self, t: u32) -> Option<Shape> {
        let (kind, mut c) = self.record(t)?;
        let union = kind == leaf::UNION;
        if !union && !matches!(kind, leaf::CLASS | leaf::STRUCTURE | leaf::INTERFACE) {
            return None;
        }
        c.uint(2)?;
        let properties = c.uint(2)?;
        let fields = c.uint(4)? as u32;
        if !union {
            c.uint(8)?;
        }
        let size = number(&mut c)?;
        let own = name(&mut c)?;
        let unique = if properties & 0x200 != 0 { name(&mut c) } else { None };
        let unique = unique.unwrap_or_else(|| own.clone());
        Some(Shape { union, announced: properties & 0x80 != 0, fields, size, name: own, unique })
    }

    fn read(&mut self, streams: &Streams, out: &mut Symbols) -> Option<()> {
        let modules = streams.get(3)?;
        let shared = Reader(&modules).uint(20, 2).ok().and_then(|n| streams.get(n)).unwrap_or_default();
        let shared = records(&shared, 0);
        for (kind, data) in &shared {
            if *kind == kind::UDT {
                let mut c = cursor(data);
                let (Some(t), Some(name)) = (c.uint(4), name(&mut c)) else { continue };
                let unnamed = self.shape(t as u32).map(|s| s.name).or_else(|| self.enumeration(t as u32).map(|e| e.name)).is_some_and(|n| is_unnamed(&n));
                if unnamed {
                    self.typedefs.entry(t as u32).or_insert(name);
                }
            }
        }
        let headers = streams.other(&modules, 5)?;
        let sections: Vec<u64> = headers.chunks_exact(40).map(|h| u64::from(u32::from_le_bytes([h[12], h[13], h[14], h[15]]))).collect();
        let place = |section: u64, offset: u64| Some(out.base + sections.get((section as usize).checked_sub(1)?)? + offset);

        let mut found = Found::default();
        for (stream, bytes) in module_streams(&modules) {
            let Some(mut data) = streams.get(stream) else { continue };
            data.truncate(bytes as usize);
            let mut own = Found::default();
            self.module(&records(&data, 4), &place, &mut own);
            let detailed = |f: &FunctionSymbols| !f.params.is_empty() || !matches!(f.result, None | Some(CType::Void));
            // Some files only have names and lines: then nothing says that their
            // functions receive nothing.
            if !own.functions.values().any(detailed) {
                own.functions.values_mut().for_each(|f| f.changed = true);
            }
            found.add(own);
        }
        self.module(&shared, &place, &mut found);
        out.functions.extend(found.functions);
        out.variables.extend(found.variables);
        out.publics.extend(found.publics);
        Some(())
    }

    fn module(&mut self, list: &[(u16, &[u8])], place: &dyn Fn(u64, u64) -> Option<u64>, out: &mut Found) {
        let mut current: Option<Open> = None;
        let mut depth = 0;
        for (kind, data) in list {
            let mut c = cursor(data);
            let _ = self.symbol(*kind, &mut c, place, &mut current, &mut depth, out);
        }
    }

    fn symbol(
        &mut self,
        kind: u16,
        c: &mut Cursor,
        place: &dyn Fn(u64, u64) -> Option<u64>,
        current: &mut Option<Open>,
        depth: &mut usize,
        out: &mut Found,
    ) -> Option<()> {
        match kind {
            kind::LOCAL_FUNCTION | kind::GLOBAL_FUNCTION => {
                *depth = 1;
                c.uint(8)?;
                c.uint(4)?;
                let size = c.uint(4)?;
                c.uint(8)?;
                let t = c.uint(4)? as u32;
                let (offset, section) = (c.uint(4)?, c.uint(2)?);
                c.uint(1)?;
                let name = name(c)?;
                let mut f = FunctionSymbols { name, size, ..FunctionSymbols::default() };
                let arguments = self.prototype(t, &mut f);
                let open = Open { addr: place(section, offset)?, f, arguments, seen: 0, bases: [0; 2], variable: None, moving: None, framed: None, copied: Vec::new() };
                *current = Some(open);
            }
            kind::BLOCK | kind::INLINED | kind::THUNK | kind::SEPARATED => {
                *depth += 1;
                if let Some(open) = current.as_mut().filter(|_| kind == kind::INLINED) {
                    open.copied.push(*depth);
                }
            }
            kind::END | kind::INLINED_END | kind::FUNCTION_END => {
                *depth = depth.saturating_sub(1);
                if let Some(open) = current {
                    open.copied.retain(|d| d <= depth);
                }
                if *depth == 0 {
                    if let Some(open) = current.take() {
                        out.functions.entry(open.addr).or_insert(open.f);
                    }
                }
            }
            kind::FRAME => {
                c.uint(8)?;
                c.uint(8)?;
                c.uint(6)?;
                let flags = c.uint(4)?;
                // Registers for the variables and for the parameters.
                current.as_mut()?.bases = [flags >> 14 & 3, flags >> 16 & 3];
            }
            kind::LOCAL_DATA | kind::GLOBAL_DATA => {
                let t = c.uint(4)? as u32;
                let (offset, section) = (c.uint(4)?, c.uint(2)?);
                let own = identifier(&name(c)?);
                let name = current.as_ref().map_or(own.clone(), |open| format!("{}_{own}", identifier(&open.f.name)));
                let t = self.ctype(t, 0);
                out.variables.entry(place(section, offset)?).or_insert(Variable { name, t });
            }
            kind::PUBLIC => {
                let flags = c.uint(4)?;
                let (offset, section) = (c.uint(4)?, c.uint(2)?);
                let name = plain(&name(c)?, self.arch);
                // Texts and other constants have invented names.
                let written = name.starts_with('?') && !name.starts_with("??_C") || name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | ':'));
                if written || flags & 2 != 0 {
                    out.publics.push((place(section, offset)?, name, flags & 2 != 0));
                }
            }
            kind::REGISTER_RELATIVE => {
                let offset = c.uint(4)? as i32;
                let t = c.uint(4)? as u32;
                let register = c.uint(2)?;
                let name = name(c)?;
                let base = self.base(register);
                self.local(current.as_mut()?, name, t, base.map(|b| (b, offset)), *depth);
            }
            kind::FRAME_RELATIVE => {
                let offset = c.uint(4)? as i32;
                let t = c.uint(4)? as u32;
                let name = name(c)?;
                self.local(current.as_mut()?, name, t, Some((FrameBase::FramePointer, offset)), *depth);
            }
            kind::LOCAL => {
                let t = c.uint(4)? as u32;
                let parameter = c.uint(2)? & 1 != 0;
                let name = name(c)?;
                let open = current.as_mut()?;
                if parameter {
                    self.local(open, name.clone(), t, None, *depth);
                }
                open.variable = Some((name, t, parameter));
                (open.moving, open.framed) = (None, None);
            }
            // Where the last variable is.
            kind::IN_REGISTER => {
                let register = self.register(c.uint(2)?)?;
                c.uint(2)?;
                let (offset, section, size) = (c.uint(4)?, c.uint(2)?, c.uint(2)?);
                let start = place(section, offset)?;
                let open = current.as_mut()?;
                let (name, t, _) = open.variable.clone()?;
                let inner = open.copied.len().min(255) as u8;
                if inner > 0 && own_name(&name) {
                    return None;
                }
                let variable = match open.moving {
                    Some(n) => n,
                    None => {
                        let t = self.ctype(t, 0);
                        open.f.moving.push(Moving { name: identifier(&name), t, inner });
                        let variable = open.f.moving.len() - 1;
                        // It does not stay where it was first.
                        if let Some((start, end)) = open.framed.take() {
                            let l = open.f.locals.pop()?;
                            open.f.places.push(Place { variable, at: Spot::Frame(l.base, l.offset), start, end });
                        }
                        variable
                    }
                };
                open.moving = Some(variable);
                // Parts of the range where it is not there.
                let (mut from, end) = (start, start + size);
                while let (Some(gap), Some(size)) = (c.uint(2), c.uint(2)) {
                    let gap = start + gap;
                    if from < gap && gap <= end {
                        open.f.places.push(Place { variable, at: Spot::Register(register), start: from, end: gap });
                    }
                    from = from.max(gap + size);
                }
                if from < end {
                    open.f.places.push(Place { variable, at: Spot::Register(register), start: from, end });
                }
            }
            kind::IN_FRAME | kind::IN_WHOLE_FRAME => {
                let offset = c.uint(4)? as i32;
                let open = current.as_mut()?;
                let (name, t, parameter) = open.variable.clone()?;
                let base = self.frame(open.bases[usize::from(parameter)])?;
                let mut code = || {
                    let (offset, section, size) = (c.uint(4)?, c.uint(2)?, c.uint(2)?);
                    place(section, offset).map(|start| (start, start + size))
                };
                let code = if kind == kind::IN_FRAME { code() } else { None };
                match (open.moving, code) {
                    (Some(variable), Some((start, end))) => {
                        open.f.places.push(Place { variable, at: Spot::Frame(base, offset.into()), start, end });
                    }
                    (None, _) if open.framed.is_none() => {
                        self.place_local(open, name, t, base, offset);
                        open.framed = code;
                        if code.is_none() {
                            open.variable = None;
                        }
                    }
                    _ => {}
                }
            }
            kind::NEAR_REGISTER => {
                let register = c.uint(2)?;
                let flags = c.uint(2)?;
                let offset = c.uint(4)? as i32;
                let open = current.as_mut()?;
                let (name, t, _) = open.variable.take()?;
                if flags == 0 {
                    let base = self.base(register)?;
                    self.place_local(open, name, t, base, offset);
                }
            }
            _ => {}
        }
        Some(())
    }

    /// Register that a function counts positions from, by its short code.
    fn frame(&self, code: u64) -> Option<FrameBase> {
        match (code, self.arch) {
            (1, Arch::X86) => Some(FrameBase::Aligned),
            (1, _) => Some(FrameBase::StackPointer),
            (2, _) => Some(FrameBase::FramePointer),
            _ => None,
        }
    }

    /// The number of a register for the processor, from the one it has here.
    fn register(&self, n: u64) -> Option<u8> {
        let n = n as u16;
        let found = match (self.arch, n) {
            (Arch::X86 | Arch::X64, 1..=4) => n - 1,
            (Arch::X86 | Arch::X64, 9..=16) => n - 9,
            (Arch::X86 | Arch::X64, 17..=24) => n - 17,
            (Arch::X86 | Arch::X64, 154..=161) => 32 + n - 154,
            (Arch::X64, 252..=259) => 40 + n - 252,
            (Arch::X64, 324..=327) => [6, 7, 5, 4][usize::from(n - 324)],
            (Arch::X64, 328..=335) => [0, 3, 1, 2, 6, 7, 5, 4][usize::from(n - 328)],
            (Arch::X64, 336..=367) => 8 + (n - 336) % 8,
            (Arch::Arm64, 10..=40) => n - 10,
            (Arch::Arm64, 50..=80) => n - 50,
            (Arch::Arm64, 100..=131) => 32 + n - 100,
            (Arch::Arm64, 140..=171) => 32 + n - 140,
            (Arch::Arm64, 180..=211) => 32 + n - 180,
            _ => return None,
        };
        Some(found as u8)
    }

    fn base(&self, register: u64) -> Option<FrameBase> {
        match (register, self.arch) {
            (335, Arch::X64) | (21, Arch::X86) | (81, Arch::Arm64) => Some(FrameBase::StackPointer),
            (334, Arch::X64) | (22, Arch::X86) | (79, Arch::Arm64) => Some(FrameBase::FramePointer),
            (30006, Arch::X86) => Some(FrameBase::Aligned),
            _ => None,
        }
    }

    /// The first variables are the parameters, when their types agree.
    fn local(&mut self, open: &mut Open, name: String, t: u32, at: Option<(FrameBase, i32)>, depth: usize) {
        if depth == 1 && open.arguments.get(open.seen) == Some(&t) {
            // Microsoft compilers use this name when the source gives none.
            if name != "__formal" {
                open.f.params[open.seen].name = identifier(&name);
            }
            open.seen += 1;
        }
        if let Some((base, offset)) = at {
            self.place_local(open, name, t, base, offset);
        }
    }

    fn place_local(&mut self, open: &mut Open, name: String, t: u32, base: FrameBase, offset: i32) {
        let t = self.ctype(t, 0);
        open.f.locals.push(Local { name: identifier(&name), t, base, offset: offset.into() });
    }

    /// Reads the type of a function, and gives the types of its parameters.
    fn prototype(&mut self, t: u32, f: &mut FunctionSymbols) -> Vec<u32> {
        let read = |c: &mut Cursor, method: bool| {
            let result = c.uint(4)? as u32;
            let this = if method { (c.uint(4)?, c.uint(4)?).1 as u32 } else { 0 };
            c.uint(4)?;
            Some((result, this, c.uint(4)? as u32))
        };
        let shape = match self.record(t) {
            Some((leaf::PROCEDURE, mut c)) => read(&mut c, false),
            Some((leaf::METHOD, mut c)) => read(&mut c, true),
            _ => None,
        };
        let Some((result, this, list)) = shape else { return Vec::new() };
        let mut arguments = Vec::new();
        if this != 0 {
            arguments.push(this);
        }
        if let Some((leaf::ARGUMENTS, mut c)) = self.record(list) {
            let count = c.uint(4).unwrap_or(0);
            arguments.extend((0..count.min(1000)).map_while(|_| c.uint(4)).map(|t| t as u32));
        }
        // An argument without a type stands for any others, or for a
        // declaration that does not tell them.
        if arguments.last() == Some(&0) {
            f.variadic = arguments.len() > 1;
            arguments.pop();
        }
        f.result = Some(self.ctype(result, 0));
        f.params = arguments.iter().map(|t| Variable { name: String::new(), t: self.ctype(*t, 0) }).collect();
        arguments
    }

    fn ctype(&mut self, t: u32, depth: usize) -> CType {
        if t < 0x1000 {
            return built_in(t);
        }
        if let Some(t) = self.known.get(&t) {
            return t.clone();
        }
        if depth > DEPTH {
            return CType::Void;
        }
        let out = self.read_type(t, depth).unwrap_or(CType::Void);
        self.known.insert(t, out.clone());
        out
    }

    fn read_type(&mut self, t: u32, depth: usize) -> Option<CType> {
        let (kind, mut c) = self.record(t)?;
        Some(match kind {
            leaf::MODIFIER | leaf::BITS => self.ctype(c.uint(4)? as u32, depth + 1),
            leaf::POINTER => {
                let target = c.uint(4)? as u32;
                // Pointers to members are numbers.
                let size = c.uint(4)? >> 13 & 0x3f;
                if size != u64::from(self.word) {
                    return Some(CType::Int(size.clamp(1, 8) as u8, false));
                }
                if matches!(self.record(target), Some((leaf::PROCEDURE | leaf::METHOD, _))) {
                    return Some(CType::Function);
                }
                self.ctype(target, depth + 1).pointer()
            }
            leaf::ENUM => self.listed(t, depth)?,
            leaf::ARRAY => {
                let element = self.ctype(c.uint(4)? as u32, depth + 1);
                c.uint(4)?;
                let total = number(&mut c)?;
                let size = self.size(&element, 0);
                CType::Array(Box::new(element), total.checked_div(size).unwrap_or(0))
            }
            leaf::PROCEDURE | leaf::METHOD => CType::Function,
            _ => {
                let mut t = t;
                let mut shape = self.shape(t)?;
                if shape.announced {
                    if let Some(&whole) = self.complete.get(&shape.unique) {
                        t = whole;
                        shape = self.shape(t)?;
                    }
                }
                if shape.announced {
                    let kind = if shape.union { "union" } else { "struct" };
                    return Some(CType::Named(format!("{kind} {}", identifier(&plain_name(&shape.name).unwrap_or(shape.name)))));
                }
                let own = self.typedefs.get(&t).cloned();
                let typedef = own.is_some();
                let name = own.or_else(|| plain_name(&shape.name)).unwrap_or_else(|| "unnamed".to_string());
                self.structure(t, &shape, &name, typedef)
            }
        })
    }

    /// A number whose values have names.
    fn listed(&mut self, t: u32, depth: usize) -> Option<CType> {
        let mut e = self.enumeration(t)?;
        if e.announced {
            if let Some(whole) = self.complete.get(&e.unique).and_then(|t| self.enumeration(*t)) {
                e = whole;
            }
        }
        let number = self.ctype(e.number, depth + 1).plain();
        let CType::Int(size, signed) = number else { return Some(number) };
        let mut values = Vec::new();
        let mut list = Some(e.fields);
        for _ in 0..1000 {
            let Some((leaf::FIELDS, mut c)) = list.take().and_then(|t| self.record(t)) else { break };
            while named_value(&mut c, &mut values, &mut list).is_some() {}
        }
        let own = self.typedefs.get(&t).cloned();
        let typedef = own.is_some();
        let name = own.or_else(|| plain_name(&e.name));
        Some(self.names.listed(name.as_deref(), typedef, values, (size, signed), &mut self.lists))
    }

    fn enumeration(&self, t: u32) -> Option<Enumeration> {
        let Some((leaf::ENUM, mut c)) = self.record(t) else { return None };
        c.uint(2)?;
        let properties = c.uint(2)?;
        let (number, fields) = (c.uint(4)? as u32, c.uint(4)? as u32);
        let own = name(&mut c)?;
        let unique = if properties & 0x200 != 0 { name(&mut c) } else { None };
        Some(Enumeration { announced: properties & 0x80 != 0, number, fields, unique: unique.unwrap_or_else(|| own.clone()), name: own })
    }

    fn structure(&mut self, t: u32, shape: &Shape, name: &str, typedef: bool) -> CType {
        let mut summary = DefaultHasher::new();
        (shape.union, shape.size, &shape.unique).hash(&mut summary);
        if let Some((_, c)) = self.record(shape.fields) {
            c.r.0.hash(&mut summary);
        }
        let kind = match shape.union {
            _ if typedef => "",
            true => "union ",
            false => "struct ",
        };
        let (key, new) = self.names.key(format!("{kind}{}", identifier(name)), summary.finish());
        if new {
            self.sizes.insert(key.clone(), shape.size);
            self.waiting.push((key.clone(), t));
        }
        CType::Record(key)
    }

    /// Size of a type, before its structures are read.
    fn size(&self, t: &CType, depth: usize) -> u64 {
        match t {
            CType::Record(key) => self.sizes.get(key).copied().unwrap_or(0),
            CType::Array(t, n) if depth < DEPTH => self.size(t, depth + 1).saturating_mul(*n),
            t => t.size(self.word).into(),
        }
    }

    fn read_records(&mut self, out: &mut Symbols) {
        while let Some((key, t)) = self.waiting.pop() {
            let Some(shape) = self.shape(t) else { continue };
            let mut fields = Vec::new();
            let mut list = Some(shape.fields);
            // A long list continues in another record.
            for _ in 0..1000 {
                let Some(t) = list.take() else { break };
                let Some((leaf::FIELDS, mut c)) = self.record(t) else { break };
                while self.field(&mut c, &key, &mut fields, &mut list).is_some() {}
            }
            out.records.insert(key, Record { union: shape.union, size: shape.size, fields });
        }
        // The file does not tell which fields came from an unnamed part.
        let keys: Vec<String> = out.records.keys().cloned().collect();
        for key in keys {
            let Some(mut record) = out.records.remove(&key) else { continue };
            let outer = key.split(' ').next_back().unwrap_or_default().to_string();
            let mut parts = Vec::new();
            record.fields = regroup(out, std::mem::take(&mut record.fields), record.union, &outer, &mut parts, 0);
            out.records.insert(key, record);
            out.records.extend(parts);
        }
    }

    fn field(&mut self, c: &mut Cursor, key: &str, out: &mut Vec<Field>, next: &mut Option<u32>) -> Option<()> {
        // Bytes above this value only fill up to a multiple of four.
        while c.r.uint(c.at, 1).ok()? >= 0xf0 {
            c.uint(1)?;
        }
        match c.uint(2)? as u16 {
            leaf::MEMBER => {
                c.uint(2)?;
                let t = c.uint(4)? as u32;
                let mut offset = number(c)?;
                let name = identifier(&name(c)?);
                let bits = match self.record(t) {
                    Some((leaf::BITS, mut c)) => {
                        c.uint(4)?;
                        let (count, first) = (c.uint(1)? as u8, c.uint(1)? as u8);
                        Some((first, count)).filter(|b| b.1 > 0 && b.0 < 64 && b.1 <= 64)
                    }
                    _ => None,
                };
                let shape = self.shape(t).filter(|s| is_unnamed(&s.name) && !s.announced && !self.typedefs.contains_key(&t));
                let t = match shape {
                    Some(shape) if !self.known.contains_key(&t) => {
                        let outer = key.split(' ').next_back().unwrap_or_default();
                        let kind = self.structure(t, &shape, &format!("{outer}_{name}"), false);
                        self.known.insert(t, kind.clone());
                        kind
                    }
                    _ => self.ctype(t, 0),
                };
                if offset > 1 << 40 {
                    offset = 0;
                }
                out.push(Field { name, offset, t, bits });
            }
            leaf::BASE => {
                c.uint(2)?;
                let t = self.ctype(c.uint(4)? as u32, 0);
                let offset = number(c)?;
                // An empty base takes no place.
                if self.size(&t, 0) > 1 {
                    out.push(Field { name: format!("base{}", out.len()), offset, t, bits: None });
                }
            }
            leaf::VIRTUAL_BASE | leaf::INDIRECT_BASE => {
                c.uint(2)?;
                c.uint(8)?;
                (number(c)?, number(c)?);
            }
            leaf::VIRTUAL_TABLE => {
                c.uint(6)?;
                let t = CType::Void.pointer().pointer();
                out.push(Field { name: "vtable".to_string(), offset: 0, t, bits: None });
            }
            leaf::CONTINUED => {
                c.uint(2)?;
                *next = Some(c.uint(4)? as u32);
            }
            leaf::ENUMERATE => {
                c.uint(2)?;
                number(c)?;
                c.text()?;
            }
            leaf::STATIC_MEMBER | leaf::OVERLOADED | leaf::NESTED => {
                c.uint(6)?;
                c.text()?;
            }
            leaf::ONE_METHOD => {
                let introduces = matches!(c.uint(2)? >> 2 & 7, 4 | 6);
                c.uint(if introduces { 8 } else { 4 })?;
                c.text()?;
            }
            _ => return None,
        }
        Some(())
    }
}

/// Puts fields that share memory in unions without a name.
fn regroup(
    symbols: &Symbols,
    fields: Vec<Field>,
    union: bool,
    outer: &str,
    parts: &mut Vec<(String, Record)>,
    depth: usize,
) -> Vec<Field> {
    let start = |f: &Field| f.offset * 8 + f.bits.map_or(0, |b| u64::from(b.0));
    let end = |f: &Field| start(f) + f.bits.map_or(symbols.size(&f.t) * 8, |b| u64::from(b.1));
    if depth > 8 {
        return fields;
    }
    let mut part = |union: bool, fields: Vec<Field>| {
        let from = fields.iter().map(|f| f.offset).min().unwrap_or(0);
        let to = fields.iter().map(end).max().unwrap_or(0).div_ceil(8);
        let align = fields.iter().map(|f| symbols.alignment(&f.t, 8)).max().unwrap_or(1).max(1);
        let name = format!("{} {outer}_part{}_{depth}", if union { "union" } else { "struct" }, parts.len() + 1);
        let moved = |f: Field| Field { offset: f.offset - from, ..f };
        let record = Record { union, size: (to - from).next_multiple_of(align), fields: fields.into_iter().map(moved).collect() };
        parts.push((name.clone(), record));
        Field { name: String::new(), offset: from, t: CType::Record(name), bits: None }
    };
    if union {
        // A member with several fields starts again from the beginning.
        let mut out: Vec<Vec<Field>> = Vec::new();
        for f in fields {
            match out.last_mut() {
                Some(run) if f.offset > 0 && run.iter().all(|x| end(x) <= start(&f)) => run.push(f),
                Some(run) if f.bits.is_some_and(|b| b.0 > 0) && run.iter().all(|x| x.bits.is_some() && end(x) <= start(&f)) => run.push(f),
                _ => out.push(vec![f]),
            }
        }
        return out.into_iter().map(|mut run| if run.len() == 1 { run.remove(0) } else { part(false, run) }).collect();
    }
    let mut out: Vec<Field> = Vec::new();
    let mut rest = fields.into_iter().peekable();
    while let Some(f) = rest.next() {
        // Does this field start inside of what came before?
        let Some(first) = out.iter().position(|x| end(x) > start(&f) && start(x) >= f.offset * 8).filter(|i| out[*i].offset == f.offset) else {
            out.push(f);
            continue;
        };
        let mut shared: Vec<Vec<Field>> = vec![out.split_off(first), vec![f]];
        let limit = |runs: &Vec<Vec<Field>>| runs.iter().flatten().map(end).max().unwrap_or(0);
        let from = shared[0][0].offset;
        while let Some(f) = rest.next_if(|f| start(f) < limit(&shared) && f.offset >= from) {
            let fits = shared.last().is_some_and(|run| run.iter().all(|x| end(x) <= start(&f)));
            match shared.last_mut() {
                Some(run) if fits => run.push(f),
                _ => shared.push(vec![f]),
            }
        }
        let members = shared.into_iter().map(|mut run| if run.len() == 1 { run.remove(0) } else { part(false, run) }).collect();
        out.push(part(true, members));
    }
    out
}

/// A function whose symbols are being read.
struct Open {
    addr: u64,
    f: FunctionSymbols,
    /// Types of the parameters, and how many of them have a name so far.
    arguments: Vec<u32>,
    seen: usize,
    bases: [u64; 2],
    /// The last variable, until its place is known.
    variable: Option<(String, u32, bool)>,
    /// Its position among the variables that change places.
    moving: Option<usize>,
    /// The code where it is in the frame, when that was its first place.
    framed: Option<(u64, u64)>,
    /// Functions copied inside this one that are being read, by depth.
    copied: Vec<usize>,
}

#[derive(Default)]
struct Found {
    functions: std::collections::BTreeMap<u64, FunctionSymbols>,
    variables: std::collections::BTreeMap<u64, Variable>,
    publics: Vec<(u64, String, bool)>,
}

impl Found {
    /// Adds what another file has. The first one that describes a place is right.
    fn add(&mut self, other: Found) {
        for (addr, f) in other.functions {
            self.functions.entry(addr).or_insert(f);
        }
        for (addr, v) in other.variables {
            self.variables.entry(addr).or_insert(v);
        }
        self.publics.extend(other.publics);
    }
}

/// The name in the source, without what Microsoft tools add to it.
fn plain(name: &str, arch: Arch) -> String {
    // The language decodes these ones.
    if name.starts_with('?') {
        return name.to_string();
    }
    if arch != Arch::X86 {
        return name.to_string();
    }
    // `_name`, `_name@8` and `@name@8` tell the convention.
    let short = name.strip_prefix(['_', '@']).unwrap_or(name);
    match short.rsplit_once('@') {
        Some((short, size)) if size.parse::<u32>().is_ok() => short.to_string(),
        _ => short.to_string(),
    }
}

/// Types that need no description, by number.
fn built_in(t: u32) -> CType {
    let plain = match t & 0xff {
        0x70 | 0x10 => CType::Char,
        0x68 => CType::Int(1, true),
        0x20 | 0x69 | 0x7c | 0x30 => CType::Int(1, false),
        0x11 | 0x72 => CType::Int(2, true),
        0x21 | 0x73 | 0x71 | 0x7a | 0x31 => CType::Int(2, false),
        0x12 | 0x74 | 0x08 => CType::Int(4, true),
        0x22 | 0x75 | 0x7b | 0x32 => CType::Int(4, false),
        0x13 | 0x76 => CType::Int(8, true),
        0x23 | 0x77 => CType::Int(8, false),
        0x40 => CType::Float(4),
        0x41 => CType::Float(8),
        0x42 => CType::Named("long double".to_string()),
        _ => CType::Void,
    };
    if t >> 8 & 7 == 0 { plain } else { plain.pointer() }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCK: usize = 512;

    /// A file with these streams, one after the other.
    fn file(streams: &[Vec<u8>]) -> Vec<u8> {
        let word = |n: usize| (n as u32).to_le_bytes();
        // The header and the two blocks of the directory come first.
        let mut next = 3;
        let mut directory = word(streams.len()).to_vec();
        streams.iter().for_each(|s| directory.extend(word(s.len())));
        let mut content = Vec::new();
        for s in streams {
            for part in s.chunks(BLOCK) {
                directory.extend(word(next));
                next += 1;
                content.extend_from_slice(part);
                content.resize(content.len().next_multiple_of(BLOCK), 0);
            }
        }
        assert!(directory.len() <= BLOCK);
        let mut out = MAGIC.to_vec();
        for n in [BLOCK, 1, next, directory.len(), 0, 1] {
            out.extend(word(n));
        }
        out.resize(BLOCK, 0);
        out.extend(word(2));
        out.resize(2 * BLOCK, 0);
        out.extend(directory);
        out.resize(3 * BLOCK, 0);
        out.extend(content);
        out
    }

    fn record(out: &mut Vec<u8>, kind: u16, words: &[u32], rest: &[u8]) {
        let mut body: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        body.extend_from_slice(rest);
        out.extend((body.len() as u16 + 2).to_le_bytes());
        out.extend(kind.to_le_bytes());
        out.extend(body);
    }

    /// The symbols of a method with a variable, and another in a smaller part.
    fn symbols() -> Vec<u8> {
        let mut out = vec![4, 0, 0, 0];
        record(&mut out, kind::GLOBAL_MANAGED, &[0, 0, 0, 40, 0, 0, 0x0600_0002, 1000], b"\x01\0\0\0\0Main\0");
        record(&mut out, kind::MANAGED_LOCAL, &[0, 0, 0, 0], b"total\0");
        record(&mut out, kind::BLOCK, &[0, 0, 10, 1005], b"\x01\0\0");
        record(&mut out, kind::MANAGED_LOCAL, &[1, 0, 0, 0], b"part\0");
        record(&mut out, kind::END, &[], b"");
        record(&mut out, kind::MANAGED_LOCAL, &[2, 0, 0, 0], b"last\0");
        record(&mut out, kind::END, &[], b"");
        out
    }

    /// The list of modules, with one, and the stream that orders the methods.
    fn modules(size: usize, order: u16) -> Vec<u8> {
        let mut module = vec![0; 64];
        module[34..36].copy_from_slice(&5u16.to_le_bytes());
        module[36..40].copy_from_slice(&(size as u32).to_le_bytes());
        module.extend(b"m\0m\0");
        let mut out = vec![0; 64];
        out[24..28].copy_from_slice(&(module.len() as u32).to_le_bytes());
        out.extend(module);
        for i in 0..11 {
            out.extend(if i == 6 { order } else { u16::MAX }.to_le_bytes());
        }
        out
    }

    #[test]
    fn variables_of_managed_methods() {
        let symbols = symbols();
        let order: Vec<u8> = [0u32, 1, 7].iter().flat_map(|n| n.to_le_bytes()).collect();
        for (stream, method) in [(u16::MAX, 2), (4, 7)] {
            let modules = modules(symbols.len(), stream);
            let bytes = file(&[Vec::new(), vec![7; 28], Vec::new(), modules, order.clone(), symbols.clone()]);
            assert_eq!(build(&bytes), Some(vec![7; 16]));
            let found: Vec<_> = managed_locals(&bytes).into_iter().map(|l| (l.method, l.slot, l.start, l.end, l.name)).collect();
            let expected = [(0, 0, 40, "total"), (1, 5, 15, "part"), (2, 0, 40, "last")];
            assert_eq!(found, expected.map(|(slot, start, end, name)| (method, slot, start, end, name.to_string())));
            // Damaged files give less, and never stop the program.
            for cut in 0..bytes.len() {
                managed_locals(&bytes[..cut]);
            }
        }
    }
}
