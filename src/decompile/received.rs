//! Names of the parameters of a function that receives or gives structures. The
//! processor sees their parts: several registers, or places of the stack, for
//! one parameter of the source.

use super::ir::VECTOR;
use super::signature::{int_registers, Param, Place};
use crate::ctype::CType;
use crate::image::{Abi, Format, Image};
use crate::symbols::{FunctionSymbols, Symbols};
use std::collections::BTreeMap;

/// A field that is a number or an address, at the end of the path to it.
struct Leaf {
    at: u64,
    float: Option<u8>,
    name: String,
}

/// More fields than this are not received in registers, nor one by one.
const MOST: usize = 32;

/// The names, in the order of `params`, when a structure is among them or in the
/// result. They are empty where the symbols do not tell.
pub fn names(symbols: &Symbols, image: &Image, f: &FunctionSymbols, params: &[Param]) -> Option<Vec<String>> {
    let is_record = |t: &CType| matches!(t, CType::Record(_));
    if image.abi.own().is_some() || !f.params.iter().any(|p| is_record(&p.t)) && !f.result.as_ref().is_some_and(is_record) {
        return None;
    }
    let received: Vec<&Param> = params.iter().filter(|p| !matches!(p.place, Place::Result(_))).collect();
    let places = Places::of(symbols, image, f).map_or(BTreeMap::new(), |p| p.names);
    if received.iter().all(|p| places.contains_key(&p.place)) {
        return Some(params.iter().map(|p| places.get(&p.place).cloned().unwrap_or_default()).collect());
    }
    // Objects of some languages are received by their address.
    let one_by_one = received.len() == f.params.len();
    Some((0..params.len()).map(|i| f.params.get(i).filter(|_| one_by_one).map_or(String::new(), |p| p.name.clone())).collect())
}

/// Where the convention of the processor puts each part.
struct Places<'a> {
    symbols: &'a Symbols,
    abi: Abi,
    ints: usize,
    floats: usize,
    slots: usize,
    names: BTreeMap<Place, String>,
}

impl Places<'_> {
    fn of<'a>(symbols: &'a Symbols, image: &Image, f: &FunctionSymbols) -> Option<Places<'a>> {
        let abi = image.abi;
        let mut out = Places { symbols, abi, ints: 0, floats: 0, slots: 0, names: BTreeMap::new() };
        if let Some(t @ CType::Record(_)) = &f.result {
            let size = symbols.size(t);
            let in_memory = match abi {
                Abi::SysV => size > 16,
                Abi::X86 if image.format == Format::Elf => true,
                Abi::X86 | Abi::Win64 => !matches!(size, 1 | 2 | 4 | 8),
                _ => false,
            };
            if in_memory {
                out.one("result".to_string(), false);
            }
        }
        for p in &f.params {
            out.receive(&p.name, &p.t)?;
        }
        Some(out)
    }

    /// One number or address.
    fn one(&mut self, name: String, float: bool) {
        // On Windows, both kinds of registers count together.
        if self.abi == Abi::Win64 {
            self.ints = self.ints.max(self.floats);
            self.floats = self.ints;
        }
        let used = if float { &mut self.floats } else { &mut self.ints };
        let most = if float { if self.abi == Abi::Win64 { 4 } else { 8 } } else { int_registers(self.abi).len() };
        let place = if self.abi == Abi::X86 || *used >= most {
            self.slots += 1;
            let before = if self.abi == Abi::Win64 { 4 } else { 0 };
            Place::Stack(before + self.slots - 1)
        } else {
            *used += 1;
            Place::Register(if float { VECTOR + *used - 1 } else { int_registers(self.abi)[*used - 1] })
        };
        self.names.insert(place, name);
    }

    fn receive(&mut self, name: &str, t: &CType) -> Option<()> {
        let size = self.symbols.size(t);
        let word = u64::from(self.abi.word());
        if size == 0 || matches!(t, CType::Float(s) if *s > 8) {
            return None;
        }
        if !matches!(t, CType::Record(_)) {
            if self.abi == Abi::X86 && size > word {
                self.names.insert(Place::Stack(self.slots), name.to_string());
                self.slots += (size / word) as usize;
            } else {
                self.one(name.to_string(), matches!(t, CType::Float(_)));
            }
            return Some(());
        }
        let mut leaves = Vec::new();
        self.leaves(t, 0, name, &mut leaves);
        match self.abi {
            Abi::X86 => self.on_stack(name, size, &leaves),
            Abi::Win64 => self.one(name.to_string(), false),
            Abi::SysV if size > 16 => self.on_stack(name, size, &leaves),
            Abi::SysV => {
                let parts: Vec<(String, bool)> = (0..size.div_ceil(8)).map(|n| part(name, &leaves, n * 8, 8, size)).collect();
                let floats = parts.iter().filter(|p| p.1).count();
                if self.floats + floats > 8 || self.ints + parts.len() - floats > int_registers(self.abi).len() {
                    self.on_stack(name, size, &leaves);
                } else {
                    parts.into_iter().for_each(|(n, float)| self.one(n, float));
                }
            }
            _ => {
                let kind = leaves.first().and_then(|l| l.float);
                let alike = kind.is_some() && leaves.len() <= 4 && leaves.iter().all(|l| l.float == kind);
                if alike && self.floats + leaves.len() <= 8 {
                    leaves.into_iter().for_each(|l| self.one(l.name, true));
                } else if size > 16 {
                    self.one(name.to_string(), false);
                } else {
                    (0..size.div_ceil(8)).for_each(|n| self.one(part(name, &leaves, n * 8, 8, size).0, false));
                }
            }
        }
        Some(())
    }

    fn on_stack(&mut self, name: &str, size: u64, leaves: &[Leaf]) {
        let word = u64::from(self.abi.word());
        for n in 0..size.div_ceil(word) {
            self.names.insert(Place::Stack(self.slots), part(name, leaves, n * word, word, size).0);
            self.slots += 1;
        }
    }

    fn leaves(&self, t: &CType, at: u64, name: &str, out: &mut Vec<Leaf>) {
        let CType::Record(record) = t else {
            let float = if let CType::Float(s) = t { Some(*s) } else { None };
            out.push(Leaf { at, float, name: name.to_string() });
            return;
        };
        for f in self.symbols.records.get(record).iter().flat_map(|r| &r.fields) {
            if out.len() >= MOST {
                return;
            }
            let inside = if f.name.is_empty() || name.is_empty() { format!("{name}{}", f.name) } else { format!("{name}_{}", f.name) };
            self.leaves(&f.t, at + f.offset, &inside, out);
        }
    }
}

/// The name of a part of a structure, and whether it only has floating point
/// numbers.
fn part(name: &str, leaves: &[Leaf], at: u64, word: u64, size: u64) -> (String, bool) {
    let inside: Vec<&Leaf> = leaves.iter().filter(|l| (at..at + word).contains(&l.at)).collect();
    let float = !inside.is_empty() && inside.iter().all(|l| l.float.is_some());
    let text = match inside[..] {
        _ if name.is_empty() => String::new(),
        [one] => one.name.clone(),
        _ if size <= word => name.to_string(),
        _ => format!("{name}_part{}", at / word + 1),
    };
    (text, float)
}
