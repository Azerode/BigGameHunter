//! Names and types that a compiler wrote for debuggers, in one form for every
//! format. Like the program, they are untrusted: damaged tables give fewer
//! names, never a failure.

mod dwarf;
mod inflate;
mod pdb;

pub use inflate::{inflate, zlib};
pub use pdb::{build as pdb_build, managed_locals, ManagedLocal};

use crate::ctype::CType;
use crate::image::{Image, Reader, Received};
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};

/// Name under which an image keeps the content of its PDB file.
pub const PDB: &str = "pdb";

#[derive(Debug, Default)]
pub struct Symbols {
    /// Structures and unions, by the name used in `CType::Record`.
    pub records: BTreeMap<String, Record>,
    /// Lists of named values, by the name used in `CType::Listed`.
    pub lists: BTreeMap<String, NamedValues>,
    pub functions: BTreeMap<u64, FunctionSymbols>,
    pub variables: BTreeMap<u64, Variable>,
    /// Names without a type: address, name, and whether it is a function.
    pub publics: Vec<(u64, String, bool)>,
    word: u8,
    base: u64,
}

/// The names that the source gives to some numbers.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NamedValues {
    /// Each value has the size of the type.
    pub values: Vec<(String, u64)>,
    /// Size of the type in bytes, and whether it is signed.
    pub number: (u8, bool),
    /// Each name is a bit, or several: a value can have more than one name.
    flags: bool,
}

impl NamedValues {
    /// Fewer bits than this can be the start of an ordinary list: 0, 1, 2.
    const FEWEST_BITS: usize = 3;

    pub fn new(values: Vec<(String, u64)>, number: (u8, bool)) -> NamedValues {
        let bits = values.iter().filter(|v| v.1.is_power_of_two()).fold(0, |all, v| all | v.1);
        let flags = bits.count_ones() as usize >= Self::FEWEST_BITS && values.iter().all(|v| v.1 & !bits == 0) && !values.iter().any(|v| v.1 == 3);
        Self::with(values, number, flags)
    }

    /// The same when it is known whether each name is a bit.
    pub fn with(values: Vec<(String, u64)>, number: (u8, bool), flags: bool) -> NamedValues {
        NamedValues { values, number, flags }
    }

    pub fn name(&self, value: u64) -> Option<&str> {
        self.values.iter().find(|v| v.1 == value).map(|v| v.0.as_str())
    }

    /// The names whose bits make this value.
    pub fn bits(&self, value: u64) -> Option<Vec<&str>> {
        if !self.flags || value == 0 {
            return None;
        }
        if let Some(name) = self.name(value) {
            return Some(vec![name]);
        }
        // The names of several bits come first, then the order of the list.
        let mut inside: Vec<(usize, &(String, u64))> = self.values.iter().enumerate().filter(|v| v.1 .1 != 0 && v.1 .1 & !value == 0).collect();
        inside.sort_by_key(|v| std::cmp::Reverse(v.1 .1.count_ones()));
        let mut left = value;
        inside.retain(|v| {
            let new = v.1 .1 & left == v.1 .1;
            if new {
                left &= !v.1 .1;
            }
            new
        });
        inside.sort_by_key(|v| v.0);
        (left == 0).then(|| inside.into_iter().map(|v| v.1 .0.as_str()).collect())
    }
}

/// Words that a list of a program can use, but not the C that shows it.
const TAKEN: &[&str] = &["true", "false", "TRUE", "FALSE", "NULL", "EOF", "bool", "stdin", "stdout", "stderr"];

#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub union: bool,
    pub size: u64,
    pub fields: Vec<Field>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    /// Empty for an unnamed structure whose fields belong to the outer one.
    pub name: String,
    pub offset: u64,
    pub t: CType,
    /// First bit and number of bits, counted from `offset`.
    pub bits: Option<(u8, u8)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Variable {
    pub name: String,
    pub t: CType,
}

