//! Loading of executable files into one common representation.
//!
//! Input files are untrusted: every read is bounds-checked and every count
//! taken from a file is limited by the size of the file itself.

mod elf;
pub mod frames;
mod pe;
pub mod resources;

pub(crate) use pe::undecorated;

use crate::ctype::CType;
use crate::machine::{Insn, Operand};
use crate::symbols::{Field, FunctionSymbols, Groups, Record, Variable};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadError(pub String);

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LoadError {}

pub(crate) fn err<T>(message: impl Into<String>) -> Result<T, LoadError> {
    Err(LoadError(message.into()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Pe,
    Elf,
}

impl Format {
    pub fn describe(self) -> &'static str {
        match self {
            Format::Pe => "Windows PE",
            Format::Elf => "Linux ELF",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arch {
    X86,
    X64,
    Arm64,
    Other(u16),
}

impl Arch {
    pub fn describe(self) -> String {
        match self {
            Arch::X86 => "x86".into(),
            Arch::X64 => "x64".into(),
            Arch::Arm64 => "ARM64".into(),
            Arch::Other(id) => format!("unknown (machine 0x{id:x})"),
        }
    }
}

/// How functions receive their parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Abi {
    SysV,
    Win64,
    /// 32-bit x86: parameters on the stack, on both systems.
    X86,
    /// ARM64 on Linux.
    Arm64,
    /// ARM64 on Windows.
    WinArm64,
    /// The one of a language, which its pack describes.
    Own(&'static Convention),
}

/// How the functions of a language call each other, when it is not like those of
/// the system. Registers are locations, see `decompile::ir`.
#[derive(Debug, PartialEq, Eq)]
pub struct Convention {
    pub arm64: bool,
    /// Registers of the parameters that are not floating point numbers, in
    /// order. The results use the same ones.
    pub general: &'static [usize],
    /// Number of vector registers for parameters, from the first one. The
    /// results use the same ones.
    pub floats: usize,
    /// Registers that calls leave alone.
    pub kept: &'static [usize],
    /// Registers that are always zero when a function starts.
    pub zeros: &'static [usize],
    /// Register that always leads to the data of the current thread.
    pub thread: usize,
    /// Register that leads to the variables of the function around it, for a
    /// function defined inside another one.
    pub outer: usize,
}

impl Abi {
    pub fn is_arm64(self) -> bool {
        matches!(self, Abi::Arm64 | Abi::WinArm64 | Abi::Own(Convention { arm64: true, .. }))
    }

    /// The convention of a language.
    pub fn own(self) -> Option<&'static Convention> {
        if let Abi::Own(c) = self { Some(c) } else { None }
    }

    /// Whether system calls and C types are those of 64-bit Windows.
    pub fn is_win64(self) -> bool {
        matches!(self, Abi::Win64 | Abi::WinArm64)
    }

    /// Size of an address and of a stack slot, in bytes.
    pub fn word(self) -> u8 {
        if self == Abi::X86 { 4 } else { 8 }
    }

    /// Size of the C type `long`, in bytes.
    pub fn long(self) -> u8 {
        if matches!(self, Abi::SysV | Abi::Arm64 | Abi::Own(_)) { 8 } else { 4 }
    }
}

#[derive(Debug, Clone)]
pub struct Section {
    pub name: String,
    pub addr: u64,
    /// Size in memory. Bytes past `data` are zero.
    pub size: u64,
    pub data: Vec<u8>,
    pub write: bool,
    pub exec: bool,
}

impl Section {
    pub fn contains(&self, addr: u64) -> bool {
        addr >= self.addr && addr - self.addr < self.size
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolKind {
    Function,
    Object,
}

#[derive(Debug, Clone)]
pub struct Symbol {
    pub name: String,
    pub addr: u64,
    pub size: u64,
    pub kind: SymbolKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Import {
    pub name: String,
    pub library: String,
}

/// A function that wants to know about exceptions.
#[derive(Debug, Clone)]
pub struct Protected {
    pub start: u64,
    pub end: u64,
    /// The function that decides what to do, or the place that has its address.
    pub handler: u64,
    /// What the compiler wrote for it.
    pub data: u64,
    /// The register that leads to the variables, and how far it is from their
    /// start, when it is not the one of the stack.
    pub frame: Option<(u8, u32)>,
}

#[derive(Debug, Clone)]
pub struct Image {
    pub format: Format,
    pub arch: Arch,
    pub abi: Abi,
    pub library: bool,
    /// Windows checks its calls through pointers, with Control Flow Guard.
    pub guarded: bool,
    pub entry: Option<u64>,
    pub base: u64,
    pub sections: Vec<Section>,
    pub symbols: Vec<Symbol>,
    /// Address of the pointer the loader fills in, and what it points to.
    pub imports: BTreeMap<u64, Import>,
    pub exports: Vec<Symbol>,
    pub libraries: Vec<String>,
    /// Function ranges (start, end) listed in the unwind tables.
    pub unwind: Vec<(u64, u64)>,
    /// Functions, or pieces of them, that wait for exceptions.
    pub protected: Vec<Protected>,
    /// Bytes of arguments that are on the stack from each address on, which an
    /// exception takes off.
    pub pushed: BTreeMap<u64, u32>,
    /// Ranges that the unwind tables describe as pieces of a function.
    pub pieces: Vec<(u64, u64)>,
    /// Value that position independent x86 code keeps in `ebx`.
    pub got: Option<u64>,
    /// Data that only the system writes, when it loads the program: the start and
    /// the end.
    pub settled: (u64, u64),
    /// Places where the system writes an address when it loads the program.
    pub pointers: BTreeSet<u64>,
    /// Symbols for debuggers, by section name.
    pub debug: BTreeMap<String, Vec<u8>>,
    /// Identifies this build, in the program and in its separate symbols.
    pub build: Vec<u8>,
    /// The tools that made the program.
    pub origin: crate::origin::Origin,
    /// Address of the header of a .NET program.
    pub dotnet: Option<u64>,
    /// Menus, dialogs and shortcuts.
    pub resources: resources::Resources,
    /// Constant texts of two bytes per character that the code uses, when only
    /// the language of the program tells where they are.
    pub texts: BTreeMap<u64, String>,
    /// The type libraries that the user gave with the program.
    pub types: Vec<crate::typelib::Library>,
    /// What the pack of the language found in the tables of the program.
    pub told: Told,
}

/// What the tables of some languages say about the code.
#[derive(Debug, Clone, Default)]
pub struct Told {
    /// The pack of its language that crashed on this program, which is then shown
    /// as plain C.
    pub abandoned: Option<&'static str>,
    /// Bytes of each constant text, for languages that do not end them with a
    /// zero. When there are some, the others are not texts.
    pub lengths: BTreeMap<u64, u64>,
    /// Texts that the program has in another form.
    pub written: BTreeMap<u64, String>,
    /// Functions that belong to a library, which is inside the program, with its
    /// name.
    pub included: BTreeMap<u64, &'static str>,
    /// Tests that the compiler added and that the source does not have: the
    /// address of each jump, and whether to follow it.
    pub decided: BTreeMap<u64, bool>,
    /// The register where a function finds the variables that it keeps, in
    /// programs that use the convention of the processor.
    pub outer: Option<usize>,
    /// The parameters that functions receive.
    pub received: BTreeMap<u64, Vec<Received>>,
    /// The first ones, when only the names of the functions tell them.
    pub named: BTreeMap<u64, Vec<Received>>,
    /// Parameters, one after the other, that are parts of the same value: the
    /// first one and their number.
    pub joined: BTreeMap<u64, Vec<(usize, usize)>>,
    /// The texts and the lists that functions of the included library receive and
    /// return, which take several parameters or results.
    pub groups: BTreeMap<u64, Groups>,
    /// The results of functions that leave them on the stack, after their
    /// parameters. When there are some, the functions that are not here have none.
    pub returned: BTreeMap<u64, Vec<Returned>>,
    /// The same for what the code reads after calls through a pointer, by the
    /// address of the call.
    pub given: BTreeMap<u64, Vec<Returned>>,
    /// Functions can return two numbers, in the first two registers for results
    /// of the processor.
    pub pairs: bool,
    /// Few functions do: only what a caller does with the second one shows it.
    pub rare_pairs: bool,
    /// Nothing but its code tells what the functions of the included library
    /// receive and return.
    pub silent_library: bool,
    /// Functions of the C library that are in the program, in a language that
    /// includes them.
    pub standard: BTreeSet<u64>,
    /// Where some functions keep the calls that they make before they return.
    pub postponed: BTreeMap<u64, Postponed>,
    /// Functions that the compiler added around a single call of the source.
    pub wrappers: BTreeSet<u64>,
    /// Functions that surely have no result.
    pub silent: BTreeSet<u64>,
    /// Places inside routines that clear or copy memory, by where the code
    /// calls them: the size depends on the place.
    pub blocks: BTreeMap<u64, Block>,
    /// The tables of the program have all its functions.
    pub complete: bool,
    /// Addresses that the code and the data use: something starts there.
    pub starts: BTreeSet<u64>,
    /// Data that only the library reads, such as descriptions of the types: the
    /// start and the end.
    pub internal: Vec<(u64, u64)>,
    /// The compiler clears every variable before the source sets it.
    pub clears: bool,
    /// The types that the program describes.
    pub types: Types,
    /// Functions of the runtime that receive the description of a type, and give
    /// something of this type.
    pub makers: BTreeMap<u64, Maker>,
    /// Where functions come from: a file and a line, for the reader.
    pub origins: BTreeMap<u64, String>,
}

/// Places of a frame, from the stack pointer at the start of the function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Postponed {
    /// The first call to make. The others follow.
    pub first: i64,
    /// A byte that says which ones the function asked for.
    pub marks: i64,
}

/// The types that the program describes, for languages that keep them.
#[derive(Debug, Clone, Default)]
pub struct Types {
    /// By the address of their description.
    pub described: BTreeMap<u64, CType>,
    /// What the values of a map are, by the address of the type of the map.
    pub elements: BTreeMap<u64, CType>,
    pub records: BTreeMap<String, Record>,
    pub functions: BTreeMap<u64, FunctionSymbols>,
    pub variables: BTreeMap<u64, Variable>,
    /// The structure of the tables of methods, when nothing says more about one.
    pub table: Option<String>,
    /// Structures for a text and for a list whose content is not known, in
    /// languages where they are an address followed by one or two numbers.
    pub text: Option<CType>,
    pub list: Option<CType>,
    /// What the first parameter leads to, for functions of the included library
    /// that take an object, and for some calls: by the address of either.
    pub receives: BTreeMap<u64, CType>,
    /// The objects of the included library that functions have, by where they are:
    /// at some distance from what a parameter leads to, by position, or on the
    /// stack from its top at the start of the function.
    pub kept: BTreeMap<u64, BTreeMap<(Option<u8>, i64), String>>,
    /// Functions that give back the memory whose address they receive first.
    pub frees: BTreeSet<u64>,
    /// Name for the variables of the structures of the included library.
    pub short: BTreeMap<String, &'static str>,
}

impl Types {
    /// Describes the structures of texts and lists.
    pub fn add_whole(&mut self, word: u8) {
        let number = || CType::Int(word, true);
        let mut add = |t: &Option<CType>, fields: Vec<(&str, CType)>| {
            let Some(CType::Record(name)) = t else { return };
            let size = fields.len() as u64 * u64::from(word);
            let fields = fields.into_iter().zip(0..).map(|((name, t), n)| Field { name: name.into(), offset: n * u64::from(word), t, bits: None }).collect();
            self.records.entry(name.clone()).or_insert(Record { union: false, size, fields });
        };
        add(&self.text, vec![("text", CType::Char.pointer()), ("length", number())]);
        add(&self.list, vec![("array", CType::Void.pointer()), ("length", number()), ("capacity", number())]);
    }
}

/// What a function makes from the description of a type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Maker {
    /// The argument with the address of the description.
    pub argument: usize,
    pub made: Made,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Made {
    /// A value of this type.
    Value,
    /// The address of one or more values of this type.
    Address,
    /// The address of a value inside a map of this type, which is the next
    /// argument.
    Element,
}

/// A parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Received {
    pub place: Held,
    /// In bytes.
    pub size: u8,
}

/// What a routine that clears or copies memory does from one place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Block {
    /// The register with the address where to write, and what to add to it.
    pub to: usize,
    pub by: i64,
    /// The register with the address of what to copy. Without it, the routine
    /// writes zeros.
    pub from: Option<usize>,
    pub size: u64,
}

/// A result on the stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Returned {
    /// Bytes after the first parameter.
    pub at: u16,
    pub size: u8,
    pub float: bool,
}

/// Where a parameter is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Held {
    General(usize),
    Float(usize),
    /// Position on the stack, counted in slots of one address after the return
    /// address.
    Stack(usize),
}

impl Image {
    /// The register where a function finds the variables that it keeps.
    pub fn outer(&self) -> Option<usize> {
        self.abi.own().map(|c| c.outer).or(self.told.outer)
    }

    /// Everything imported, once each: several places can have one address.
    pub fn imported(&self) -> Vec<&Import> {
        let mut seen = std::collections::HashSet::new();
        self.imports.values().filter(|i| seen.insert(*i)).collect()
    }

    pub fn load(bytes: &[u8]) -> Result<Image, LoadError> {
        let (mut image, notes) = if bytes.starts_with(b"\x7fELF") {
            elf::load(bytes)?
        } else if bytes.starts_with(b"MZ") {
            (pe::load(bytes)?, Vec::new())
        } else {
            return err("not a Windows PE or Linux ELF file");
        };
        image.origin = crate::origin::find(bytes, &image, &notes);
        Ok(image)
    }

    /// Takes the symbols from the separate file of this program.
    pub fn attach_symbols(&mut self, bytes: &[u8]) -> Result<(), LoadError> {
        let mismatch = || err("these symbols belong to another program, or to another version of it");
        if let Some(build) = crate::symbols::pdb_build(bytes) {
            if build != self.build {
                return mismatch();
            }
            self.debug = BTreeMap::from([(crate::symbols::PDB.to_string(), bytes.to_vec())]);
            return Ok(());
        }
        if let Some(build) = crate::dotnet::names::build(bytes) {
            if build != self.build {
                return mismatch();
            }
            self.debug = BTreeMap::from([(crate::dotnet::names::PORTABLE.to_string(), bytes.to_vec())]);
            return Ok(());
        }
        let other = Image::load(bytes)?;
        if self.build.is_empty() || other.build != self.build {
            return mismatch();
        }
        if other.debug.is_empty() && other.symbols.is_empty() {
            return err("this file contains no symbols");
        }
        self.debug = other.debug;
        // Without its own table, a program only knows what it exports.
        if other.symbols.len() > self.symbols.len() {
            self.symbols = other.symbols;
        }
        Ok(())
    }

    /// Whether the program always finds in memory what its file has there.
    pub fn is_kept(&self, a: u64) -> bool {
        let settled = || {
            // An empty place can be for an address of another file.
            let word = u64::from(self.abi.word());
            let place = a - a % word;
            let known = self.pointers.contains(&place) || self.read_uint(place, word).is_some_and(|v| v != 0);
            (self.settled.0..self.settled.1).contains(&a) && known && !self.imports.contains_key(&place)
        };
        self.section_at(a).is_some_and(|s| !s.write || settled())
    }

    /// Whether a value found at a place in memory looks like an address.
    pub fn is_address(&self, place: u64, value: u64) -> bool {
        (value >= 0x1000 || value != 0 && self.pointers.contains(&place)) && self.section_at(value).is_some()
    }

    pub fn section_at(&self, addr: u64) -> Option<&Section> {
        self.sections.iter().find(|s| s.contains(addr))
    }

    pub fn is_code(&self, addr: u64) -> bool {
        self.section_at(addr).is_some_and(|s| s.exec)
    }

    /// The register of a second result, in programs that can have one and that
    /// use the convention of the processor. On x86, two registers are already one
    /// number of 64 bits.
    pub fn second_result(&self) -> Option<usize> {
        match self.arch {
            _ if !self.told.pairs => None,
            Arch::X64 => Some(crate::x64::RDX.into()),
            Arch::Arm64 => Some(1),
            _ => None,
        }
    }

    /// The instruction at an address.
    pub fn instruction(&self, at: u64) -> Option<Insn> {
        if self.arch == Arch::Arm64 {
            let word = self.read_uint(at, 4).filter(|_| at % 4 == 0)?;
            return crate::arm64::instruction(word as u32, at);
        }
        let mut insn = crate::x64::decode(self.bytes_at(at), at, self.arch == Arch::X64)?;
        self.follow_table(&mut insn);
        Some(insn)
    }

    /// Some compilers reach the functions and the data of the program itself
    /// through the table for those of other files. The loader fills it once, so
    /// what it has is as good as a direct address.
    fn follow_table(&self, insn: &mut Insn) {
        let slot = match (insn.name, &insn.operands[..]) {
            ("call" | "jmp", [Operand::Mem(m)]) | ("mov", [Operand::Reg(_), Operand::Mem(m)]) if m.rip && m.size == 8 => m.disp as u64,
            _ => return,
        };
        let filled = self.pointers.contains(&slot) && !self.imports.contains_key(&slot);
        if !filled || self.section_at(slot).is_none_or(|s| s.name != ".got") {
            return;
        }
        let Some(value) = self.read_uint(slot, 8).filter(|v| self.section_at(*v).is_some()) else { return };
        match &mut insn.operands[..] {
            [Operand::Mem(_)] if self.is_code(value) => insn.operands = vec![Operand::Target(value)],
            [_, Operand::Mem(m)] => {
                insn.name = "lea";
                (m.disp, m.size) = (value as i64, 0);
            }
            _ => {}
        }
    }

    /// Bytes stored in the file from `addr` to the end of its section.
    pub fn bytes_at(&self, addr: u64) -> &[u8] {
        match self.section_at(addr) {
            Some(s) => s.data.get((addr - s.addr) as usize..).unwrap_or(&[]),
            None => &[],
        }
    }

    /// Reads a little-endian integer of up to 8 bytes, zero past the file data.
    pub fn read_uint(&self, addr: u64, size: u64) -> Option<u64> {
        let section = self.section_at(addr)?;
        let offset = addr - section.addr;
        if size > 8 || offset.checked_add(size)? > section.size {
            return None;
        }
        let mut value = 0u64;
        for i in 0..size {
            let byte = section.data.get((offset + i) as usize).copied().unwrap_or(0);
            value |= u64::from(byte) << (8 * i);
        }
        Some(value)
    }

    /// Returns the text at `addr` when it looks like a C string in constant data.
    pub fn c_string(&self, addr: u64) -> Option<String> {
        let section = self.section_at(addr)?;
        if section.write || section.exec {
            return None;
        }
        let bytes = self.bytes_at(addr);
        let end = bytes.iter().take(4096).position(|&b| b == 0)?;
        let text = std::str::from_utf8(&bytes[..end]).ok()?;
        // The list of all the blanks has two that are in no other text.
        let blanks = text.contains('\t') && text.contains('\n');
        let printable = |c: char| !c.is_control() || matches!(c, '\n' | '\r' | '\t' | '\x1b' | '\x07' | '\x08') || blanks && matches!(c, '\x0b' | '\x0c');
        text.chars().all(printable).then(|| text.to_string())
    }
}

/// Bounds-checked little-endian access to file bytes.
#[derive(Clone, Copy)]
pub(crate) struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn bytes(&self, offset: u64, len: u64) -> Result<&'a [u8], LoadError> {
        let start = usize::try_from(offset).ok();
        let end = offset.checked_add(len).and_then(|e| usize::try_from(e).ok());
        match (start, end) {
            (Some(s), Some(e)) if e <= self.0.len() => Ok(&self.0[s..e]),
            _ => err(format!("the file is truncated or damaged near offset 0x{offset:x}")),
        }
    }

    pub fn uint(&self, offset: u64, size: u64) -> Result<u64, LoadError> {
        let bytes = self.bytes(offset, size)?;
        Ok(bytes.iter().rev().fold(0, |v, &b| (v << 8) | u64::from(b)))
    }

    pub fn u16(&self, offset: u64) -> Result<u16, LoadError> {
        Ok(self.uint(offset, 2)? as u16)
    }

    pub fn u32(&self, offset: u64) -> Result<u32, LoadError> {
        Ok(self.uint(offset, 4)? as u32)
    }

    pub fn u64(&self, offset: u64) -> Result<u64, LoadError> {
        self.uint(offset, 8)
    }

    /// Reads a zero-terminated name, limited to 1024 bytes.
    pub fn name(&self, offset: u64) -> String {
        let start = usize::try_from(offset).unwrap_or(usize::MAX).min(self.0.len());
        let bytes = &self.0[start..];
        let end = bytes.iter().take(1024).position(|&b| b == 0).unwrap_or(0);
        String::from_utf8_lossy(&bytes[..end]).into_owned()
    }
}
