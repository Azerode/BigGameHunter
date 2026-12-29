//! The function table that every Go program keeps, to print the stack when it
//! crashes: `runtime.pclntab`.

use super::types::Reader;
use crate::image::{Arch, Image, Postponed, Section};
use std::collections::BTreeSet;

/// How a table is written, from the oldest to the newest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Version {
    /// 1.2 to 1.15.
    V2,
    /// 1.16 and 1.17.
    V16,
    /// 1.18 and 1.19.
    V18,
    /// 1.20 and later.
    V20,
}

/// No program has more functions.
const MOST_FUNCTIONS: u64 = 4_000_000;

/// Longest name or path that is read.
const LONGEST: usize = 4096;

pub struct Table<'a> {
    pub version: Version,
    bytes: &'a [u8],
    word: u64,
    /// Where the code starts. Newer tables count from there.
    text: u64,
    count: u64,
    names: u64,
    units: u64,
    files: u64,
    lines: u64,
    functions: u64,
    /// Where the descriptions of the parameters are.
    details: Option<u64>,
    /// Whether the lists of the calls of `defer` start with a count.
    pub counted: bool,
}

/// What the table says about a function.
#[derive(Debug, Clone, Default)]
pub struct Entry {
    pub start: u64,
    pub end: u64,
    pub name: String,
    pub file: String,
    pub line: u32,
    /// Distance from the arguments, and size, of each part of the parameters.
    /// Nothing when this version does not tell, or not all of them.
    pub parameters: Option<Vec<(u8, u8)>>,
    /// Parts of the same value: the first one and their number. Not all of them
    /// when there are too many parameters.
    pub joined: Vec<(usize, usize)>,
    /// Bytes of the parameters and the results on the stack, when it is known.
    pub on_stack: Option<u32>,
    /// Where it keeps the calls of its `defer`.
    pub postponed: Option<Postponed>,
}

/// Finds the header of the table: a number for each version, then two zeros, the
/// size of an instruction and the one of an address.
pub fn header(image: &Image) -> Option<(Version, u64)> {
    let word = image.abi.word();
    let mut found = None;
    for s in image.sections.iter().filter(|s| !s.exec) {
        for (i, b) in s.data.chunks_exact(8).enumerate() {
            let version = match b[..4] {
                [0xfb, 0xff, 0xff, 0xff] => Version::V2,
                [0xfa, 0xff, 0xff, 0xff] => Version::V16,
                [0xf0, 0xff, 0xff, 0xff] => Version::V18,
                [0xf1, 0xff, 0xff, 0xff] => Version::V20,
                _ => continue,
            };
            let addr = s.addr + 8 * i as u64;
            if b[4..6] == [0, 0] && matches!(b[6], 1 | 4) && b[7] == word && is_table(s, 8 * i, version, word.into()) {
                found = found.or(Some((version, addr)));
            }
        }
    }
    found
}

/// Whether the places that the header gives are inside the section, in order.
fn is_table(s: &Section, at: usize, version: Version, word: u64) -> bool {
    let bytes = &s.data[at..];
    let read = |n: u64| uint(bytes, 8 + n * word, word);
    let Some(count) = read(0).filter(|n| (1..MOST_FUNCTIONS).contains(n)) else { return false };
    let first = match version {
        Version::V2 => return 8 + word + 2 * word * count < bytes.len() as u64,
        Version::V16 => 2,
        Version::V18 | Version::V20 => 3,
    };
    let places: Vec<u64> = (first..first + 5).filter_map(read).collect();
    places.len() == 5 && places.is_sorted() && places[4] < bytes.len() as u64 && places[0] >= 8 + 7 * word
}

fn uint(bytes: &[u8], at: u64, size: u64) -> Option<u64> {
    let at = usize::try_from(at).ok()?;
    let part = bytes.get(at..at.checked_add(size as usize)?)?;
    Some(part.iter().rev().fold(0, |v, b| v << 8 | u64::from(*b)))
}