#[derive(Debug, Clone, Default)]
pub struct FunctionSymbols {
    pub name: String,
    pub size: u64,
    pub result: Option<CType>,
    pub params: Vec<Variable>,
    /// The results, for the languages that can have several. Compilers leave out
    /// some: nothing here does not mean that there are none.
    pub outputs: Option<Vec<Variable>>,
    /// Parameters and results, one after the other, that are parts of one value.
    pub groups: Groups,
    pub variadic: bool,
    /// Variables kept on the stack.
    pub locals: Vec<Local>,
    /// Variables that change places, and where each one is.
    pub moving: Vec<Moving>,
    pub places: Vec<Place>,
    /// The compiler changed how the function receives its parameters.
    pub changed: bool,
}

/// A variable that is not always at the same place.
#[derive(Debug, Clone)]
pub struct Moving {
    pub name: String,
    pub t: CType,
    /// It belongs to a function copied inside this one, itself copied inside
    /// another one, and so on.
    pub inner: u8,
}

/// Where a variable is, from an instruction to the one before `end`.
#[derive(Debug, Clone)]
pub struct Place {
    /// Position in the list of the variables.
    pub variable: usize,
    pub at: Spot,
    pub start: u64,
    pub end: u64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Spot {
    /// General registers from 0, then vector registers from 32, with the numbers
    /// that the processor uses.
    Register(u8),
    Frame(FrameBase, i64),
}

/// A name that says nothing outside of the function it comes from: the object of
/// a method, or what a library names for itself.
fn own_name(name: &str) -> bool {
    matches!(name, "this" | "self") || name.starts_with("__")
}

/// First vector register of the list of places.
pub const VECTOR: u8 = 32;

/// Values that take several parameters or results.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Groups {
    pub params: Vec<Group>,
    pub results: Vec<Group>,
}

/// A text or a list, as an address and one or two numbers.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub first: usize,
    pub count: usize,
    pub t: CType,
}

#[derive(Debug, Clone)]
pub struct Local {
    pub name: String,
    pub t: CType,
    pub base: FrameBase,
    pub offset: i64,
}

/// A structure that the headers of a library declare.
#[derive(Debug, Clone, Copy)]
pub struct LibraryType {
    pub header: &'static str,
    /// Name to use instead, when programs never look inside it.
    pub hidden: Option<&'static str>,
    /// The name that everybody uses for it, such as `RECT` for `struct tagRECT`.
    pub usual: Option<&'static str>,
}

/// What the position of a local variable is counted from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameBase {
    /// The stack pointer before the call.
    Caller,
    /// The place of the return address, or the stack pointer once the function
    /// has aligned it.
    Aligned,
    /// The frame pointer, once the function has set it.
    FramePointer,
    /// The stack pointer, once the function has reserved its memory.
    StackPointer,
}

/// The names of the parts of a text (its address and its length) or of a list
/// (which also has its capacity).
pub fn whole(records: &BTreeMap<String, Record>, t: &CType) -> Option<Vec<String>> {
    let CType::Record(name) = t else { return None };
    let fields = &records.get(name).filter(|r| !r.union)?.fields;
    let number = |f: &Field| matches!(f.t, CType::Int(4 | 8, _));
    let bytes = |f: &Field| matches!(&f.t, CType::Pointer(t) if matches!(**t, CType::Char | CType::Int(1, _)));
    let is_whole = match &fields[..] {
        [text, length] => bytes(text) && number(length) && length.name.starts_with("len"),
        [array, length, capacity] => {
            matches!(array.t, CType::Pointer(_)) && number(length) && number(capacity) && length.name.starts_with("len") && capacity.name.starts_with("cap")
        }
        _ => false,
    };
    is_whole.then(|| fields.iter().map(|f| f.name.clone()).collect())
}

