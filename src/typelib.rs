//! Type libraries: what a file with objects for other programs says about them.
//! Controls and libraries of Windows have one, alone in a `.tlb` file or inside
//! a `.dll` or `.ocx` file. It gives the name of each class and of its members,
//! with the place of each member in the table of the object, and the number that
//! programs use when they only know the object when they run.
//!
//! Microsoft never described the format. The file starts with a header, then the
//! place of each table: types, names, identifiers and composed types.

use crate::ctype::CType;
use crate::objects::{reference, variant, Action, Class, Member, Objects, VARIANT};
use std::collections::{BTreeMap, BTreeSet};

const START: &[u8] = b"MSFT\x02\x00\x01\x00";
/// Identifier of an interface.
pub type Id = [u8; 16];

/// What is known about one member.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// In the table of the object. Some members only have a number.
    pub place: Option<u32>,
    pub number: i32,
    pub member: Member,
}

/// An interface, under the name of the class that has it first.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Described {
    pub id: Id,
    pub name: String,
    pub entries: Vec<Entry>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Library {
    /// As the author of a program writes it before the name of a class.
    pub name: String,
    pub classes: Vec<Described>,
}

/// Sizes of what the tables contain.
const TYPE: usize = 0x64;
const TABLES: usize = 15;

/// Tables, by their position in the list.
const TYPES: usize = 0;
const OTHER_TYPES: usize = 1;
const LINKS: usize = 3;
const IDENTIFIERS: usize = 5;
const NAMES: usize = 7;
const COMPOSED: usize = 9;

/// Kinds of types.
const ENUMERATION: u32 = 0;
const INTERFACE: u32 = 3;
const DISPATCH: u32 = 4;
const CLASS: u32 = 5;
const ALIAS: u32 = 6;

/// Most of what a real file has, so that a damaged one takes no time.
const MOST_TYPES: usize = 5000;
const MOST_MEMBERS: usize = 5000;
/// In the whole library, with those that interfaces take from others.
const MOST_ENTRIES: usize = 200_000;
const DEEPEST: usize = 16;
/// The members that every object has, which the source does not show.
const ALWAYS: u32 = 0xc;
/// The two interfaces that the others start with, by the first four bytes of
/// their identifiers. The source never shows their members.
const FIRST: [[u8; 4]; 2] = [[0; 4], [0, 4, 2, 0]];

/// Whether a file can have a type library.
pub fn is_inside(file: &[u8]) -> bool {
    places(file).next().is_some()
}

fn places(file: &[u8]) -> impl Iterator<Item = usize> + '_ {
    file.windows(START.len()).enumerate().filter(|w| w.1 == START).map(|w| w.0)
}

/// Names of the files that a program mentions and that can have a library, in
/// lower case.
pub fn mentioned(program: &[u8]) -> BTreeSet<String> {
    const ENDS: [&[u8]; 4] = [b".ocx", b".tlb", b".olb", b".dll"];
    const LONGEST: usize = 100;
    let in_name = |b: &u8| b.is_ascii_alphanumeric() || b"_-.~ ()$".contains(b);
    let ends = program.windows(4).enumerate().filter(|w| w.1[0] == b'.' && ENDS.iter().any(|e| w.1.eq_ignore_ascii_case(e)));
    let names = ends.map(|(at, end)| {
        let length = program[..at].iter().rev().take(LONGEST).take_while(|b| in_name(b)).count();
        String::from_utf8_lossy(&program[at - length..at + end.len()]).to_lowercase()
    });
    names.collect()
}

/// Reads the libraries of a file.
pub fn read(file: &[u8]) -> Vec<Library> {
    /// A file has one, or a few for different versions.
    const MOST: usize = 8;
    places(file).take(MOST).filter_map(|at| Reader::new(&file[at..])?.library()).collect()
}

struct Reader<'a> {
    bytes: &'a [u8],
    /// Where each table is, and its size.
    tables: [(usize, usize); TABLES],
    count: usize,
}

