//! Reads DWARF, versions 2 to 5: the symbols of Linux programs, and of
//! Windows programs built with MinGW.

use super::*;
use crate::image::{Arch, Reader};
use crate::model::identifier;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

mod tag {
    pub const ARRAY: u16 = 0x01;
    pub const CLASS: u16 = 0x02;
    pub const ENUM: u16 = 0x04;
    pub const PARAMETER: u16 = 0x05;
    pub const BLOCK: u16 = 0x0b;
    pub const MEMBER: u16 = 0x0d;
    pub const POINTER: u16 = 0x0f;
    pub const REFERENCE: u16 = 0x10;
    pub const STRUCTURE: u16 = 0x13;
    pub const SUBROUTINE: u16 = 0x15;
    pub const TYPEDEF: u16 = 0x16;
    pub const UNION: u16 = 0x17;
    pub const VARIADIC: u16 = 0x18;
    pub const INHERITANCE: u16 = 0x1c;
    pub const MEMBER_POINTER: u16 = 0x1f;
    pub const RANGE: u16 = 0x21;
    pub const BASE: u16 = 0x24;
    pub const ENUMERATOR: u16 = 0x28;
    pub const INLINED: u16 = 0x1d;
    pub const FUNCTION: u16 = 0x2e;
    pub const VARIABLE: u16 = 0x34;
    pub const NAMESPACE: u16 = 0x39;
    pub const RVALUE: u16 = 0x42;
}

mod at {
    pub const LOCATION: u16 = 0x02;
    pub const NAME: u16 = 0x03;
    pub const SIZE: u16 = 0x0b;
    pub const BIT_OFFSET: u16 = 0x0c;
    pub const BIT_SIZE: u16 = 0x0d;
    pub const LOW_PC: u16 = 0x11;
    pub const HIGH_PC: u16 = 0x12;
    pub const CONST_VALUE: u16 = 0x1c;
    pub const UPPER_BOUND: u16 = 0x2f;
    pub const PROTOTYPED: u16 = 0x27;
    pub const ORIGIN: u16 = 0x31;
    pub const CONVENTION: u16 = 0x36;
    pub const COUNT: u16 = 0x37;
    pub const MEMBER_LOCATION: u16 = 0x38;
    pub const DECLARATION: u16 = 0x3c;
    pub const ENCODING: u16 = 0x3e;
    pub const EXTERNAL: u16 = 0x3f;
    pub const FRAME_BASE: u16 = 0x40;
    pub const SPECIFICATION: u16 = 0x47;
    pub const TYPE: u16 = 0x49;
    pub const VARIABLE_PARAMETER: u16 = 0x4b;
    pub const RANGES: u16 = 0x55;
    pub const DATA_BIT_OFFSET: u16 = 0x6b;
    pub const LINKAGE_NAME: u16 = 0x6e;
    pub const STR_OFFSETS: u16 = 0x72;
    pub const ADDR_BASE: u16 = 0x73;
    pub const RANGES_BASE: u16 = 0x74;
    pub const LISTS_BASE: u16 = 0x8c;
}

/// Chains of references and nested blocks deeper than this are damaged.
const DEPTH: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Value<'a> {
    Number(u64),
    Signed(i64),
    /// Position in the table of addresses.
    AddressIndex(u64),
    Bytes(&'a [u8]),
    Text(&'a [u8]),
    /// Position in the table of texts.
    TextIndex(u64),
    /// Position of another entry.
    Entry(u64),
    /// Position in another section.
    Section(u64),
    ListIndex(u64),
    Nothing,
}

struct Abbreviation {
    tag: u16,
    children: bool,
    /// Attribute, form, and value when the form says it is here.
    attributes: Vec<(u16, u16, i64)>,
}

struct Unit {
    /// Start in the section, and position of the first entry.
    start: u64,
    first: u64,
    end: u64,
    version: u16,
    address: u64,
    /// Size of a position in another section.
    wide: u64,
    abbreviations: Rc<HashMap<u64, Abbreviation>>,
    texts: u64,
    addresses: u64,
    ranges: u64,
    lists: u64,
}

struct Entry<'a> {
    at: u64,
    unit: usize,
    tag: u16,
    children: bool,
    attributes: Vec<(u16, Value<'a>)>,
    /// Position after the attributes.
    next: u64,
}

impl<'a> Entry<'a> {
    fn get(&self, name: u16) -> Option<Value<'a>> {
        self.attributes.iter().find(|a| a.0 == name).map(|a| a.1)
    }

    fn number(&self, name: u16) -> Option<u64> {
        match self.get(name)? {
            Value::Number(v) | Value::Section(v) => Some(v),
            Value::Signed(v) => Some(v as u64),
            _ => None,
        }
    }

    fn has(&self, name: u16) -> bool {
        self.attributes.iter().any(|a| a.0 == name)
    }
}