/// Adds the texts and the lists inside a value whose first part is `first`.
/// Returns the number of parts of the value.
fn groups(records: &BTreeMap<String, Record>, t: &CType, first: usize, out: &mut Vec<Group>) -> usize {
    if let Some(count) = whole(records, t).map(|w| w.len()) {
        out.push(Group { first, count, t: t.clone() });
        return count;
    }
    match t {
        CType::Record(name) => records.get(name).map_or(0, |r| r.fields.iter().fold(0, |n, f| n + groups(records, &f.t, first + n, out))),
        CType::Array(t, 1) => groups(records, t, first, out),
        CType::Array(..) => 0,
        _ => 1,
    }
}

/// More parts than this do not fit in registers.
const MOST_PARTS: usize = 64;

/// Adds the parts of a value. `false` when they cannot be told.
fn parts(records: &BTreeMap<String, Record>, v: &Variable, depth: usize, out: &mut Vec<Variable>) -> bool {
    if depth > 8 || out.len() > MOST_PARTS {
        return false;
    }
    match &v.t {
        CType::Record(name) => {
            let Some(r) = records.get(name).filter(|r| !r.union) else { return false };
            r.fields.iter().enumerate().all(|(n, f)| {
                // The first part has the name of the whole: it is often the address
                // of what matters.
                let name = if n == 0 || v.name.is_empty() { v.name.clone() } else { format!("{}_{}", v.name, f.name) };
                f.bits.is_none() && parts(records, &Variable { name, t: f.t.clone() }, depth + 1, out)
            })
        }
        CType::Array(_, 0) => true,
        CType::Array(t, 1) => parts(records, &Variable { name: v.name.clone(), t: (**t).clone() }, depth + 1, out),
        CType::Array(..) => false,
        CType::Void => false,
        _ => {
            out.push(v.clone());
            true
        }
    }
}

impl Symbols {
    /// None, for a system whose addresses have this size.
    pub fn for_words_of(word: u8) -> Symbols {
        Symbols { word, ..Symbols::default() }
    }

    /// Reads what the file itself contains.
    pub fn load(image: &Image) -> Symbols {
        let mut out = Symbols { word: image.abi.word(), base: image.base, ..Symbols::default() };
        if image.debug.contains_key(".debug_info") {
            dwarf::load(image, &mut out);
        }
        if let Some(bytes) = image.debug.get(PDB) {
            pdb::load(image, bytes, &mut out);
        }
        out.tell_apart();
        out
    }