/// A type of the file, or of another file.
#[derive(Clone, Copy)]
enum Found {
    Here(usize),
    Elsewhere { kind: u32, id: Option<Id> },
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Option<Reader<'a>> {
        let mut r = Reader { bytes, tables: [(0, 0); TABLES], count: 0 };
        r.count = r.u32(0x20)? as usize;
        if r.count > MOST_TYPES {
            return None;
        }
        // A file with texts for help has one more word.
        let more = if r.u32(0x14)? & 0x100 != 0 { 4 } else { 0 };
        let list = 0x54 + more + 4 * r.count;
        for i in 0..TABLES {
            r.tables[i] = (r.u32(list + 16 * i)? as usize, r.u32(list + 16 * i + 4)? as usize);
        }
        (r.tables[TYPES].1 >= TYPE * r.count).then_some(r)
    }

    fn u32(&self, at: usize) -> Option<u32> {
        Some(u32::from_le_bytes(*self.bytes.get(at..)?.first_chunk()?))
    }

    /// A word of a table.
    fn word(&self, table: usize, at: usize) -> Option<u32> {
        let (start, size) = self.tables[table];
        (at.checked_add(4)? <= size).then(|| self.u32(start.checked_add(at)?))?
    }

    /// A word that describes a type.
    fn of_type(&self, index: usize, at: usize) -> Option<u32> {
        if index >= self.count {
            return None;
        }
        self.word(TYPES, index * TYPE + at)
    }

    fn kind(&self, index: usize) -> Option<u32> {
        Some(self.of_type(index, 0)? & 15)
    }

    fn name(&self, at: u32) -> Option<String> {
        let at = at as usize;
        let size = (self.word(NAMES, at.checked_add(8)?)? & 0xff) as usize;
        let start = self.tables[NAMES].0.checked_add(at)?.checked_add(12)?;
        let text = self.bytes.get(start..start + size)?;
        let good = text.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_') && text.first().is_some_and(|b| !b.is_ascii_digit());
        good.then(|| String::from_utf8_lossy(text).into_owned())
    }

    fn identifier(&self, at: u32) -> Option<Id> {
        let (start, size) = self.tables[IDENTIFIERS];
        let at = at as usize;
        (at.checked_add(16)? <= size).then(|| self.bytes.get(start.checked_add(at)?..)?.first_chunk().copied())?
    }

    fn library(&self) -> Option<Library> {
        let name = self.name(self.u32(0x38)?).unwrap_or_default();
        let named = self.classes();
        let mut classes = Vec::new();
        let mut total = 0;
        for i in 0..self.count {
            if total > MOST_ENTRIES {
                break;
            }
            let Some(id) = self.interface(i).filter(|id| !is_first(id)) else { continue };
            let Some(own) = self.of_type(i, 0x34).and_then(|n| self.name(n)) else { continue };
            let name = named.get(&i).cloned().unwrap_or(own);
            let mut entries = self.entries(i, 0);
            // Lists from Microsoft have a second, hidden name for their elements.
            let hidden = entries.iter_mut().filter(|e| e.member.name == "ControlDefault" && !e.member.params.is_empty());
            hidden.for_each(|e| e.member.name = "Item".into());
            total += entries.len();
            classes.push(Described { id, name, entries });
        }
        (!classes.is_empty()).then_some(Library { name, classes })
    }

    /// The identifier of a type that is an interface.
    fn interface(&self, index: usize) -> Option<Id> {
        matches!(self.kind(index)?, INTERFACE | DISPATCH).then(|| self.identifier(self.of_type(index, 0x2c)?))?
    }

    /// The first interface of each class, with the name of the class. When several
    /// classes share it, the one whose name is the closest gives it.
    fn classes(&self) -> BTreeMap<usize, String> {
        let mut out: BTreeMap<usize, String> = BTreeMap::new();
        for class in (0..self.count).filter(|i| self.kind(*i) == Some(CLASS)) {
            let Some(interface) = self.first_interface(class) else { continue };
            let name = |i: usize| self.of_type(i, 0x34).and_then(|n| self.name(n));
            let (Some(name), Some(of)) = (name(class), name(interface)) else { continue };
            let plain = |n: &str| n.trim_start_matches('_').trim_start_matches('I').to_lowercase();
            // Otherwise the shortest name, which has no version at the end.
            let rank = |name: &str| (plain(&of).trim_end_matches(char::is_numeric) != plain(name), name.len());
            if out.get(&interface).is_none_or(|before| rank(&name) < rank(before)) {
                out.insert(interface, name);
            }
        }
        out
    }

    fn first_interface(&self, class: usize) -> Option<usize> {
        let count = (self.of_type(class, 0x4c)? & 0xffff) as usize;
        let mut at = self.of_type(class, 0x54)?;
        let mut first = None;
        for _ in 0..count.min(DEEPEST) {
            let (kind, flags) = (self.word(LINKS, at as usize)?, self.word(LINKS, at as usize + 4)?);
            if let Found::Here(i) = self.found(kind)? {
                // The others are for the events.
                if flags & 2 == 0 && (flags & 1 == 1 || first.is_none()) {
                    first = Some(i);
                }
            }
            at = self.word(LINKS, at as usize + 12)?;
            if at == u32::MAX {
                break;
            }
        }
        first
    }

    fn found(&self, link: u32) -> Option<Found> {
        let at = (link & !3) as usize;
        if link & 3 == 0 {
            return (at / TYPE < self.count).then_some(Found::Here(at / TYPE));
        }
        let (flags, id) = (self.word(OTHER_TYPES, at)?, self.word(OTHER_TYPES, at + 8)?);
        // Otherwise it is the position of the type in the other file.
        let id = if flags & 0x1_0000 != 0 { self.identifier(id) } else { None };
        Some(Found::Elsewhere { kind: flags >> 24, id })
    }

    /// The members of an interface, with those of the ones that it continues.
    fn entries(&self, index: usize, depth: usize) -> Vec<Entry> {
        let mut out = Vec::new();
        let before = self.of_type(index, 0x54).filter(|l| *l != u32::MAX && depth < DEEPEST);
        if let Some(Found::Here(other)) = before.and_then(|l| self.found(l)) {
            if self.interface(other).is_some_and(|id| !is_first(&id)) {
                out = self.entries(other, depth + 1);
            }
        }
        // An object that only answers to numbers has no places.
        let dual = self.of_type(index, 0x30).is_some_and(|f| f & 0x40 != 0);
        let has_places = self.kind(index) == Some(INTERFACE) || dual;
        out.extend(self.members(index, has_places).unwrap_or_default());
        out
    }

    fn members(&self, index: usize, has_places: bool) -> Option<Vec<Entry>> {
        let start = self.of_type(index, 4)? as usize;
        let count = self.of_type(index, 0x18)?;
        let (functions, variables) = ((count & 0xffff) as usize, (count >> 16) as usize);
        let all = functions + variables;
        if all == 0 || all > MOST_MEMBERS {
            return Some(Vec::new());
        }
        let mut at = start.checked_add(4)?;
        // After the members come their numbers, then their names.
        let numbers = at.checked_add(self.u32(start)? as usize)?;
        let mut out = Vec::new();
        for i in 0..all {
            let size = (self.u32(at)? & 0xffff) as usize;
            let number = self.u32(numbers.checked_add(4 * i)?)? as i32;
            let name = self.u32(numbers + 4 * (all + i)).filter(|n| *n != u32::MAX).and_then(|n| self.name(n));
            if let Some(name) = name {
                let entry = if i < functions { self.function(at, size, name, number, has_places) } else { self.variable(at, name, number) };
                out.extend(entry);
            }
            at = at.checked_add(size.max(4))?;
        }
        Some(out)
    }

    fn variable(&self, at: usize, name: String, number: i32) -> Option<Entry> {
        let t = self.value(self.u32(at + 4)?, 0);
        Some(Entry { place: None, number, member: Member::get(&name, Vec::new(), t.unwrap_or(variant())) })
    }

    fn function(&self, at: usize, size: usize, name: String, number: i32, has_places: bool) -> Option<Entry> {
        const HIDDEN_RESULT: u32 = 8;
        let result = self.value(self.u32(at + 4)?, 0);
        let status = self.u32(at + 4)? == 0x8000_0000 | HRESULT;
        let place = self.u32(at + 12)? & 0xfffe;
        let action = match self.u32(at + 16)? >> 3 & 15 {
            2 => Action::Get,
            4 | 8 => Action::Put,
            _ => Action::Call,
        };
        let count = (self.u32(at + 20)? & 0xffff) as usize;
        let first = (at + size).checked_sub(12 * count).filter(|f| *f >= at + 24)?;
        let mut params = Vec::new();
        let mut returned = None;
        let mut clear = true;
        for i in 0..count {
            let p = first + 12 * i;
            let (t, flags) = (self.value(self.u32(p)?, 0), self.u32(p + 8)?);
            match t {
                Some(CType::Pointer(t)) if flags & HIDDEN_RESULT != 0 => returned = Some(*t),
                Some(t) => params.push(t),
                None => clear = false,
            }
        }
        let direct = has_places && !status;
        let result = if status || returned.is_some() { returned } else { result.filter(|t| *t != CType::Void) };
        let member = Member { name, action, params, result, direct, function: None };
        Some(Entry { place: Some(place).filter(|p| has_places && clear && *p >= ALWAYS), number, member })
    }

    /// The type behind a number, or nothing when it takes an unknown size.
    fn value(&self, code: u32, depth: usize) -> Option<CType> {
        if depth > DEEPEST {
            return None;
        }
        if code & 0x8000_0000 != 0 {
            return simple(code & 0x7fff);
        }
        let (kind, of) = (self.word(COMPOSED, code as usize)? & 0x7fff, self.word(COMPOSED, code as usize + 4)?);
        match kind {
            POINTER => {
                let t = self.value(of, depth + 1);
                // A variable that has an object already is a pointer.
                Some(match t {
                    Some(CType::Named(_)) => t?.pointer(),
                    Some(t) => t.pointer(),
                    None => CType::Void.pointer(),
                })
            }
            LIST => Some(CType::Value("array".into()).pointer()),
            OTHER => self.defined(of, depth + 1),
            _ => None,
        }
    }

    /// A type that has a name.
    fn defined(&self, link: u32, depth: usize) -> Option<CType> {
        let object = |id: Option<Id>| CType::Named(id.map_or("object".into(), |id| mark(&id)));
        match self.found(link)? {
            Found::Here(i) => match self.kind(i)? {
                ENUMERATION => Some(CType::Int(4, true)),
                INTERFACE | DISPATCH => Some(object(self.interface(i))),
                CLASS => Some(object(self.first_interface(i).and_then(|i| self.interface(i)))),
                ALIAS => self.value(self.of_type(i, 0x54)?, depth),
                _ => None,
            },
            Found::Elsewhere { kind: ALIAS, id } => Some(known_alias(id, self.word(OTHER_TYPES, (link & !3) as usize + 8)?)),
            Found::Elsewhere { kind: ENUMERATION, .. } => Some(CType::Int(4, true)),
            Found::Elsewhere { kind: INTERFACE | DISPATCH | CLASS, id } => Some(object(id)),
            Found::Elsewhere { .. } => None,
        }
    }
}

