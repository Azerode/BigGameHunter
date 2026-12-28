//! What the methods of the traits of `core::fmt` receive and return: `{}` and
//! `{:?}` lead to them in every program.

use super::code::Function;
use super::names;
use crate::arm64::{self, Address, Op};
use crate::ctype::CType;
use crate::image::{Abi, Image, Types};
use crate::machine::{Insn, Operand};
use crate::symbols::{Field, FunctionSymbols, Group, Groups, Record, Variable};
use std::collections::{BTreeMap, BTreeSet};

/// The structure that the methods write to.
const FORMATTER: &str = "core_fmt_Formatter";

/// The table of the methods of what is behind it.
const WRITE: &str = "fmt_Write_methods";

/// Functions that are enough to know where the parts of the structure are.
const ENOUGH: usize = 200;

/// Register of the second parameter.
fn second(abi: Abi) -> Option<u8> {
    match abi {
        Abi::SysV => Some(6),
        Abi::Win64 => Some(2),
        Abi::Arm64 | Abi::WinArm64 => Some(1),
        _ => None,
    }
}

/// The words that an instruction reads through a register.
fn read_through(i: &Insn, register: u8, word: u8) -> Vec<i64> {
    if i.word != 0 {
        return match arm64::decode(i.word, i.addr) {
            Op::Access(a) if a.load && !a.vector && a.size == word => match a.address {
                Address::Offset { n, by } if n == register => [Some(by), a.second.map(|_| by + i64::from(word))].into_iter().flatten().collect(),
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
    }
    let through = i.operands.iter().filter_map(|o| match o {
        Operand::Mem(m) if m.base == Some(register) && m.index.is_none() && m.size == word => Some(m.disp),
        _ => None,
    });
    through.collect()
}

/// Whether an instruction puts something else in a register.
fn replaces(i: &Insn, register: u8) -> bool {
    if i.word != 0 {
        return arm64::written(&arm64::decode(i.word, i.addr)).contains(&register);
    }
    matches!(i.operands.first(), Some(Operand::Reg(r)) if r.num == register) && !matches!(i.name, "push" | "cmp" | "test")
}

/// Where the structure has the address of what is behind it, then the one of its
/// methods. This depends on the version of the library.
fn place(image: &Image, functions: &[&Function]) -> Option<u64> {
    let (word, register) = (image.abi.word(), second(image.abi)?);
    let mut votes: BTreeMap<i64, usize> = BTreeMap::new();
    for f in functions.iter().take(ENOUGH) {
        let mut read: BTreeSet<i64> = BTreeSet::new();
        let mut at = f.start;
        while let Some(i) = image.instruction(at).filter(|_| at < f.end) {
            read.extend(read_through(&i, register, word));
            if i.name == "call" || i.stops() || replaces(&i, register) {
                break;
            }
            at = i.end();
        }
        for k in read.iter().filter(|k| **k >= 0 && read.contains(&(*k + i64::from(word)))) {
            *votes.entry(*k).or_default() += 1;
        }
    }
    votes.into_iter().max_by_key(|v| v.1).map(|v| v.0 as u64)
}

/// Adds the types of the methods whose name tells what they are.
pub fn describe(image: &Image, all: &[Function], named: &BTreeMap<u64, Option<String>>, types: &mut Types) {
    let methods: Vec<(&Function, &str, bool)> = all.iter().filter_map(|f| {
        let full = named.get(&f.start)?.as_deref()?;
        let (of, method) = names::trait_of(full)?;
        let of = of.strip_prefix("core::fmt::")?;
        Some((f, method, of == "Write"))
    }).collect();
    let shows: Vec<&Function> = methods.iter().filter(|m| !m.2 && m.1 == "fmt").map(|m| m.0).collect();
    let formatter = place(image, &shows).map(|at| {
        types.records.insert(FORMATTER.into(), structure(at, image.abi.word().into(), types.records.contains_key(WRITE)));
        CType::Record(FORMATTER.into()).pointer()
    });
    let variable = |name: &str, t: CType| Variable { name: name.into(), t };
    let length = CType::Int(image.abi.word(), false);
    for (f, method, writes) in methods {
        let more = match (method, writes) {
            ("fmt", false) => match &formatter {
                Some(t) => vec![variable("f", t.clone())],
                None => continue,
            },
            ("write_str", true) => vec![variable("text", CType::Char.pointer()), variable("length", length.clone())],
            ("write_char", true) => vec![variable("c", CType::Int(4, false))],
            _ => continue,
        };
        // The code tells more about the value itself.
        let params = std::iter::once(variable("self", CType::Void)).chain(more).collect();
        types.functions.insert(f.start, FunctionSymbols { params, result: Some(CType::Truth(1)), ..FunctionSymbols::default() });
    }
}

/// Adds the type of the functions that only give a text to a method of a table,
/// as the one of the library for `f.write_str("...")`. Nothing in their code
/// shows the text: it is already in its place. `receivers` are given a text.
pub fn describe_forwards(image: &Image, all: &[Function], receivers: &BTreeSet<u64>, types: &mut Types) {
    let variable = |name: &str, t: CType| Variable { name: name.into(), t };
    for f in all.iter().filter(|f| receivers.contains(&f.start) && !types.functions.contains_key(&f.start)).collect::<Vec<_>>() {
        if !forwards_text(image, f) {
            continue;
        }
        let length = CType::Int(image.abi.word(), false);
        let params = vec![variable("self", CType::Void), variable("text", CType::Char.pointer()), variable("length", length)];
        let whole = types.text.iter().map(|t| Group { first: 1, count: 2, t: t.clone() }).collect();
        let groups = Groups { params: whole, ..Groups::default() };
        types.functions.insert(f.start, FunctionSymbols { params, result: Some(CType::Truth(1)), groups, ..FunctionSymbols::default() });
    }
}

/// Whether a function goes to an address that it reads, and leaves its second and
/// third parameters as they are.
fn forwards_text(image: &Image, f: &Function) -> bool {
    /// Instructions of the longest one.
    const MOST: usize = 8;
    let text: [u8; 2] = match image.abi {
        Abi::SysV => [6, 2],
        Abi::Win64 => [2, 8],
        Abi::Arm64 | Abi::WinArm64 => [1, 2],
        _ => return false,
    };
    let mut at = f.start;
    for _ in 0..MOST {
        let Some(i) = image.instruction(at).filter(|_| at < f.end) else { return false };
        if matches!(i.name, "jmp" | "br") {
            return i.target().is_none();
        }
        if i.stops() || i.name == "call" || text.iter().any(|r| replaces(&i, *r)) {
            return false;
        }
        at = i.end();
    }
    false
}

fn structure(at: u64, word: u64, table: bool) -> Record {
    let methods = if table { CType::Record(WRITE.into()) } else { CType::Void };
    let field = |name: &str, offset: u64, t: CType| Field { name: name.into(), offset, t: t.pointer(), bits: None };
    Record { union: false, size: at + 2 * word, fields: vec![field("out", at, CType::Void), field("methods", at + word, methods)] }
}
