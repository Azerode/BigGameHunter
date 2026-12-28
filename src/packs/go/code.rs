//! What the code itself shows: the tests that the compiler adds, the registers
//! of the parameters, and the limits of the constant texts.

use super::table::Entry;
use crate::arm64::{self, Addresses, Op, Source};
use crate::image::{Arch, Held, Image, Received};
use crate::x64::{decode, Insn, Operand, RegClass, RSP};
use std::collections::{BTreeMap, BTreeSet};

/// Instructions at the start of a function where it can test its stack.
const START: usize = 14;

/// Instructions that can save the parameters before the stack grows.
const SAVES: usize = 45;

/// Instructions between a test of the garbage collector and what it asks for.
const BARRIER: usize = 24;

/// Longest constant text to look for.
const LONGEST: u64 = 1 << 20;

pub struct Code<'a> {
    pub image: &'a Image,
    /// Registers of the parameters, in order.
    pub general: &'a [usize],
    pub floats: usize,
}

/// What a function of the runtime is for the compiler.
#[derive(Clone, Copy, PartialEq)]
pub enum Helper {
    /// Makes the stack larger, then starts the function again.
    Stack,
    /// Tells the garbage collector which addresses change.
    Barrier,
    /// Prepares a call for the end of the function. It comes back a second time,
    /// with another result, after an error that the function stops.
    Defer,
}

/// What one function shows.
#[derive(Default)]
pub struct Shown {
    /// Jumps that the source does not have, and whether to follow them.
    pub decided: Vec<(u64, bool)>,
    /// The registers of the parameters, when the function saves them, by the
    /// distance from the first argument to where it does.
    pub saved: Option<BTreeMap<u64, Received>>,
    /// Reads a vector register before anything else writes it: it is a parameter.
    pub vectors: bool,
}

/// Addresses and numbers that the code and the data have, to find texts.
#[derive(Default)]
pub struct Constants {
    starts: BTreeSet<u64>,
    /// Lengths that are near each address.
    near: BTreeMap<u64, BTreeSet<u64>>,
    /// Those that go with the length 1 in the register that comes after.
    letters: BTreeSet<u64>,
    /// Everything that the code and the data use, in data that changes too.
    used: BTreeSet<u64>,
}

impl Constants {
    pub fn into_starts(self) -> BTreeSet<u64> {
        self.used
    }
}