const POINTER: u32 = 26;
const LIST: u32 = 27;
const OTHER: u32 = 29;
/// What tells whether a member worked.
const HRESULT: u32 = 25 << 16 | 25;

fn simple(code: u32) -> Option<CType> {
    Some(match code {
        2 => CType::Int(2, true),
        3 | 10 | 22 | 25 => CType::Int(4, true),
        4 => CType::Float(4),
        5 | 7 => CType::Float(8),
        6 | 20 => CType::Int(8, true),
        8 => CType::Named("wchar_t".into()).pointer(),
        9 | 13 => reference("object"),
        11 => CType::Truth(2),
        12 => variant(),
        16 => CType::Int(1, true),
        17 => CType::Int(1, false),
        18 => CType::Int(2, false),
        19 | 23 => CType::Int(4, false),
        21 => CType::Int(8, false),
        24 => CType::Void,
        30 | 31 => CType::Void.pointer(),
        _ => return None,
    })
}

/// Other names for simple types, which most libraries take from the one of
/// Windows itself, by the first four bytes of their identifiers. Two have none,
/// only their position there: what a control has as its font and its picture.
fn known_alias(id: Option<Id>, position: u32) -> CType {
    /// Identifiers of both, in the usual order.
    const FONT: u128 = 0xbef6e003_a874_101a_8bba_00aa00300cab;
    const PICTURE: u128 = 0x7bf80981_bf32_101a_8bbb_00aa00300cab;
    match (id, position) {
        (None, 32) => return CType::Named(format!("{{{}}}", usual(FONT))),
        (None, 36) => return CType::Named(format!("{{{}}}", usual(PICTURE))),
        _ => {}
    }
    match id.map(|id| u32::from_le_bytes([id[0], id[1], id[2], id[3]])) {
        // Distances in the unit of the window.
        Some(0xbf03_0640..=0xbf03_0643) => CType::Float(4),
        Some(0xbf03_0644 | 0xbf03_0645 | 0x6650_430b | 0x6650_430f..=0x6650_4312) => CType::Truth(2),
        Some(0x6650_430d) => CType::Named("wchar_t".into()).pointer(),
        Some(0x6650_430e) => CType::Int(8, true),
        _ => CType::Int(4, true),
    }
}