/// A number written seven bits at a time.
pub fn varint(bytes: &[u8]) -> Option<u32> {
    let mut value = 0u32;
    for (i, b) in bytes.iter().take(5).enumerate() {
        value |= u32::from(b & 0x7f).checked_shl(7 * i as u32)?;
        if b & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

fn text(bytes: &[u8], at: u64) -> Option<String> {
    let rest = bytes.get(usize::try_from(at).ok()?..)?;
    let end = rest.iter().take(LONGEST).position(|b| *b == 0)?;
    std::str::from_utf8(&rest[..end]).ok().map(str::to_string)
}

impl<'a> Table<'a> {
    pub fn read(image: &'a Image) -> Option<Table<'a>> {
        let (version, addr) = header(image)?;
        let bytes = image.bytes_at(addr);
        let word = u64::from(image.abi.word());
        let place = |n: u64| uint(bytes, 8 + n * word, word);
        let count = place(0)?;
        let mut t = Table { version, bytes, word, text: 0, count, names: 0, units: 0, files: 0, lines: 0, functions: 8 + word, details: None, counted: false };
        if version > Version::V2 {
            let first = if version == Version::V16 { 2 } else { 3 };
            [t.names, t.units, t.files, t.lines, t.functions] = [place(first)?, place(first + 1)?, place(first + 2)?, place(first + 3)?, place(first + 4)?];
        }
        if version >= Version::V18 {
            let module = Module::find(image, (version, addr))?;
            t.text = module.text(image)?;
            t.details = (0..50).filter_map(|n| module.word(image, n)).filter(|a| *a != 0).find(|a| t.has_details(image, *a));
        } else {
            let table = usize::try_from(t.functions + (2 * count + 1) * word).ok()?;
            t.files = if version == Version::V2 { uint(bytes, table as u64, 4)? } else { t.files };
        }
        Some(t)
    }

    /// Size of the numbers in the list of functions.
    fn unit(&self) -> u64 {
        if self.version >= Version::V18 { 4 } else { self.word }
    }

    /// Start of a function, and the place of what is said about it.
    fn place(&self, i: u64) -> Option<(u64, u64)> {
        let at = self.functions + 2 * i * self.unit();
        let start = self.text.wrapping_add(uint(self.bytes, at, self.unit())?);
        // The last one only says where the code ends.
        let about = if i < self.count { uint(self.bytes, at + self.unit(), self.unit())? } else { 0 };
        Some((start, if self.version == Version::V2 { about } else { self.functions.checked_add(about)? }))
    }

    /// Reads a number of the description of a function, by its position after
    /// the address.
    fn field(&self, about: u64, n: u64) -> Option<u32> {
        uint(self.bytes, about.checked_add(self.unit() + 4 * n)?, 4).map(|v| v as u32)
    }

    pub fn entries(&self, image: &Image) -> Vec<Entry> {
        // Each function ends where the next one starts. In a damaged table, the
        // next one can be anywhere.
        let starts: BTreeSet<u64> = (0..=self.count).filter_map(|i| Some(self.place(i)?.0)).collect();
        let entry = |i: u64| {
            let (start, about) = self.place(i)?;
            let end = *starts.range(start.checked_add(1)?..).next()?;
            self.entry(image, (start, end), about)
        };
        let mut out: Vec<Entry> = (0..self.count).filter_map(entry).collect();
        out.sort_by_key(|f| f.start);
        out.dedup_by_key(|f| f.start);
        out
    }

    fn entry(&self, image: &Image, (start, end): (u64, u64), about: u64) -> Option<Entry> {
        let name = text(self.bytes, self.names.checked_add(self.field(about, 0)?.into())?)?;
        if !image.is_code(start) || name.is_empty() {
            return None;
        }
        let (file, line) = self.origin(about).unwrap_or_default();
        let told = self.parameters(image, about);
        let joined = told.iter().flat_map(|p| p.joined.iter().copied()).collect();
        Some(Entry { start, end, name, file, line, parameters: told.filter(|p| p.whole).map(|p| p.parts), joined, on_stack: self.on_stack(about), postponed: self.postponed(image, about) })
    }

    fn on_stack(&self, about: u64) -> Option<u32> {
        /// More is a mark for functions that do not say it.
        const MOST: u32 = 0x8000;
        self.field(about, 1).filter(|n| *n < MOST)
    }

    /// First value of a list that says which file or line each instruction has.
    fn first_value(&self, about: u64, n: u64) -> Option<u32> {
        let at = self.lines.checked_add(self.field(about, n)?.into())?;
        let change = varint(self.bytes.get(usize::try_from(at).ok()?..)?)?;
        // Lists start from -1, and the last bit has the sign.
        let change = if change & 1 == 1 { !(change >> 1) } else { change >> 1 } as i32;
        u32::try_from(change.checked_sub(1)?).ok()
    }

    /// The file and the line where a function starts.
    fn origin(&self, about: u64) -> Option<(String, u32)> {
        let file = u64::from(self.first_value(about, 4)?);
        let name = if self.version == Version::V2 {
            text(self.bytes, uint(self.bytes, self.files + 4 * file, 4)?)?
        } else {
            let unit = u64::from(self.field(about, 7)?);
            let at = uint(self.bytes, self.units.checked_add(4 * (unit + file))?, 4).filter(|a| *a != u64::from(u32::MAX))?;
            text(self.bytes, self.files.checked_add(at)?)?
        };
        let line = if self.version >= Version::V20 { self.field(about, 8)? } else { self.first_value(about, 5)? };
        Some((name, line))
    }

    /// Place of one of the lists that some functions have.
    fn detail(&self, about: u64, wanted: u64) -> Option<u32> {
        let fixed = if self.version == Version::V20 { 9 } else { 8 };
        let count = self.field(about, fixed)? >> 24;
        let before = u64::from(self.field(about, 6)?);
        if before > 100 || wanted >= u64::from(count) {
            return None;
        }
        self.field(about, fixed + 1 + before + wanted).filter(|v| *v != u32::MAX)
    }

    /// Whether the lists of the functions are counted from an address.
    fn has_details(&self, image: &Image, from: u64) -> bool {
        const TRIED: usize = 40;
        let all = (0..self.count).filter_map(|i| self.detail(self.place(i)?.1, PARAMETERS));
        let some: Vec<u32> = all.take(TRIED).collect();
        !some.is_empty() && some.iter().all(|d| parameters(image.bytes_at(from.wrapping_add(u64::from(*d)))).is_some())
    }

    fn postponed(&self, image: &Image, about: u64) -> Option<Postponed> {
        if self.version < Version::V18 {
            return None;
        }
        let word = image.abi.word();
        let (marks, first) = postponed(image.bytes_at(self.details?.wrapping_add(self.detail(about, POSTPONED)?.into())), self.counted, word)?;
        // The distances are from the place where the function keeps the frame pointer.
        let start = if image.arch == Arch::X64 { i64::from(word) } else { 0 };
        Some(Postponed { first: -start - i64::from(first), marks: -start - i64::from(marks) })
    }

    fn parameters(&self, image: &Image, about: u64) -> Option<Parameters> {
        let from = self.details?;
        match self.detail(about, PARAMETERS) {
            Some(d) => parameters(image.bytes_at(from.wrapping_add(d.into()))),
            None => Some(Parameters { whole: true, ..Parameters::default() }),
        }
    }
}

/// Number of the list that says where the calls of `defer` are.
const POSTPONED: u64 = 4;

/// Number of the list that describes the parameters.
const PARAMETERS: u64 = 5;

/// Two distances: the one of the marks, and the one of the first call. Before Go
/// 1.22, the list has the number of calls, then the distance of each one.
fn postponed(bytes: &[u8], counted: bool, word: u8) -> Option<(u32, u32)> {
    let mut numbers = bytes.split_inclusive(|b| b & 0x80 == 0).map_while(varint);
    let (marks, next) = (numbers.next()?, numbers.next()?);
    let first = if counted {
        let all: Vec<u32> = numbers.take(next.min(8) as usize).collect();
        let (first, last) = (*all.iter().max()?, *all.iter().min()?);
        // One after the other.
        Some(first).filter(|_| u64::from(first - last) == u64::from(word) * (all.len() as u64 - 1))?
    } else {
        next
    };
    (first > 0 && first % u32::from(word) == 0).then_some((marks, first))
}

/// The description of the parameters of a function.
#[derive(Debug, Clone, PartialEq, Default)]
struct Parameters {
    /// The place and the size of each part.
    parts: Vec<(u8, u8)>,
    /// Parts of the same value: the first one and their number.
    joined: Vec<(usize, usize)>,
    /// Nothing was left out.
    whole: bool,
}

/// Reads the description of the parameters: their place and their size, with
/// marks around those that have several parts. Nothing when this is not such a
/// list.
fn parameters(bytes: &[u8]) -> Option<Parameters> {
    /// The runtime never writes more.
    const MOST: usize = 180;
    const END: u8 = 0xff;
    const OPEN: u8 = 0xfe;
    const CLOSE: u8 = 0xfd;
    const MORE: u8 = 0xfc;
    const FAR: u8 = 0xfb;
    const FIRST_MARK: u8 = 0xf0;
    let mut out = Parameters { whole: true, ..Parameters::default() };
    // Where each value that is still open starts, when nothing opened inside.
    let mut open: Vec<Option<usize>> = Vec::new();
    let mut at = 0;
    while at < MOST {
        match *bytes.get(at)? {
            END => return open.is_empty().then_some(out),
            OPEN => {
                open.iter_mut().for_each(|o| *o = None);
                open.push(Some(out.parts.len()));
            }
            CLOSE => {
                let first = open.pop()?;
                out.joined.extend(first.map(|f| (f, out.parts.len() - f)).filter(|j| j.1 > 1 && out.parts[j.0..].iter().all(|p| p.1 == out.parts[j.0].1)));
            }
            MORE | FAR => {
                out.whole = false;
                open.iter_mut().for_each(|o| *o = None);
            }
            FIRST_MARK.. => return None,
            place => {
                at += 1;
                let size = *bytes.get(at).filter(|s| matches!(s, 0 | 1 | 2 | 4 | 8))?;
                if size > 0 {
                    out.parts.push((place, size));
                }
            }
        }
        at += 1;
    }
    None
}

/// The description of the whole program (`runtime.moduledata`), found by the
/// address of the table, which comes first.
struct Module {
    addr: u64,
    /// Position of the start of the code: older versions have fewer tables.
    code: u64,
}

impl Module {
    fn find(image: &Image, (version, table): (Version, u64)) -> Option<Module> {
        let word = usize::from(image.abi.word());
        let code = if version == Version::V2 { 12 } else { 22 };
        for s in image.sections.iter().filter(|s| !s.exec) {
            for (i, b) in s.data.chunks_exact(word).enumerate() {
                let module = Module { addr: s.addr + (i * word) as u64, code };
                if uint(b, 0, word as u64) == Some(table) && module.text(image).is_some() {
                    return Some(module);
                }
            }
        }
        None
    }

    fn word(&self, image: &Image, n: u64) -> Option<u64> {
        let word = u64::from(image.abi.word());
        image.read_uint(self.addr.checked_add(n * word)?, word)
    }

    /// Where the descriptions of the types are.
    fn types(&self, image: &Image, version: Version) -> Option<(u64, u64)> {
        let at = self.code + if version >= Version::V20 { 15 } else { 13 };
        let start = self.word(image, at).filter(|a| image.section_at(*a).is_some())?;
        let next = self.word(image, at + 1)?;
        // Go 1.27 has a size in between, and the tables of methods at the end of
        // the same place: they are worth reading.
        let end = if next > start { last_type(image, start, next)? } else { self.word(image, at + 2)?.min(start.checked_add(self.word(image, at + 3)?)?) };
        if end <= start {
            return None;
        }
        image.section_at(end - 1).is_some().then_some((start, end))
    }

    /// Start of the code: after the address of the table, lists of three
    /// words, and the limits of the functions.
    fn text(&self, image: &Image) -> Option<u64> {
        let (start, first) = (self.word(image, self.code)?, self.word(image, self.code - 2)?);
        (image.is_code(start) && first >= start && self.word(image, self.code + 1)? > start).then_some(start)
    }
}

/// The end of the last description of a type. Before Go 1.27, the texts and other
/// constants come after it, and the program does not say where they start.
fn last_type(image: &Image, start: u64, end: u64) -> Option<u64> {
    let word = u64::from(image.abi.word());
    // Damage can put the end billions of bytes further.
    let end = end.min(start + image.bytes_at(start).len() as u64);
    let start = start.next_multiple_of(word);
    let last = (0..end.checked_sub(start)? / word).rev().map(|n| start + n * word).find(|a| is_type(image, start, *a))?;
    Some(last + 4 * word + 16)
}

/// Whether the description of a type starts there: its size, the part of it with
/// addresses, a number, marks, how it is aligned twice, its kind, two
/// addresses, and the place of its name.
pub fn is_type(image: &Image, types: u64, a: u64) -> bool {
    /// The kinds of types, and the marks next to them.
    const KINDS: std::ops::RangeInclusive<u8> = 1..=26;
    const KIND: u8 = 0x1f;
    let word = u64::from(image.abi.word());
    let bytes = image.bytes_at(a);
    let read = |at: u64, size: u64| uint(bytes, at, size);
    let (Some(size), Some(with_addresses), Some(marks)) = (read(0, word), read(word, word), bytes.get(2 * word as usize + 4..2 * word as usize + 8)) else {
        return false;
    };
    let aligned = marks[1] == marks[2] && matches!(marks[1], 1 | 2 | 4 | 8);
    if with_addresses > size || !aligned || !KINDS.contains(&(marks[3] & KIND)) || size % u64::from(marks[1]) != 0 {
        return false;
    }
    // How to compare two values, and which parts of one are addresses.
    let nothing_or_data = |at: u64, needed: bool| read(at, word).is_some_and(|p| if p == 0 { !needed } else { image.section_at(p).is_some_and(|s| !s.exec) });
    if !nothing_or_data(2 * word + 8, false) || !nothing_or_data(3 * word + 8, with_addresses > 0) {
        return false;
    }
    let Some(name) = read(4 * word + 8, 4).filter(|n| *n > 0).and_then(|n| types.checked_add(n)) else { return false };
    // Some marks, then the length on one byte or more. It had two before Go 1.17.
    let name = image.bytes_at(name);
    let length = |at: usize| name.get(at).map(|n| usize::from(*n)).filter(|n| *n > 0);
    let is_name = |at: usize, n: usize| name.get(at..at + n).is_some_and(|t| t.iter().all(|b| matches!(b, b' '..=b'~')));
    name.first().is_some_and(|m| *m < 16) && [1, 2].iter().any(|at| length(*at).is_some_and(|n| is_name(at + 1, n.min(100))))
}

/// Where the descriptions of the types are.
pub fn types(image: &Image) -> Option<(u64, u64)> {
    let found = header(image)?;
    Module::find(image, found)?.types(image, found.0)
}

/// Reads the descriptions of the types.
pub fn reader(image: &Image) -> Option<Reader<'_>> {
    let found = header(image)?;
    let module = Module::find(image, found)?;
    // The tables of Go 1.16 are those of 1.17, and those of 1.18 those of 1.19.
    let version = found.0;
    Some(Reader::new(image, module.types(image, version)?, module.text(image)?, version <= Version::V16, version <= Version::V18))
}

/// Where the constant texts can start: they come first among the constants.
pub fn constants(image: &Image) -> Option<u64> {
    let module = Module::find(image, header(image)?)?;
    // The types and what goes with functions come after, in their own sections or
    // in this one.
    let starts = |a: &u64| image.sections.iter().any(|s| s.addr == *a && !s.exec && !s.write);
    let first = (module.code + 14..module.code + 24).filter_map(|n| module.word(image, n)).filter(starts).min();
    // The types come before them in the same place, before Go 1.27.
    match types(image) {
        Some((start, end)) if first == Some(start) => Some(end),
        _ => first,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parameters_are_read_with_their_parts() {
        // func(items []T, name string, n int32)
        let list = [0xfe, 0, 8, 8, 8, 16, 8, 0xfd, 0xfe, 24, 8, 32, 8, 0xfd, 40, 4, 0xff];
        assert_eq!(parameters(&list), Some(Parameters { parts: vec![(0, 8), (8, 8), (16, 8), (24, 8), (32, 8), (40, 4)], joined: vec![(0, 3), (3, 2)], whole: true }));
        assert!(!parameters(&[0, 8, 0xfc, 0xff]).unwrap().whole);
        assert_eq!(parameters(&[0, 9, 0xff]), None);
        assert_eq!(parameters(&[0xfe, 0, 8, 0xff]), None);
        assert_eq!(parameters(&[0, 8]), None);
    }

    #[test]
    fn places_of_postponed_calls_are_read() {
        assert_eq!(postponed(&[0x19, 0x90, 1, 7], false, 8), Some((0x19, 0x90)));
        assert_eq!(postponed(&[0x19, 2, 0x10, 0x18, 7], true, 8), Some((0x19, 0x18)));
        assert_eq!(postponed(&[0x19, 2, 0x10, 0x28, 7], true, 8), None);
        assert_eq!(postponed(&[0x19, 0x11], false, 8), None);
        assert_eq!(postponed(&[], true, 8), None);
    }

    #[test]
    fn numbers_are_read_seven_bits_at_a_time() {
        assert_eq!(varint(&[0x7f]), Some(127));
        assert_eq!(varint(&[0x80, 1]), Some(128));
        assert_eq!(varint(&[0x80; 9]), None);
    }
}