struct Dwarf<'a> {
    info: Reader<'a>,
    texts: Reader<'a>,
    line_texts: Reader<'a>,
    text_offsets: Reader<'a>,
    addresses: Reader<'a>,
    ranges: Reader<'a>,
    range_lists: Reader<'a>,
    units: Vec<Unit>,
    arch: Arch,
    types: HashMap<u64, CType>,
    locations: Reader<'a>,
    location_lists: Reader<'a>,
    names: Names,
    lists: BTreeMap<String, NamedValues>,
    /// Structures whose fields are still to be read.
    waiting: Vec<(String, u64)>,
    /// Functions of the unit without any parameter, whose declaration does not say
    /// that they have none.
    bare: Vec<u64>,
    /// The unit describes the parameters or the result of a function.
    detailed: bool,
    /// Places still to be read. A damaged file can give one list to everything.
    left: std::cell::Cell<usize>,
}

pub fn load(image: &Image, out: &mut Symbols) {
    let section = |name: &str| Reader(image.debug.get(name).map_or(&[][..], |d| d));
    let mut d = Dwarf {
        info: section(".debug_info"),
        texts: section(".debug_str"),
        line_texts: section(".debug_line_str"),
        text_offsets: section(".debug_str_offsets"),
        addresses: section(".debug_addr"),
        locations: section(".debug_loc"),
        location_lists: section(".debug_loclists"),
        ranges: section(".debug_ranges"),
        range_lists: section(".debug_rnglists"),
        units: Vec::new(),
        arch: image.arch,
        types: HashMap::new(),
        names: Names::default(),
        lists: BTreeMap::new(),
        waiting: Vec::new(),
        bare: Vec::new(),
        detailed: false,
        left: std::cell::Cell::new(0),
    };
    d.left.set([d.info, d.ranges, d.range_lists, d.locations, d.location_lists].iter().map(|s| s.0.len()).sum());
    d.find_units(section(".debug_abbrev"));
    for unit in 0..d.units.len() {
        let Some(root) = d.entry(d.units[unit].first, unit) else { continue };
        // The parts of a unit are found through these.
        let base = |name| root.number(name);
        if let Some(b) = base(at::STR_OFFSETS) {
            d.units[unit].texts = b;
        }
        if let Some(b) = base(at::ADDR_BASE) {
            d.units[unit].addresses = b;
        }
        if let Some(b) = base(at::RANGES_BASE) {
            d.units[unit].ranges = b;
        }
        if let Some(b) = base(at::LISTS_BASE) {
            d.units[unit].lists = b;
        }
        (d.bare, d.detailed) = (Vec::new(), false);
        d.scope(&root, "", out, 0);
        // Some compilers only give the name and the lines of the functions.
        if !d.detailed {
            for a in &d.bare {
                out.functions.entry(*a).and_modify(|f| f.changed = true);
            }
        }
        d.read_records(out);
    }
    out.lists = d.lists;
}

impl<'a> Dwarf<'a> {
    fn find_units(&mut self, abbreviations: Reader) {
        let mut tables: HashMap<u64, Rc<HashMap<u64, Abbreviation>>> = HashMap::new();
        let mut start = 0;
        while let Some((unit, table)) = self.unit_header(start) {
            let abbreviations = tables.entry(table).or_insert_with(|| Rc::new(read_abbreviations(abbreviations, table)));
            start = unit.end;
            // Kind 1 is an ordinary unit, 3 one that others share.
            self.units.push(Unit { abbreviations: abbreviations.clone(), ..unit });
        }
    }

    fn unit_header(&self, start: u64) -> Option<(Unit, u64)> {
        let mut c = Cursor { r: self.info, at: start };
        let (mut length, mut wide) = (c.uint(4)?, 4);
        if length == 0xffff_ffff {
            (length, wide) = (c.uint(8)?, 8);
        }
        let end = c.at.checked_add(length).filter(|e| *e <= self.info.0.len() as u64)?;
        let version = c.uint(2)? as u16;
        let (table, address);
        if version >= 5 {
            let kind = c.uint(1)?;
            address = c.uint(1)?;
            table = c.uint(wide)?;
            match kind {
                // Type units have a signature and a position, others a number.
                2 | 6 => c.at += 8 + wide,
                4 | 5 => c.at += 8,
                _ => {}
            }
        } else {
            table = c.uint(wide)?;
            address = c.uint(1)?;
        }
        if !(2..=5).contains(&version) || !matches!(address, 4 | 8) || c.at > end {
            return None;
        }
        // Without an attribute, the tables start after their own header.
        let header = if wide == 8 { 16 } else { 8 };
        let unit = Unit {
            start,
            first: c.at,
            end,
            version,
            address,
            wide,
            abbreviations: Rc::default(),
            texts: header,
            addresses: header,
            ranges: header + 4,
            lists: header + 4,
        };
        Some((unit, table))
    }

    fn unit_at(&self, at: u64) -> Option<usize> {
        let i = self.units.partition_point(|u| u.end <= at);
        self.units.get(i).filter(|u| at >= u.first).map(|_| i)
    }