fn is_first(id: &Id) -> bool {
    FIRST.iter().any(|f| id.starts_with(f)) && id[4..8] == [0; 4]
}

/// How a type names a class before all the classes are known.
fn mark(id: &Id) -> String {
    format!("{{{}}}", usual(in_order(*id)))
}

fn marked(name: &str) -> Option<Id> {
    identifier(name.strip_prefix('{')?.strip_suffix('}')?)
}

/// Programs keep the first three parts of an identifier with their lowest byte
/// first.
fn in_order(mut id: Id) -> u128 {
    id[..4].reverse();
    id[4..6].reverse();
    id[6..8].reverse();
    u128::from_be_bytes(id)
}

fn usual(id: u128) -> String {
    let digits = format!("{id:032x}");
    [&digits[..8], &digits[8..12], &digits[12..16], &digits[16..20], &digits[20..]].join("-")
}

/// Reads an identifier in its usual form, as the programs keep it.
pub fn identifier(text: &str) -> Option<Id> {
    let digits: String = text.chars().filter(|c| *c != '-').collect();
    let number = u128::from_str_radix(&digits, 16).ok().filter(|_| digits.len() == 32)?;
    Some(in_order(number.to_be_bytes()).to_be_bytes())
}

impl Library {
    /// The library as lines of text, to keep it in the source of a pack:
    ///
    /// ```text
    /// = Library
    /// [identifier Class]
    /// 24 7 get Text() wchar_t*
    /// 28 7 put Text(wchar_t*)
    /// - -552 call AboutBox()
    /// ```
    ///
    /// Each line has the place of the member, in base 16, and its number.
    pub fn write(&self) -> String {
        let own: BTreeMap<String, &str> = self.classes.iter().map(|c| (mark(&c.id), c.name.as_str())).collect();
        let spelled = |t: &CType| own.iter().fold(spell(t), |text, (mark, name)| text.replace(mark.as_str(), name));
        let mut out = format!("= {}\n", self.name);
        for class in &self.classes {
            out += &format!("[{} {}]\n", mark(&class.id).trim_matches(['{', '}']), class.name);
            for e in &class.entries {
                let m = &e.member;
                let place = e.place.map_or("-".to_string(), |p| format!("{p:x}"));
                let action = match m.action {
                    Action::Get => "get",
                    Action::Put => "put",
                    _ => "call",
                };
                let direct = if m.direct { "!" } else { "" };
                let params: Vec<String> = m.params.iter().map(&spelled).collect();
                let result = m.result.as_ref().map_or(String::new(), |t| format!(" {}", spelled(t)));
                out += &format!("{place} {} {action}{direct} {}({}){result}\n", e.number, m.name, params.join(","));
            }
        }
        out
    }