impl Code<'_> {
    fn decode(&self, at: u64) -> Option<Insn> {
        if self.image.arch == Arch::Arm64 {
            return arm64::instruction(self.image.read_uint(at, 4)? as u32, at);
        }
        decode(self.image.bytes_at(at), at, self.image.arch == Arch::X64)
    }

    pub(super) fn instructions(&self, start: u64, end: u64) -> Vec<Insn> {
        let mut out = Vec::new();
        let mut at = start;
        while at < end {
            let Some(i) = self.decode(at) else { break };
            at = i.end();
            out.push(i);
        }
        out
    }

    /// Reads a whole function. `helpers` are functions of the runtime.
    pub fn look(&self, f: &Entry, helpers: &BTreeMap<u64, Helper>, constants: &mut Constants) -> Shown {
        let code = self.instructions(f.start, f.end);
        let mut out = Shown { vectors: self.receives_vectors(&code), ..Shown::default() };
        for (n, i) in code.iter().enumerate().filter(|(_, i)| i.name == "j") {
            let Some(target) = i.target().filter(|t| (f.start..f.end).contains(t)) else { continue };
            if n < START && self.reaches(target, SAVES, helpers) == Some(Helper::Stack) {
                out.decided.push((i.addr, false));
                out.saved = out.saved.or_else(|| Some(self.saved(target)));
                continue;
            }
            if n < START && self.corrects(target, i.end()) || self.comes_back(&code[..n], helpers) {
                out.decided.push((i.addr, false));
                continue;
            }
            let ways = [target, i.end()].map(|a| self.reaches(a, BARRIER, helpers) == Some(Helper::Barrier));
            if ways[0] != ways[1] && self.tests_zero(&code[..=n]) {
                out.decided.push((i.addr, ways[1]));
            }
        }
        self.collect(&code, constants);
        out
    }

    /// Whether the code at a place only corrects what the runtime knows of an
    /// error: functions that the compiler makes start with it. It has a test and
    /// a jump that both go on where the first jump did not.
    fn corrects(&self, from: u64, next: u64) -> bool {
        const LONGEST: usize = 8;
        let mut tested = false;
        let mut at = from;
        for _ in 0..LONGEST {
            let Some(i) = self.decode(at) else { return false };
            match i.name {
                "j" if i.target() == Some(next) && !tested => tested = true,
                "jmp" => return tested && i.target() == Some(next),
                "j" | "call" | "ret" => return false,
                _ => {}
            }
            at = i.end();
        }
        false
    }

    /// Whether a jump comes after a test of what `defer` gives.
    fn comes_back(&self, before: &[Insn], helpers: &BTreeMap<u64, Helper>) -> bool {
        let call = before.iter().rev().find(|i| !matches!(i.name, "test" | "cmp" | "nop")).filter(|i| i.name == "call");
        let target = call.and_then(Insn::target);
        target.and_then(|t| helpers.get(&t)) == Some(&Helper::Defer)
    }

    /// Whether a jump comes just after a comparison of a value in memory with zero.
    fn tests_zero(&self, code: &[Insn]) -> bool {
        let Some((jump, before)) = code.split_last() else { return false };
        if matches!(arm64::decode(jump.word, jump.addr), Op::JumpZero { .. }) && jump.word != 0 {
            return true;
        }
        // Loads can come between the two.
        let moves = before.iter().rev().take_while(|i| i.name.starts_with("mov") || matches!(i.name, "lea" | "nop")).count();
        match &before[..before.len() - moves] {
            [rest @ .., i] if i.name == "test" => {
                let moves = rest.iter().rev().take_while(|i| i.name.starts_with("mov") || matches!(i.name, "lea" | "nop"));
                moves.into_iter().find(|l| l.operands.first() == i.operands.first()).is_some_and(|l| l.name == "mov")
            }
            [.., i] => i.name == "cmp" && matches!(i.operands[..], [Operand::Mem(_), Operand::Imm(0)]),
            [] => false,
        }
    }

    /// The first helper that the code calls from a place, before any jump.
    fn reaches(&self, from: u64, most: usize, helpers: &BTreeMap<u64, Helper>) -> Option<Helper> {
        let mut at = from;
        for _ in 0..most {
            let i = self.decode(at)?;
            if i.name == "call" {
                return helpers.get(&i.target()?).copied();
            }
            if i.stops() || i.name == "j" {
                return None;
            }
            at = i.end();
        }
        None
    }

    /// The parameters that a function saves before its stack grows. Each one has
    /// its place above the address where to return.
    fn saved(&self, from: u64) -> BTreeMap<u64, Received> {
        let word = i64::from(self.image.abi.word());
        let mut found: BTreeMap<u64, Received> = BTreeMap::new();
        let mut at = from;
        for _ in 0..SAVES {
            let Some(i) = self.decode(at).filter(|i| i.name != "call") else { break };
            at = i.end();
            for (register, vector, place, size) in self.stores(&i) {
                let held = if vector {
                    Some(Held::Float(register)).filter(|_| register < self.floats)
                } else {
                    let own = usize::from(if i.word != 0 { arm64::location(register as u8) } else { register as u8 });
                    self.general.iter().position(|r| *r == own).map(Held::General)
                };
                if let Some(held) = held.filter(|_| place >= word) {
                    found.insert((place - word) as u64, Received { place: held, size });
                }
            }
        }
        found
    }

    /// Registers that an instruction puts on the stack: number, whether it is a
    /// vector register, place and size.
    fn stores(&self, i: &Insn) -> Vec<(usize, bool, i64, u8)> {
        if i.word != 0 {
            let Op::Access(a) = arm64::decode(i.word, i.addr) else { return Vec::new() };
            let arm64::Address::Offset { n: arm64::LAST, by } = a.address else { return Vec::new() };
            if a.load {
                return Vec::new();
            }
            let first = (usize::from(a.t), a.vector, by, a.size);
            let second = a.second.map(|t| (usize::from(t), a.vector, by + i64::from(a.size), a.size));
            return std::iter::once(first).chain(second).collect();
        }
        match i.operands[..] {
            [Operand::Mem(m), Operand::Reg(r)] if i.name.starts_with("mov") && m.base == Some(RSP) && m.index.is_none() => {
                vec![(r.num.into(), r.class == RegClass::Vector, m.disp, m.size)]
            }
            _ => Vec::new(),
        }
    }

    fn receives_vectors(&self, code: &[Insn]) -> bool {
        let mut written: BTreeSet<usize> = BTreeSet::new();
        code.iter().any(|i| {
            if i.word != 0 {
                return match arm64::decode(i.word, i.addr) {
                    Op::Access(a) if a.vector => {
                        let registers = [Some(a.t), a.second].into_iter().flatten().map(usize::from);
                        if a.load {
                            written.extend(registers);
                            return false;
                        }
                        registers.into_iter().any(|r| !written.contains(&r))
                    }
                    op => i.name == "op" && format!("{op:?}").starts_with("Float"),
                };
            }
            // The last one is always zero, and only clears memory.
            let vector = |o: &Operand| if let Operand::Reg(r) = o { Some(usize::from(r.num)).filter(|n| r.class == RegClass::Vector && *n < self.floats) } else { None };
            let own = i.operands.first().and_then(vector).filter(|_| i.name.starts_with("mov"));
            let reads = i.operands.iter().skip(own.is_some().into()).filter_map(vector).any(|r| !written.contains(&r));
            written.extend(own);
            reads
        })
    }

    /// Whether an address can be the one of a constant.
    fn is_constant(&self, a: u64) -> bool {
        self.image.section_at(a).is_some_and(|s| !s.write && !s.exec)
    }

    fn is_data(&self, a: u64) -> bool {
        self.image.section_at(a).is_some_and(|s| !s.exec)
    }

    /// Notes the addresses that the code uses, with the numbers around them.
    fn collect(&self, code: &[Insn], constants: &mut Constants) {
        /// Instructions to look at before and after the address.
        const BEFORE: usize = 4;
        const AFTER: usize = 8;
        let mut known = Addresses::default();
        let mut addresses: Vec<(usize, u64)> = Vec::new();
        let mut numbers: Vec<(usize, u64)> = Vec::new();
        // The last address in a register for parameters: the register that comes
        // after, and the address.
        let mut last: Option<(usize, u64)> = None;
        let after = |r: usize| self.general.iter().position(|g| *g == r).and_then(|n| self.general.get(n + 1).copied());
        for (n, i) in code.iter().enumerate() {
            if i.word != 0 {
                let op = arm64::decode(i.word, i.addr);
                if let Some((r, a)) = known.step(&op, &|_| None).filter(|_| !matches!(op, Op::Address { page: true, .. })) {
                    addresses.push((n, a));
                    last = after(arm64::location(r).into()).map(|r| (r, a));
                }
                match op {
                    Op::Move { d, value, .. } => {
                        numbers.push((n, value));
                        constants.letters.extend(last.filter(|l| value == 1 && l.0 == usize::from(arm64::location(d))).map(|l| l.1));
                    }
                    Op::AddSub { flags: true, b: Source::Imm(v), .. } | Op::Logic { b: Source::Imm(v), .. } => numbers.push((n, v)),
                    _ => {}
                }
                continue;
            }
            match i.operands[..] {
                [Operand::Reg(r), Operand::Mem(m)] if i.name == "lea" => last = after(r.num.into()).map(|r| (r, m.disp as u64)),
                [Operand::Reg(r), Operand::Imm(1)] => constants.letters.extend(last.filter(|l| l.0 == usize::from(r.num)).map(|l| l.1)),
                _ => {}
            }
            for o in &i.operands {
                match o {
                    Operand::Imm(v) => {
                        numbers.push((n, *v as u64));
                        addresses.extend(Some((n, *v as u64 & 0xffff_ffff)).filter(|_| self.image.arch == Arch::X86));
                    }
                    Operand::Mem(m) if i.name == "lea" && m.base.is_none() && m.index.is_none() => addresses.push((n, m.disp as u64)),
                    Operand::Mem(m) if m.base.is_none() && self.is_data(m.disp as u64) => _ = constants.used.insert(m.disp as u64),
                    _ => {}
                }
            }
        }
        numbers.retain(|(_, v)| (1..LONGEST).contains(v));
        constants.used.extend(addresses.iter().map(|a| a.1).filter(|a| self.is_data(*a)));
        for (n, a) in addresses.into_iter().filter(|(_, a)| self.is_constant(*a)) {
            constants.starts.insert(a);
            let around = numbers.iter().skip_while(|(m, _)| m + BEFORE < n).take_while(|(m, _)| *m <= n + AFTER);
            constants.near.entry(a).or_default().extend(around.map(|(_, v)| *v));
        }
    }

    /// Notes the texts that the data has: an address, then a length.
    pub fn collect_data(&self, constants: &mut Constants) {
        let word = usize::from(self.image.abi.word());
        for s in self.image.sections.iter().filter(|s| !s.exec) {
            let value = |b: &[u8]| b.iter().rev().fold(0, |v, b| v << 8 | u64::from(*b));
            let mut words = s.data.chunks_exact(word).map(value).peekable();
            while let Some(a) = words.next() {
                if self.is_data(a) {
                    constants.used.insert(a);
                }
                if self.is_constant(a) {
                    constants.starts.insert(a);
                    let length = words.peek().copied().filter(|n| (1..LONGEST).contains(n));
                    constants.near.entry(a).or_default().extend(length);
                }
            }
        }
    }

    /// Length of each constant text. The linker puts them together from the
    /// shortest to the longest, so each one ends where the next one starts.
    pub fn texts(&self, constants: &Constants, first: Option<u64>) -> BTreeMap<u64, u64> {
        let end = |a: u64| self.image.section_at(a).map_or(a, |s| s.addr + s.data.len() as u64);
        let readable = |a: u64, n: u64| {
            let bytes = self.image.bytes_at(a).get(..n as usize);
            bytes.is_some_and(|b| std::str::from_utf8(b).is_ok_and(|t| !t.contains('\0')))
        };
        // Those whose length is also in the code or in the data.
        let next = |a: u64| constants.starts.range(a + 1..).next().copied();
        let sure = |a: &u64| {
            let length = next(*a)?.checked_sub(*a)?;
            constants.near.get(a)?.contains(&length).then_some((*a, length))
        };
        let from = first.unwrap_or(0);
        let mut out: BTreeMap<u64, u64> = BTreeMap::new();
        let mut longest = 0;
        for (a, n) in constants.starts.range(from..).filter_map(sure).filter(|(a, n)| readable(*a, *n)) {
            let near = out.last_key_value().is_none_or(|(b, m)| a - (b + m) < 4 * LONGEST);
            // Other constants come after the longest text.
            if n < longest || !near {
                if out.len() > 20 {
                    break;
                }
                out.clear();
            }
            longest = n;
            out.insert(a, n);
        }
        // Those between two others end there too.
        let limits = out.first_key_value().map(|f| *f.0).zip(out.last_key_value().map(|(a, n)| a + n));
        if let Some((start, stop)) = limits {
            for a in constants.starts.range(from.max(start.min(first.unwrap_or(start)))..stop) {
                let length = next(*a).unwrap_or(stop).min(stop).min(end(*a)) - a;
                if readable(*a, length) {
                    out.entry(*a).or_insert(length);
                }
            }
            // The last one, the longest, has nothing after it.
            if let Some(n) = constants.near.get(&stop).and_then(|near| near.iter().copied().filter(|n| *n >= longest && readable(stop, *n)).min()) {
                out.insert(stop, n);
            }
        }
        // Texts of one letter can be numbers of the runtime.
        for a in constants.letters.iter().filter(|a| self.is_constant(**a) && self.image.bytes_at(**a).first().is_some_and(|b| matches!(b, b' '..=b'~' | b'\n' | b'\t'))) {
            out.entry(*a).or_insert(1);
        }
        out
    }
}