    /// Gives each named value a name that nothing else has in the program.
    fn tell_apart(&mut self) {
        let mut count: HashMap<String, usize> = HashMap::new();
        let functions = self.functions.values().map(|f| &f.name);
        let others = functions.chain(self.variables.values().map(|v| &v.name)).chain(self.publics.iter().map(|p| &p.1)).chain(self.records.keys());
        for name in others.chain(self.lists.values().flat_map(|l| &l.values).map(|v| &v.0)) {
            *count.entry(name.clone()).or_default() += 1;
        }
        for (list, values) in &mut self.lists {
            let list = list.trim_start_matches("enum ");
            for (name, _) in &mut values.values {
                if count[name] > 1 || TAKEN.contains(&name.as_str()) {
                    *name = format!("{list}_{name}");
                }
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.functions.is_empty() && self.variables.is_empty() && self.records.is_empty()
    }

    /// Cuts parameters and results into the parts that machine code handles, for
    /// functions that receive each part of a structure on its own.
    pub fn split(&mut self, received: &BTreeMap<u64, Vec<Received>>) {
        for (addr, f) in &mut self.functions {
            let parts = |list: &[Variable]| {
                let mut out = Vec::new();
                let whole = list.iter().all(|v| parts(&self.records, v, 0, &mut out));
                whole.then_some(out)
            };
            let grouped = |list: &[Variable]| {
                let mut out = Vec::new();
                list.iter().filter(|v| parts(std::slice::from_ref(v)).is_some()).fold(0, |n, v| n + groups(&self.records, &v.t, n, &mut out));
                out
            };
            f.groups.params.extend(grouped(&f.params));
            f.groups.results.extend(grouped(f.outputs.as_deref().unwrap_or_default()));
            // Results that cannot be cut, such as arrays, stay on the stack.
            f.outputs = Some(f.outputs.iter().flatten().filter_map(|v| parts(std::slice::from_ref(v))).flatten().collect());
            f.result = f.outputs.as_ref().map(|o| o.first().map_or(CType::Void, |v| v.t.clone()));
            let known = parts(&f.params).filter(|p| received.get(addr).is_some_and(|r| r.len() == p.len()));
            if known.is_none() && !f.params.is_empty() {
                f.groups.params.clear();
            }
            f.params = known.unwrap_or_default();
        }
    }

    /// Replaces the names of structures that a language already names.
    pub fn rename(&mut self, library: &dyn Fn(&str) -> Option<LibraryType>) {
        fn walk(t: &mut CType, library: &dyn Fn(&str) -> Option<LibraryType>) {
            match t {
                CType::Record(n) | CType::Named(n) => {
                    match library(n) {
                        Some(LibraryType { hidden: Some(name), .. }) => *t = CType::Named(name.to_string()),
                        Some(LibraryType { usual: Some(name), .. }) => *t = CType::Record(name.to_string()),
                        _ => {}
                    }
                }
                CType::Pointer(t) | CType::Array(t, _) => walk(t, library),
                _ => {}
            }
        }
        let usual = |n: &String| library(n).and_then(|l| l.usual).map(|u| (n.clone(), u.to_string()));
        let known: Vec<(String, String)> = self.records.keys().filter_map(usual).collect();
        for (name, usual) in known {
            if let Some(record) = self.records.remove(&name) {
                self.records.insert(usual, record);
            }
        }
        let mut each = |t: &mut CType| walk(t, library);
        self.records.values_mut().flat_map(|r| &mut r.fields).for_each(|f| each(&mut f.t));
        self.variables.values_mut().for_each(|v| each(&mut v.t));
        for f in self.functions.values_mut() {
            f.result.iter_mut().for_each(&mut each);
            f.params.iter_mut().for_each(|p| each(&mut p.t));
            f.locals.iter_mut().for_each(|l| each(&mut l.t));
            f.moving.iter_mut().for_each(|m| each(&mut m.t));
        }
    }

    /// Size of a type in bytes, zero when its content is not known.
    pub fn size(&self, t: &CType) -> u64 {
        match t {
            CType::Record(name) => self.records.get(name).map_or(0, |r| r.size),
            CType::Array(t, n) => self.size(t).saturating_mul(*n),
            CType::Named(n) if n == "long double" => if self.word == 8 { 16 } else { 12 },
            t => t.size(self.word).into(),
        }
    }
}

/// What to look for inside a structure or array.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// Whatever starts there: the outermost structure, array or value.
    Address,
    /// A value of this size, floating point or not.
    Value(u8, bool),
    /// Bits of the memory there: the first one and their number.
    Bits(u8, u8),
}

/// How to reach one part of a structure or array from its start.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Field(String),
    /// A constant, and terms of the address with what multiplies each.
    Index(u64, Vec<(usize, u64)>),
}

impl Symbols {
    /// Whether a structure ends with an array without a length.
    pub fn is_open(&self, t: &CType) -> bool {
        let CType::Record(name) = t else { return false };
        let last = self.records.get(name).and_then(|r| r.fields.last());
        last.is_some_and(|f| matches!(f.t, CType::Array(_, 0)))
    }

    /// The way to a part at some distance from the start of `t`. `terms` are the
    /// factors of the variable parts of that distance.
    pub fn path(&self, t: &CType, offset: u64, terms: &[u64], part: Part) -> Option<(Vec<Step>, CType)> {
        let terms: Vec<(usize, u64)> = terms.iter().copied().enumerate().collect();
        let mut steps = Vec::new();
        let t = self.walk(t, offset, &terms, part, &mut steps, (0, true))?;
        steps.reverse();
        Some((steps, t))
    }