    /// Reads what `write` gives, for several libraries.
    pub fn parse(text: &str) -> Option<Vec<Library>> {
        let mut out: Vec<Library> = Vec::new();
        for line in text.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
            if let Some(name) = line.strip_prefix("= ") {
                out.push(Library { name: name.into(), classes: Vec::new() });
            } else if let Some(title) = line.strip_prefix('[') {
                let (id, name) = title.strip_suffix(']')?.split_once(' ')?;
                out.last_mut()?.classes.push(Described { id: marked(&format!("{{{id}}}"))?, name: name.into(), entries: Vec::new() });
            } else {
                out.last_mut()?.classes.last_mut()?.entries.push(entry(line)?);
            }
        }
        for library in &mut out {
            let own: BTreeMap<String, String> = library.classes.iter().map(|c| (c.name.clone(), mark(&c.id))).collect();
            for t in library.classes.iter_mut().flat_map(|c| &mut c.entries).flat_map(|e| types(&mut e.member)) {
                rename(t, &|name| own.get(name).cloned());
            }
        }
        Some(out)
    }
}

fn entry(line: &str) -> Option<Entry> {
    let (place, rest) = line.split_once(' ')?;
    let (number, rest) = rest.split_once(' ')?;
    let (action, rest) = rest.split_once(' ')?;
    let (name, rest) = rest.split_once('(')?;
    let (params, result) = rest.split_once(')')?;
    let kind = match action.trim_end_matches('!') {
        "get" => Action::Get,
        "put" => Action::Put,
        "call" => Action::Call,
        _ => return None,
    };
    let params = params.split(',').filter(|p| !p.is_empty()).map(unspell).collect();
    let result = Some(result.trim()).filter(|r| !r.is_empty()).map(unspell);
    let place = if place == "-" { None } else { Some(u32::from_str_radix(place, 16).ok()?) };
    let member = Member { name: name.into(), action: kind, params, result, direct: action.ends_with('!'), function: None };
    Some(Entry { place, number: number.parse().ok()?, member })
}

