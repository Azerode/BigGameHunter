//! Names and types that a compiler wrote for debuggers, in one form for every
//! format. Like the program, they are untrusted: damaged tables give fewer
//! names, never a failure.

mod dwarf;
mod inflate;

pub use inflate::zlib;

use crate::ctype::CType;
use crate::image::Image;
use std::collections::{BTreeMap, HashMap};

#[derive(Debug, Default)]
pub struct Symbols {
    /// Structures and unions, by the name used in `CType::Record`.
    pub records: BTreeMap<String, Record>,
    pub functions: BTreeMap<u64, FunctionSymbols>,
    pub variables: BTreeMap<u64, Variable>,
    word: u8,
}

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
    pub variadic: bool,
    /// Variables kept on the stack.
    pub locals: Vec<Local>,
    /// The compiler changed how the function receives its parameters.
    pub changed: bool,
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
}

/// What the position of a local variable is counted from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameBase {
    /// The stack pointer before the call.
    Caller,
    /// The frame pointer, once the function has set it.
    FramePointer,
    /// The stack pointer, once the function has reserved its memory.
    StackPointer,
}

impl Symbols {
    /// Reads what the file itself contains.
    pub fn load(image: &Image) -> Symbols {
        let mut out = Symbols { word: image.abi.word(), ..Symbols::default() };
        if image.debug.contains_key(".debug_info") {
            dwarf::load(image, &mut out);
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.functions.is_empty() && self.variables.is_empty()
    }

    /// Replaces the names of structures that a language already names.
    pub fn rename(&mut self, library: &dyn Fn(&str) -> Option<LibraryType>) {
        fn walk(t: &mut CType, library: &dyn Fn(&str) -> Option<LibraryType>) {
            match t {
                CType::Record(n) | CType::Named(n) => {
                    if let Some(LibraryType { hidden: Some(name), .. }) = library(n) {
                        *t = CType::Named(name.to_string());
                    }
                }
                CType::Pointer(t) | CType::Array(t, _) => walk(t, library),
                _ => {}
            }
        }
        let mut each = |t: &mut CType| walk(t, library);
        self.records.values_mut().flat_map(|r| &mut r.fields).for_each(|f| each(&mut f.t));
        self.variables.values_mut().for_each(|v| each(&mut v.t));
        for f in self.functions.values_mut() {
            f.result.iter_mut().for_each(&mut each);
            f.params.iter_mut().for_each(|p| each(&mut p.t));
            f.locals.iter_mut().for_each(|l| each(&mut l.t));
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
        let t = self.walk(t, offset, &terms, part, &mut steps, 0)?;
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
        depth: usize,
    ) -> Option<CType> {
        if depth > 20 {
            return None;
        }
        if part == Part::Address && offset == 0 && terms.is_empty() && depth > 0 {
            return Some(t.clone());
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
                    let t = self.walk(&f.t, offset - f.offset, terms, part, steps, depth + 1)?;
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
                let t = self.walk(element, offset % size, &inner, part, steps, depth + 1)?;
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

/// Gives each structure a name of its own.
#[derive(Default)]
struct Names {
    /// Structures by name, with a summary that tells different ones apart.
    known: HashMap<String, Vec<u64>>,
}

impl Names {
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