    fn walk(
        &self,
        t: &CType,
        offset: u64,
        terms: &[(usize, u64)],
        part: Part,
        steps: &mut Vec<Step>,
        (depth, named): (usize, bool),
    ) -> Option<CType> {
        if depth > 20 {
            return None;
        }
        if part == Part::Address && offset == 0 && terms.is_empty() && depth > 0 {
            // An unnamed structure has no address of its own in the source.
            let unnamed = matches!(t, CType::Record(_)) && !named;
            if !unnamed {
                return Some(t.clone());
            }
        }
        match t {
            CType::Record(name) => {
                let record = self.records.get(name)?;
                if let (Part::Bits(first, count), true) = (part, terms.is_empty()) {
                    let start = offset * 8 + u64::from(first);
                    let same = |f: &&Field| f.bits.is_some_and(|b| f.offset * 8 + u64::from(b.0) == start && b.1 == count);
                    if let Some(f) = record.fields.iter().find(same) {
                        steps.push(Step::Field(f.name.clone()));
                        return Some(f.t.clone());
                    }
                }
                record.fields.iter().filter(|f| f.bits.is_none() && f.offset <= offset).find_map(|f| {
                    let size = self.size(&f.t);
                    // The last array of a structure can be longer than declared.
                    let open = matches!(f.t, CType::Array(_, 0 | 1)) && f.offset + size >= record.size.saturating_sub(7);
                    if offset - f.offset >= size && !open {
                        return None;
                    }
                    let t = self.walk(&f.t, offset - f.offset, terms, part, steps, (depth + 1, !f.name.is_empty()))?;
                    if !f.name.is_empty() {
                        steps.push(Step::Field(f.name.clone()));
                    }
                    Some(t)
                })
            }
            CType::Array(element, _) => {
                let size = self.size(element).max(1);
                let (own, inner): (Vec<(usize, u64)>, Vec<(usize, u64)>) = terms.iter().partition(|t| t.1 as i64 % size as i64 == 0);
                if own.iter().any(|t| t.1 as i64 <= 0) {
                    return None;
                }
                let t = self.walk(element, offset % size, &inner, part, steps, (depth + 1, true))?;
                steps.push(Step::Index(offset / size, own.into_iter().map(|t| (t.0, t.1 / size)).collect()));
                Some(t)
            }
            t => {
                let Part::Value(size, float) = part else { return None };
                let fits = offset == 0 && terms.is_empty() && t.size(self.word) == size && t.is_float() == float;
                fits.then(|| t.clone())
            }
        }
    }

    /// Alignment that compilers give to a type, at most `most`.
    pub fn alignment(&self, t: &CType, most: u64) -> u64 {
        self.align(t, most, 0)
    }

    fn align(&self, t: &CType, most: u64, depth: usize) -> u64 {
        match t {
            _ if depth > 20 => 1,
            CType::Record(name) => {
                let fields = self.records.get(name).map_or(&[][..], |r| &r.fields);
                fields.iter().map(|f| self.align(&f.t, most, depth + 1)).max().unwrap_or(1)
            }
            CType::Array(t, _) => self.align(t, most, depth + 1),
            CType::Named(_) => if self.word == 8 { 16 } else { 4 },
            t => u64::from(t.size(self.word)).clamp(1, most),
        }
    }
}

/// Reads one value after another. A read past the end gives `None`.
struct Cursor<'a> {
    r: Reader<'a>,
    at: u64,
}

impl<'a> Cursor<'a> {
    fn uint(&mut self, size: u64) -> Option<u64> {
        let v = self.r.uint(self.at, size).ok()?;
        self.at += size;
        Some(v)
    }