/// Simple types, under the names that the text has for them.
const SIMPLE: &[(&str, CType)] = &[
    ("void", CType::Void),
    ("int", CType::Int(4, true)),
    ("unsigned", CType::Int(4, false)),
    ("short", CType::Int(2, true)),
    ("unsigned_short", CType::Int(2, false)),
    ("byte", CType::Int(1, false)),
    ("signed_byte", CType::Int(1, true)),
    ("long", CType::Int(8, true)),
    ("unsigned_long", CType::Int(8, false)),
    ("float", CType::Float(4)),
    ("double", CType::Float(8)),
    ("truth", CType::Truth(2)),
];

fn spell(t: &CType) -> String {
    match t {
        CType::Pointer(t) => format!("{}*", spell(t)),
        CType::Named(name) | CType::Value(name) => name.clone(),
        t => SIMPLE.iter().find(|s| s.1 == *t).map_or("void", |s| s.0).into(),
    }
}

fn unspell(text: &str) -> CType {
    if let Some(text) = text.strip_suffix('*') {
        return unspell(text).pointer();
    }
    match SIMPLE.iter().find(|s| s.0 == text) {
        Some((_, t)) => t.clone(),
        None if text == VARIANT || text == "array" => CType::Value(text.into()),
        None => CType::Named(text.into()),
    }
}

fn types(m: &mut Member) -> impl Iterator<Item = &mut CType> {
    m.params.iter_mut().chain(&mut m.result)
}

/// Gives another name to the class behind a type.
fn rename(t: &mut CType, to: &dyn Fn(&str) -> Option<String>) {
    match t {
        CType::Pointer(t) => rename(t, to),
        CType::Named(name) => *name = to(name).unwrap_or(std::mem::take(name)),
        _ => {}
    }
}

impl Objects {
    /// Adds the classes of libraries. The members that are already known stay.
    pub fn add(&mut self, libraries: &[&Library]) {
        for (library, c) in libraries.iter().flat_map(|l| l.classes.iter().map(move |c| (l, c))) {
            let class = match self.identifiers.get(&c.id) {
                Some(class) => *class,
                None => {
                    let full = format!("{}_{}", library.name, c.name);
                    let name = if self.named(&c.name).is_none() { c.name.clone() } else { full };
                    self.classes.push(Class { name, ..Class::default() });
                    self.identifiers.insert(c.id, self.classes.len() - 1);
                    self.classes.len() - 1
                }
            };
            self.kinds.entry(format!("{}.{}", library.name, c.name)).or_insert(class);
            for e in &c.entries {
                if let Some(place) = e.place {
                    self.classes[class].members.entry(place).or_insert_with(|| e.member.clone());
                }
                let numbered = self.classes[class].numbers.entry(e.number).or_insert_with(|| e.member.clone());
                if numbered.result.is_none() && e.member.result.is_some() {
                    *numbered = e.member.clone();
                }
            }
        }
        // All the classes have their final names now.
        let names: BTreeMap<String, String> = self.identifiers.iter().map(|(id, class)| (mark(id), self.classes[*class].name.clone())).collect();
        let named = |name: &str| names.get(name).cloned().or_else(|| marked(name).map(|_| "object".into()));
        for class in &mut self.classes {
            for m in class.members.values_mut().chain(class.numbers.values_mut()) {
                types(m).for_each(|t| rename(t, &named));
            }
        }
    }
}