    /// Reads the entry at a position. The end of a list of entries gives `None`.
    fn entry(&self, at: u64, unit: usize) -> Option<Entry<'a>> {
        let u = &self.units[unit];
        if at < u.first || at >= u.end {
            return None;
        }
        let mut c = Cursor { r: self.info, at };
        let code = c.uleb().filter(|c| *c != 0)?;
        let kind = u.abbreviations.get(&code)?;
        let mut attributes = Vec::with_capacity(kind.attributes.len());
        for &(name, form, constant) in &kind.attributes {
            attributes.push((name, self.value(u, &mut c, form, constant, 0)?));
        }
        Some(Entry { at, unit, tag: kind.tag, children: kind.children, attributes, next: c.at })
    }

    fn value(&self, u: &Unit, c: &mut Cursor<'a>, form: u16, constant: i64, depth: usize) -> Option<Value<'a>> {
        Some(match form {
            0x01 => Value::Number(c.uint(u.address)?),
            0x03 => {
                let n = c.uint(2)?;
                Value::Bytes(c.bytes(n)?)
            }
            0x04 => {
                let n = c.uint(4)?;
                Value::Bytes(c.bytes(n)?)
            }
            0x05 => Value::Number(c.uint(2)?),
            // Older versions store positions in other sections as plain numbers.
            0x06 => Value::Number(c.uint(4)?),
            0x07 => Value::Number(c.uint(8)?),
            0x08 => Value::Text(c.text()?),
            0x09 | 0x18 => {
                let n = c.uleb()?;
                Value::Bytes(c.bytes(n)?)
            }
            0x0a => {
                let n = c.uint(1)?;
                Value::Bytes(c.bytes(n)?)
            }
            0x0b | 0x0c => Value::Number(c.uint(1)?),
            0x0d => Value::Signed(c.sleb()?),
            0x0e => Value::Text(Cursor { r: self.texts, at: c.uint(u.wide)? }.text().unwrap_or(&[])),
            0x1f => Value::Text(Cursor { r: self.line_texts, at: c.uint(u.wide)? }.text().unwrap_or(&[])),
            0x0f => Value::Number(c.uleb()?),
            0x10 => Value::Entry(c.uint(if u.version == 2 { u.address } else { u.wide })?),
            0x11 => Value::Entry(u.start.saturating_add(c.uint(1)?)),
            0x12 => Value::Entry(u.start.saturating_add(c.uint(2)?)),
            0x13 => Value::Entry(u.start.saturating_add(c.uint(4)?)),
            0x14 => Value::Entry(u.start.saturating_add(c.uint(8)?)),
            0x15 => Value::Entry(u.start.saturating_add(c.uleb()?)),
            0x16 if depth < 4 => {
                let form = c.uleb()? as u16;
                return self.value(u, c, form, 0, depth + 1);
            }
            0x17 => Value::Section(c.uint(u.wide)?),
            0x19 => Value::Number(1),
            0x1a | 0x1f02 => Value::TextIndex(c.uleb()?),
            0x1b | 0x1f01 => Value::AddressIndex(c.uleb()?),
            0x1e => Value::Bytes(c.bytes(16)?),
            0x21 => Value::Signed(constant),
            0x22 | 0x23 => Value::ListIndex(c.uleb()?),
            0x25..=0x28 => Value::TextIndex(c.uint(u64::from(form) - 0x24)?),
            0x29..=0x2c => Value::AddressIndex(c.uint(u64::from(form) - 0x28)?),
            // References to files that are not here.
            0x1c | 0x1d | 0x1f20 | 0x1f21 => {
                c.uint(if form == 0x1c { 4 } else { u.wide })?;
                Value::Nothing
            }
            0x20 | 0x24 => {
                c.uint(8)?;
                Value::Nothing
            }
            _ => return None,
        })
    }

    fn children(&self, parent: &Entry<'a>) -> Vec<Entry<'a>> {
        let mut out = Vec::new();
        if !parent.children {
            return out;
        }
        let mut next = parent.next;
        while let Some(e) = self.entry(next, parent.unit) {
            next = self.after(&e);
            out.push(e);
        }
        out
    }

    /// Position after an entry and everything inside it.
    fn after(&self, e: &Entry) -> u64 {
        if !e.children {
            return e.next;
        }
        if let Some(Value::Entry(s)) = e.get(0x01) {
            if s > e.next {
                return s;
            }
        }
        let (mut at, mut depth) = (e.next, 1);
        while depth > 0 {
            match self.entry(at, e.unit) {
                Some(e) => {
                    at = e.next;
                    depth += usize::from(e.children);
                }
                None if self.info.uint(at, 1) == Ok(0) => {
                    at += 1;
                    depth -= 1;
                }
                // Damaged: nothing after it can be read.
                None => return u64::MAX,
            }
        }
        at
    }

    fn linked(&self, e: &Entry, name: u16) -> Option<Entry<'a>> {
        let Value::Entry(at) = e.get(name)? else { return None };
        self.entry(at, self.unit_at(at)?)
    }

    /// An attribute of the entry, or of the one it completes.
    fn find(&self, e: &Entry<'a>, name: u16) -> Option<Value<'a>> {
        if let Some(v) = e.get(name) {
            return Some(v);
        }
        let mut next = self.linked(e, at::ORIGIN).or_else(|| self.linked(e, at::SPECIFICATION));
        for _ in 0..4 {
            let e = next?;
            if let Some(v) = e.get(name) {
                return Some(v);
            }
            next = self.linked(&e, at::ORIGIN).or_else(|| self.linked(&e, at::SPECIFICATION));
        }
        None
    }

    fn text(&self, unit: usize, v: Value<'a>) -> Option<String> {
        let bytes = match v {
            Value::Text(t) => t,
            Value::TextIndex(i) => {
                let u = &self.units[unit];
                let place = u.texts.checked_add(i.checked_mul(u.wide)?)?;
                let at = self.text_offsets.uint(place, u.wide).ok()?;
                Cursor { r: self.texts, at }.text()?
            }
            _ => return None,
        };
        Some(String::from_utf8_lossy(bytes).into_owned()).filter(|t| !t.is_empty())
    }

    fn name(&self, e: &Entry<'a>) -> Option<String> {
        self.text(e.unit, self.find(e, at::NAME)?)
    }

    fn indexed_address(&self, unit: usize, i: u64) -> Option<u64> {
        let u = &self.units[unit];
        self.addresses.uint(u.addresses.checked_add(i.checked_mul(u.address)?)?, u.address).ok()
    }

    fn address(&self, e: &Entry<'a>, name: u16) -> Option<u64> {
        match e.get(name)? {
            Value::Number(v) => Some(v),
            Value::AddressIndex(i) => self.indexed_address(e.unit, i),
            _ => None,
        }
    }

    /// Counts one more part of a list. Nothing when there were too many.
    fn one_more(&self) -> Option<()> {
        self.left.set(self.left.get().checked_sub(1)?);
        Some(())
    }

    /// The pieces of code that a list gives to an entry.
    fn ranges(&self, e: &Entry<'a>) -> Vec<(u64, u64)> {
        let mut out = Vec::new();
        self.read_ranges(e, &mut out);
        out
    }

    fn read_ranges(&self, e: &Entry<'a>, out: &mut Vec<(u64, u64)>) -> Option<()> {
        let u = &self.units[e.unit];
        let mut base = self.entry(u.first, e.unit).and_then(|root| self.address(&root, at::LOW_PC)).unwrap_or(0);
        let list = match e.get(at::RANGES)? {
            Value::Number(at) | Value::Section(at) => at,
            Value::ListIndex(i) => {
                u.ranges.checked_add(self.range_lists.uint(u.ranges.checked_add(i.checked_mul(u.wide)?)?, u.wide).ok()?)?
            }
            _ => return None,
        };
        if u.version < 5 {
            let none = if u.address == 4 { 0xffff_ffff } else { u64::MAX };
            let mut c = Cursor { r: self.ranges, at: list };
            loop {
                self.one_more()?;
                match (c.uint(u.address)?, c.uint(u.address)?) {
                    (0, 0) => return Some(()),
                    (from, to) if from == none => base = to,
                    (from, to) => out.push((base.wrapping_add(from), base.wrapping_add(to))),
                }
            }
        }
        let mut c = Cursor { r: self.range_lists, at: list };
        let indexed = |c: &mut Cursor| self.indexed_address(e.unit, c.uleb()?);
        loop {
            self.one_more()?;
            let (from, to) = match c.uint(1)? {
                1 => {
                    base = indexed(&mut c)?;
                    continue;
                }
                2 => (indexed(&mut c)?, indexed(&mut c)?),
                3 => {
                    let from = indexed(&mut c)?;
                    (from, from.wrapping_add(c.uleb()?))
                }
                4 => (base.wrapping_add(c.uleb()?), base.wrapping_add(c.uleb()?)),
                5 => {
                    base = c.uint(u.address)?;
                    continue;
                }
                6 => (c.uint(u.address)?, c.uint(u.address)?),
                7 => {
                    let from = c.uint(u.address)?;
                    (from, from.wrapping_add(c.uleb()?))
                }
                _ => return Some(()),
            };
            out.push((from, to));
        }
    }

    /// The code of a block, all of the program when nothing says which.
    fn code_of(&self, e: &Entry<'a>) -> Vec<(u64, u64)> {
        let end = |start: u64| match e.get(at::HIGH_PC)? {
            Value::Number(v) if v >= start && self.units[e.unit].version < 4 => Some(v),
            Value::Number(v) => Some(start.wrapping_add(v)),
            Value::Signed(v) => Some(start.wrapping_add(v as u64)),
            Value::AddressIndex(i) => self.indexed_address(e.unit, i),
            _ => None,
        };
        match self.address(e, at::LOW_PC) {
            Some(start) => end(start).map_or(vec![(0, u64::MAX)], |end| vec![(start, end)]),
            None => Some(self.ranges(e)).filter(|r| !r.is_empty()).unwrap_or(vec![(0, u64::MAX)]),
        }
    }

    /// Functions and variables of a unit, a namespace or a class.
    fn scope(&mut self, parent: &Entry<'a>, prefix: &str, out: &mut Symbols, depth: usize) {
        if depth > DEPTH {
            return;
        }
        for e in self.children(parent) {
            match e.tag {
                tag::FUNCTION => self.function(&e, out),
                tag::VARIABLE => self.global(&e, "", out),
                tag::NAMESPACE | tag::CLASS | tag::STRUCTURE => {
                    let inner = self.name(&e).map_or(prefix.to_string(), |n| format!("{prefix}{n}::"));
                    self.scope(&e, &inner, out, depth + 1);
                }
                _ => {}
            }
        }
    }

    fn global(&mut self, e: &Entry<'a>, function: &str, out: &mut Symbols) {
        let Some(Value::Bytes(place)) = e.get(at::LOCATION) else { return };
        let mut c = Cursor { r: Reader(place), at: 0 };
        let addr = match c.uint(1) {
            Some(0x03) => c.uint(self.units[e.unit].address),
            Some(0xa1 | 0xfb) => c.uleb().and_then(|i| self.indexed_address(e.unit, i)),
            _ => None,
        };
        let Some(addr) = addr.filter(|_| c.at == place.len() as u64) else { return };
        let Some(name) = self.name(e) else { return };
        let name = if function.is_empty() { name } else { format!("{function}_{name}") };
        let t = self.type_of(e, 0);
        out.variables.entry(addr).or_insert(Variable { name: identifier(&name), t });
    }

    fn function(&mut self, e: &Entry<'a>, out: &mut Symbols) {
        let start = self.address(e, at::LOW_PC).or_else(|| self.ranges(e).first().map(|r| r.0));
        let Some(start) = start.filter(|a| *a != 0) else { return };
        let Some(name) = self.name(e) else { return };
        let size = match e.get(at::HIGH_PC) {
            Some(Value::Number(v)) if v >= start => v - start,
            Some(Value::Number(v)) => v,
            Some(Value::Signed(v)) => v as u64,
            _ => 0,
        };
        let linkage = self.find(e, at::LINKAGE_NAME).or_else(|| self.find(e, 0x2007)).and_then(|v| self.text(e.unit, v));
        let mut f = FunctionSymbols {
            name: linkage.unwrap_or(name),
            size,
            // 5: the compiler says that the usual convention does not hold.
            changed: self.find(e, at::CONVENTION) == Some(Value::Number(5)),
            ..FunctionSymbols::default()
        };
        f.result = Some(match self.find(e, at::TYPE) {
            Some(Value::Entry(at)) => self.ctype(at, 0),
            _ => CType::Void,
        });
        let base = match e.get(at::FRAME_BASE) {
            Some(Value::Bytes(b)) => self.frame_base(b),
            Some(Value::Number(at) | Value::Section(at)) => self.listed_base(at, self.units[e.unit].address),
            _ => None,
        };
        // A declaration without a prototype says nothing about the parameters.
        let known = self.find(e, at::PROTOTYPED).is_some() || self.find(e, at::EXTERNAL).is_none();
        self.block(e, &mut f, base, out, 0, 0);
        f.changed |= !known && f.params.is_empty();
        self.detailed |= !f.params.is_empty() || f.result != Some(CType::Void);
        if f.params.is_empty() && self.find(e, at::PROTOTYPED).is_none() {
            self.bare.push(start);
        }
        out.functions.entry(start).or_insert(f);
    }

    /// Old compilers follow the stack pointer with a list. When it starts at
    /// the caller's stack pointer, it stays there.
    fn listed_base(&self, at: u64, address: u64) -> Option<(FrameBase, i64)> {
        let mut c = Cursor { r: self.locations, at };
        c.bytes(2 * address)?;
        let n = c.uint(2)?;
        let pushed = if matches!(self.arch, Arch::X64 | Arch::X86) { address as i64 } else { 0 };
        let first = self.frame_base(c.bytes(n)?)?;
        (first == (FrameBase::StackPointer, pushed)).then_some((FrameBase::Caller, 0))
    }

    /// Register and distance that positions on the stack are counted from.
    fn frame_base(&self, expression: &[u8]) -> Option<(FrameBase, i64)> {
        let mut c = Cursor { r: Reader(expression), at: 0 };
        let (register, offset) = match c.uint(1)? as u8 {
            0x9c => return Some((FrameBase::Caller, 0)),
            op @ 0x50..=0x6f => (op - 0x50, 0),
            op @ 0x70..=0x8f => (op - 0x70, c.sleb()?),
            _ => return None,
        };
        if c.at != expression.len() as u64 {
            return None;
        }
        let (frame, stack) = match self.arch {
            Arch::X64 => (6, 7),
            Arch::X86 => (5, 4),
            _ => (29, 31),
        };
        match register {
            r if r == frame => Some((FrameBase::FramePointer, offset)),
            r if r == stack => Some((FrameBase::StackPointer, offset)),
            _ => None,
        }
    }

    fn block(&mut self, parent: &Entry<'a>, f: &mut FunctionSymbols, base: Option<(FrameBase, i64)>, out: &mut Symbols, depth: usize, inner: u8) {
        if depth > DEPTH {
            return;
        }
        let mut code = None;
        for e in self.children(parent) {
            match e.tag {
                tag::PARAMETER | tag::VARIABLE => {
                    if e.tag == tag::VARIABLE && inner == 0 && e.get(at::LOCATION).is_some() {
                        self.global(&e, &f.name, out);
                    }
                    let name = self.name(&e).map(|n| identifier(&n));
                    let t = self.type_of(&e, 0);
                    if e.tag == tag::PARAMETER && depth == 0 {
                        // Languages with several results mark them this way.
                        let output = self.find(&e, at::VARIABLE_PARAMETER).is_some_and(|v| v == Value::Number(1));
                        let list = if output { f.outputs.get_or_insert_default() } else { &mut f.params };
                        list.push(Variable { name: name.clone().unwrap_or_default(), t: t.clone() });
                    }
                    let (Some(name), Some(place)) = (name, e.get(at::LOCATION)) else { continue };
                    if let (Value::Bytes(place), 0) = (place, inner) {
                        if let Some(Spot::Frame(base, offset)) = self.spot(place, base) {
                            f.locals.push(Local { name, t, base, offset });
                            continue;
                        }
                    }
                    if inner > 0 && own_name(&name) {
                        continue;
                    }
                    let places = self.places(&e, place, base, || code.get_or_insert_with(|| self.code_of(parent)).clone());
                    if !places.is_empty() {
                        let variable = f.moving.len();
                        f.moving.push(Moving { name, t, inner });
                        f.places.extend(places.into_iter().map(|(at, start, end)| Place { variable, at, start, end }));
                    }
                }
                tag::VARIADIC if inner == 0 => f.variadic = true,
                tag::BLOCK => self.block(&e, f, base, out, depth + 1, inner),
                tag::INLINED => self.block(&e, f, base, out, depth + 1, inner.saturating_add(1)),
                _ => {}
            }
        }
    }

    /// The register, or the place on the stack, that an expression is.
    fn spot(&self, expression: &[u8], base: Option<(FrameBase, i64)>) -> Option<Spot> {
        let (&op, rest) = expression.split_first()?;
        let mut c = Cursor { r: Reader(rest), at: 0 };
        let spot = match op {
            0x91 => {
                let (base, start) = base?;
                Spot::Frame(base, start.wrapping_add(c.sleb()?))
            }
            0x70..=0x8f => return self.frame_base(expression).map(|(base, offset)| Spot::Frame(base, offset)),
            0x50..=0x6f => Spot::Register(self.register(u64::from(op) - 0x50)?),
            0x90 => Spot::Register(self.register(c.uleb()?)?),
            _ => return None,
        };
        (c.at == rest.len() as u64).then_some(spot)
    }

    /// The number of a register for the processor, from the one it has here.
    fn register(&self, n: u64) -> Option<u8> {
        let n = u8::try_from(n).ok()?;
        match (self.arch, n) {
            (Arch::X64, 0..=7) => Some([0, 2, 1, 3, 6, 7, 5, 4][usize::from(n)]),
            (Arch::X64, 8..=15) | (Arch::X86, 0..=7) | (Arch::Arm64, 0..=30) => Some(n),
            (Arch::X64, 17..=32) => Some(VECTOR + n - 17),
            (Arch::X86, 21..=28) => Some(VECTOR + n - 21),
            (Arch::Arm64, 64..=95) => Some(VECTOR + n - 64),
            _ => None,
        }
    }

    /// Every place of a variable, with the first address and the one after the
    /// last.
    fn places(&self, e: &Entry<'a>, place: Value<'a>, base: Option<(FrameBase, i64)>, mut all: impl FnMut() -> Vec<(u64, u64)>) -> Vec<(Spot, u64, u64)> {
        let u = &self.units[e.unit];
        let mut out = Vec::new();
        let list = match place {
            // The same one in all of the block.
            Value::Bytes(place) => {
                if let Some(s) = self.spot(place, base) {
                    out.extend(all().into_iter().map(|(from, to)| (s, from, to)));
                }
                return out;
            }
            Value::Number(at) | Value::Section(at) => Some(at),
            Value::ListIndex(i) => (|| {
                let entry = u.lists.checked_add(i.checked_mul(u.wide)?)?;
                u.lists.checked_add(self.location_lists.uint(entry, u.wide).ok()?)
            })(),
            _ => None,
        };
        let Some(at) = list else { return out };
        let start = self.entry(u.first, e.unit).and_then(|root| self.address(&root, at::LOW_PC)).unwrap_or(0);
        let mut add = |from: u64, to: u64, place: &[u8]| {
            if let Some(spot) = self.spot(place, base).filter(|_| from < to) {
                out.push((spot, from, to));
            }
        };
        if u.version < 5 {
            self.old_list(Cursor { r: self.locations, at }, u.address, start, &mut add);
        } else {
            self.new_list(Cursor { r: self.location_lists, at }, e.unit, start, &mut add);
        }
        out
    }

    fn old_list(&self, mut c: Cursor<'a>, word: u64, mut base: u64, add: &mut dyn FnMut(u64, u64, &[u8])) -> Option<()> {
        let none = if word == 4 { 0xffff_ffff } else { u64::MAX };
        loop {
            self.one_more()?;
            let (from, to) = (c.uint(word)?, c.uint(word)?);
            if from == none {
                base = to;
            } else if (from, to) == (0, 0) {
                return Some(());
            } else {
                let size = c.uint(2)?;
                add(base.wrapping_add(from) & none, base.wrapping_add(to) & none, c.bytes(size)?);
            }
        }
    }

    fn new_list(&self, mut c: Cursor<'a>, unit: usize, mut base: u64, add: &mut dyn FnMut(u64, u64, &[u8])) -> Option<()> {
        let word = self.units[unit].address;
        loop {
            self.one_more()?;
            let (from, to) = match c.uint(1)? {
                1 => {
                    base = self.indexed_address(unit, c.uleb()?)?;
                    continue;
                }
                2 => (self.indexed_address(unit, c.uleb()?)?, self.indexed_address(unit, c.uleb()?)?),
                3 => {
                    let from = self.indexed_address(unit, c.uleb()?)?;
                    (from, from.wrapping_add(c.uleb()?))
                }
                4 => (base.wrapping_add(c.uleb()?), base.wrapping_add(c.uleb()?)),
                5 => (0, u64::MAX),
                6 => {
                    base = c.uint(word)?;
                    continue;
                }
                7 => (c.uint(word)?, c.uint(word)?),
                8 => {
                    let from = c.uint(word)?;
                    (from, from.wrapping_add(c.uleb()?))
                }
                // Several states of the variables at the same instruction.
                9 => {
                    (c.uleb()?, c.uleb()?);
                    continue;
                }
                _ => return Some(()),
            };
            let size = c.uleb()?;
            add(from, to, c.bytes(size)?);
        }
    }

    fn type_of(&mut self, e: &Entry<'a>, depth: usize) -> CType {
        match self.find(e, at::TYPE) {
            Some(Value::Entry(at)) => self.ctype(at, depth),
            _ => CType::Void,
        }
    }

    fn ctype(&mut self, at: u64, depth: usize) -> CType {
        if let Some(t) = self.types.get(&at) {
            return t.clone();
        }
        let Some(e) = self.unit_at(at).and_then(|u| self.entry(at, u)).filter(|_| depth < DEPTH) else { return CType::Void };
        let t = self.read_type(&e, depth + 1);
        self.types.insert(at, t.clone());
        t
    }

    fn read_type(&mut self, e: &Entry<'a>, depth: usize) -> CType {
        let word = self.units[e.unit].address;
        let size = e.number(at::SIZE);
        match e.tag {
            tag::BASE => {
                let name = self.name(e).unwrap_or_default();
                base_type(&name, size.unwrap_or(0), e.number(at::ENCODING).unwrap_or(0))
            }
            tag::POINTER | tag::REFERENCE | tag::RVALUE => match self.type_of(e, depth) {
                CType::Function => CType::Function,
                CType::Array(t, _) => t.pointer(),
                t => t.pointer(),
            },
            tag::MEMBER_POINTER => CType::Int(word as u8, true),
            tag::SUBROUTINE => CType::Function,
            tag::ENUM => {
                // Only negative names make it signed, which its base type tells.
                let name = self.name(e);
                self.listed(e, name.as_deref(), false, depth)
            }
            tag::TYPEDEF => {
                let target = self.linked(e, at::TYPE);
                let anonymous = target.filter(|t| {
                    matches!(t.tag, tag::STRUCTURE | tag::UNION | tag::CLASS | tag::ENUM) && !t.has(at::NAME) && !t.has(at::DECLARATION)
                });
                match (anonymous, self.name(e)) {
                    (Some(t), Some(name)) => {
                        let t = match t.tag {
                            tag::ENUM => self.listed(&t, Some(&name), true, depth),
                            _ => self.record(&t, &name, true),
                        };
                        // Other uses of the structure share this name.
                        if let Some(Value::Entry(at)) = e.get(at::TYPE) {
                            self.types.insert(at, t.clone());
                        }
                        t
                    }
                    _ => self.type_of(e, depth),
                }
            }
            tag::STRUCTURE | tag::CLASS | tag::UNION => {
                let name = self.name(e);
                if e.has(at::DECLARATION) || size.is_none() {
                    let kind = if e.tag == tag::UNION { "union" } else { "struct" };
                    return CType::Named(format!("{kind} {}", identifier(&name.unwrap_or_default())));
                }
                self.record(e, &name.unwrap_or_else(|| "unnamed".to_string()), false)
            }
            tag::ARRAY => {
                let element = self.type_of(e, depth);
                let mut counts = Vec::new();
                for r in self.children(e).iter().filter(|r| r.tag == tag::RANGE) {
                    let last = r.number(at::UPPER_BOUND).map(|b| b.wrapping_add(1));
                    counts.push(r.number(at::COUNT).or(last).filter(|n| *n < 1 << 32).unwrap_or(0));
                }
                counts.iter().rev().fold(element, |t, n| CType::Array(Box::new(t), *n))
            }
            // Qualifiers such as `const` and `volatile`.
            _ => self.type_of(e, depth),
        }
    }

    /// A number whose values have names, or the number alone when it has none.
    fn listed(&mut self, e: &Entry<'a>, name: Option<&str>, typedef: bool, depth: usize) -> CType {
        let (size, signed) = match self.type_of(e, depth).plain() {
            CType::Int(size, signed) => (size, signed),
            CType::Void => (e.number(at::SIZE).filter(|s| matches!(s, 1 | 2 | 8)).unwrap_or(4) as u8, false),
            t => return t,
        };
        let mut values = Vec::new();
        for v in self.children(e).iter().filter(|v| v.tag == tag::ENUMERATOR) {
            if let (Some(name), Some(value)) = (self.name(v), v.number(at::CONST_VALUE)) {
                values.push((identifier(&name), value));
            }
        }
        self.names.listed(name, typedef, values, (size, signed), &mut self.lists)
    }

    fn record(&mut self, e: &Entry<'a>, name: &str, typedef: bool) -> CType {
        let mut summary = DefaultHasher::new();
        (e.tag == tag::UNION, e.number(at::SIZE)).hash(&mut summary);
        for f in self.children(e).iter().filter(|f| f.tag == tag::MEMBER) {
            (self.name(f), f.number(at::MEMBER_LOCATION)).hash(&mut summary);
        }
        let kind = match e.tag {
            _ if typedef => "",
            tag::UNION => "union ",
            _ => "struct ",
        };
        let (key, new) = self.names.key(format!("{kind}{}", identifier(name)), summary.finish());
        if new {
            self.waiting.push((key.clone(), e.at));
        }
        CType::Record(key)
    }

    /// Reads the fields of the structures met so far, which can name others.
    fn read_records(&mut self, out: &mut Symbols) {
        while let Some((key, at)) = self.waiting.pop() {
            let Some(e) = self.unit_at(at).and_then(|u| self.entry(at, u)) else { continue };
            let mut record = Record { union: e.tag == tag::UNION, size: e.number(at::SIZE).unwrap_or(0), fields: Vec::new() };
            for f in self.children(&e) {
                // Static members have no place in the structure.
                if !matches!(f.tag, tag::MEMBER | tag::INHERITANCE) || f.has(at::EXTERNAL) || f.has(at::DECLARATION) {
                    continue;
                }
                let name = match self.name(&f) {
                    Some(n) => identifier(&n),
                    None if f.tag == tag::INHERITANCE => format!("base{}", record.fields.len()),
                    None => String::new(),
                };
                let inner = self.linked(&f, at::TYPE).filter(|t| {
                    matches!(t.tag, tag::STRUCTURE | tag::UNION | tag::CLASS) && !t.has(at::NAME) && t.has(at::SIZE)
                });
                let t = match inner {
                    Some(t) if !self.types.contains_key(&t.at) => {
                        let outer = key.split(' ').next_back().unwrap_or_default();
                        let own = format!("{outer}_{}", if name.is_empty() { format!("part{}", record.fields.len() + 1) } else { name.clone() });
                        let kind = self.record(&t, &own, false);
                        self.types.insert(t.at, kind.clone());
                        kind
                    }
                    _ => self.type_of(&f, 0),
                };
                let mut offset = match f.get(at::MEMBER_LOCATION) {
                    // Old versions compute it: `DW_OP_plus_uconst`.
                    Some(Value::Bytes([0x23, rest @ ..])) => Cursor { r: Reader(rest), at: 0 }.uleb().unwrap_or(0),
                    Some(Value::Bytes(_)) => continue,
                    _ => f.number(at::MEMBER_LOCATION).unwrap_or(0),
                };
                let unit = u64::from(t.size(self.units[f.unit].address as u8)).max(1);
                let bits = f.number(at::BIT_SIZE).filter(|n| (1..=64).contains(n)).map(|count| {
                    let first = match (f.number(at::DATA_BIT_OFFSET), f.number(at::BIT_OFFSET)) {
                        (Some(first), _) => first,
                        // Old versions count from the highest bit of the unit.
                        (_, Some(n)) => offset * 8 + (unit * 8).saturating_sub(n + count),
                        _ => offset * 8,
                    };
                    offset = first / 8 / unit * unit;
                    ((first - offset * 8) as u8, count as u8)
                });
                record.fields.push(Field { name, offset, t, bits });
            }
            out.records.insert(key, record);
        }
    }
}

fn base_type(name: &str, size: u64, encoding: u64) -> CType {
    match (encoding, size) {
        _ if name == "char" => CType::Char,
        (4, 4 | 8) => CType::Float(size as u8),
        (4, _) => CType::Named("long double".to_string()),
        (5 | 6 | 0x0d, 1 | 2 | 4 | 8) => CType::Int(size as u8, true),
        (_, 1 | 2 | 4 | 8) => CType::Int(size as u8, false),
        (_, 0) => CType::Void,
        _ => CType::Array(Box::new(CType::Int(1, false)), size),
    }
}

fn read_abbreviations(r: Reader, at: u64) -> HashMap<u64, Abbreviation> {
    let mut out = HashMap::new();
    let mut c = Cursor { r, at };
    let mut one = || {
        let code = c.uleb().filter(|c| *c != 0)?;
        let (tag, children) = (c.uleb()? as u16, c.uint(1)? != 0);
        let mut attributes = Vec::new();
        loop {
            let (name, form) = (c.uleb()? as u16, c.uleb()? as u16);
            let constant = if form == 0x21 { c.sleb()? } else { 0 };
            if (name, form) == (0, 0) {
                return Some((code, Abbreviation { tag, children, attributes }));
            }
            if attributes.len() > 200 {
                return None;
            }
            attributes.push((name, form, constant));
        }
    };
    while let Some((code, a)) = one() {
        out.entry(code).or_insert(a);
    }
    out
}