    fn bytes(&mut self, size: u64) -> Option<&'a [u8]> {
        let v = self.r.bytes(self.at, size).ok()?;
        self.at += size;
        Some(v)
    }

    fn uleb(&mut self) -> Option<u64> {
        let mut v = 0u64;
        for shift in (0..70).step_by(7) {
            let b = self.uint(1)?;
            v |= (b & 0x7f).checked_shl(shift).unwrap_or(0);
            if b & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    }

    fn sleb(&mut self) -> Option<i64> {
        let mut v = 0u64;
        for shift in (0..70).step_by(7) {
            let b = self.uint(1)?;
            v |= (b & 0x7f).checked_shl(shift).unwrap_or(0);
            if b & 0x80 == 0 {
                let used = shift + 7;
                return Some(if b & 0x40 != 0 && used < 64 { (v | u64::MAX << used) as i64 } else { v as i64 });
            }
        }
        None
    }

    fn text(&mut self) -> Option<&'a [u8]> {
        let rest = self.r.0.get(self.at as usize..)?;
        let end = rest.iter().position(|&b| b == 0)?;
        self.at += end as u64 + 1;
        Some(&rest[..end])
    }
}

/// Gives each structure a name of its own.
#[derive(Default)]
struct Names {
    /// Structures by name, with a summary that tells different ones apart.
    known: HashMap<String, Vec<u64>>,
}

impl Names {
    /// A type whose values have names. Without a name of its own, or any value,
    /// it is a number.
    fn listed(&mut self, name: Option<&str>, typedef: bool, mut values: Vec<(String, u64)>, (size, signed): (u8, bool), lists: &mut BTreeMap<String, NamedValues>) -> CType {
        // Those of the system have names that nobody else can use.
        let reserved = |n: &str| n.starts_with("__") || n.starts_with('_') && n[1..].starts_with(|c: char| c.is_ascii_uppercase());
        if values.is_empty() || values.iter().any(|v| reserved(&v.0)) {
            return CType::Int(size, signed);
        }
        values.iter_mut().for_each(|v| v.1 &= u64::MAX >> (64 - 8 * u32::from(size.clamp(1, 8))));
        let mut summary = DefaultHasher::new();
        (&values, size).hash(&mut summary);
        // C has no such type for another size than `int`.
        let kind = if typedef || size != 4 { "" } else { "enum " };
        let (key, new) = self.key(format!("{kind}{}", crate::model::identifier(name.unwrap_or("unnamed"))), summary.finish());
        if new {
            lists.insert(key.clone(), NamedValues::new(values, (size, signed)));
        }
        CType::Listed(key, size, signed)
    }

    /// The key for a structure, and whether it was not seen before.
    fn key(&mut self, name: String, summary: u64) -> (String, bool) {
        let same = self.known.entry(name.clone()).or_default();
        let (i, new) = match same.iter().position(|s| *s == summary) {
            Some(i) => (i, false),
            None => {
                same.push(summary);
                (same.len() - 1, true)
            }
        };
        (if i == 0 { name } else { format!("{name}_{}", i + 1) }, new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_cut_into_their_parts() {
        let number = CType::Int(8, true);
        let field = |name: &str, offset, t: &CType| Field { name: name.into(), offset, t: t.clone(), bits: None };
        let slice = Record { union: false, size: 24, fields: vec![field("array", 0, &number.clone().pointer()), field("len", 8, &number), field("cap", 16, &number)] };
        let received = |count| BTreeMap::from([(1, vec![Received { place: crate::image::Held::General(0), size: 8 }; count])]);
        let split = |count| {
            let list = |name: &str| Variable { name: name.into(), t: CType::Record("list".into()) };
            let f = FunctionSymbols { params: vec![list("items")], outputs: Some(vec![Variable { name: "sum".into(), t: number.clone() }, list("rest")]), ..FunctionSymbols::default() };
            let mut s = Symbols { records: BTreeMap::from([("list".into(), slice.clone())]), functions: BTreeMap::from([(1, f)]), ..Symbols::default() };
            s.split(&received(count));
            s.functions.remove(&1).unwrap()
        };
        let names = |list: &[Variable]| list.iter().map(|v| v.name.clone()).collect::<Vec<_>>().join(" ");
        let f = split(3);
        assert_eq!(names(&f.params), "items items_len items_cap");
        assert_eq!(names(&f.outputs.unwrap()), "sum rest rest_len rest_cap");
        assert_eq!(f.result, Some(number.clone()));
        // The code receives something else.
        assert!(split(2).params.is_empty());
    }
}
