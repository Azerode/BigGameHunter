//! Library functions called through a pointer the compiler loaded earlier.
//!
//! Windows programs call the libraries through a table of pointers. Code that
//! calls the same function several times keeps its pointer in a register, or in
//! the stack when registers run out. This follows those copies.

use super::Context;
use super::ir::VECTOR;
use super::signature::clobbered;
use super::stackargs;
use crate::arm64::{self, Address, Addresses, Op};
use crate::model::Function;
use crate::x64::*;
use std::collections::BTreeMap;

/// Distance that keeps the addresses of a realigned stack apart from the others.
const REALIGNED: i64 = 1 << 32;

/// What is known at one point of the code. Stack positions are relative to the
/// stack pointer at entry.
#[derive(Clone, PartialEq)]
struct State<'a> {
    imports: [Option<&'a str>; 32],
    stack: [Option<i64>; 32],
    slots: BTreeMap<i64, &'a str>,
    /// Addresses in the registers of ARM64 code.
    addresses: Addresses,
    /// Size of an address.
    word: i64,
}

impl<'a> State<'a> {
    fn position(&self, m: &Mem) -> Option<i64> {
        let base = m.base.filter(|_| m.index.is_none() && m.segment.is_none())?;
        Some(self.stack[usize::from(base) & 31]? + m.disp)
    }

    fn import(&self, cx: &'a Context, o: &Operand, word: u8) -> Option<&'a str> {
        match o {
            Operand::Mem(m) if m.rip => cx.program.import_at(m.disp as u64),
            Operand::Mem(m) => self.slots.get(&self.position(m)?).copied(),
            Operand::Reg(r) if r.class == RegClass::Gp && r.size == word => self.imports[usize::from(r.num) & 31],
            _ => None,
        }
    }

    fn set(&mut self, r: u8, import: Option<&'a str>, stack: Option<i64>) {
        self.imports[usize::from(r) & 31] = import;
        self.stack[usize::from(r) & 31] = stack;
    }

    fn store(&mut self, at: i64, size: u8, import: Option<&'a str>) {
        let touched: Vec<i64> = self.slots.range(at + 1 - self.word..at + i64::from(size.max(1))).map(|s| *s.0).collect();
        touched.iter().for_each(|k| {
            self.slots.remove(k);
        });
        if let Some(name) = import {
            self.slots.insert(at, name);
        }
    }

    fn move_stack(&mut self, by: i64) {
        self.stack[usize::from(RSP)] = self.stack[usize::from(RSP)].map(|p| p + by);
    }

    /// Keeps what both states agree on. Returns whether something was lost.
    fn meet(&mut self, other: &State<'a>) -> bool {
        let before = self.clone();
        for r in 0..32 {
            self.imports[r] = self.imports[r].filter(|_| self.imports[r] == other.imports[r]);
            self.stack[r] = self.stack[r].filter(|_| self.stack[r] == other.stack[r]);
        }
        self.slots.retain(|k, v| other.slots.get(k) == Some(v));
        for r in 0..arm64::LAST {
            self.addresses.set(r, self.addresses.get(r).filter(|_| self.addresses.get(r) == other.addresses.get(r)));
        }
        *self != before
    }

    /// Same as `step` for ARM64, where `call` is the only common instruction.
    fn step_arm64(&mut self, cx: &'a Context, i: &Insn) {
        let op = arm64::decode(i.word, i.addr);
        let position = |s: &Self, address: Address| match address {
            Address::Offset { n, by } | Address::Before { n, by } => Some(s.stack[usize::from(arm64::location(n))]? + by),
            Address::After { n, .. } => s.stack[usize::from(arm64::location(n))],
            _ => None,
        };
        let mut import = None;
        let mut stack = None;
        let mut target = None;
        match op {
            Op::Access(a) => {
                let at = position(self, a.address);
                if a.load && !a.vector && a.size == 8 {
                    let from_table = self.addresses.place(a.address).and_then(|p| cx.program.import_at(p));
                    import = from_table.or_else(|| self.slots.get(&at?).copied());
                    target = Some(a.t);
                    if let Some(second) = a.second {
                        self.set(arm64::location(second), at.and_then(|at| self.slots.get(&(at + 8)).copied()), None);
                    }
                } else if a.load && !a.vector {
                    target = Some(a.t);
                } else if let Some(at) = at.filter(|_| !a.load) {
                    for (t, by) in [Some(a.t), a.second].into_iter().flatten().zip([0, i64::from(a.size)]) {
                        let kept = if a.vector { None } else { self.imports[usize::from(arm64::location(t))] };
                        self.store(at + by, a.size, kept.filter(|_| t != arm64::LAST && a.size == 8));
                    }
                }
                if let Address::Before { n, by } | Address::After { n, by } = a.address {
                    let base = arm64::location(n);
                    self.set(base, None, self.stack[usize::from(base)].map(|p| p + by));
                }
            }
            Op::AddSub { sub, flags: false, size: 8, d, n, b: arm64::Source::Imm(v) } => {
                let by = if sub { -(v as i64) } else { v as i64 };
                let to = self.stack[usize::from(arm64::location(n))].map(|p| p + by);
                self.set(arm64::location(d), None, to);
            }
            Op::Logic { op: arm64::Logic::Or, not: false, size: 8, d, n: arm64::LAST, b: arm64::Source::Shifted { m, by: 0, .. }, .. }
                if m != arm64::LAST =>
            {
                let from = usize::from(arm64::location(m));
                (import, stack, target) = (self.imports[from], self.stack[from], Some(d));
            }
            _ => arm64::written(&op).into_iter().for_each(|r| self.set(arm64::location(r), None, None)),
        }
        if let Some(t) = target.filter(|t| *t != arm64::LAST) {
            self.set(arm64::location(t), import, stack);
        }
        self.addresses.step(&op, &|_| None);
    }

    fn step(&mut self, cx: &'a Context, source: &Function, i: &Insn, word: u8) {
        if i.word != 0 && i.name != "call" {
            return self.step_arm64(cx, i);
        }
        let bytes = i64::from(word);
        match (i.name, &i.operands[..]) {
            ("cmp" | "test" | "nop" | "endbr32" | "endbr64" | "j" | "jmp" | "ret", _) => {}
            ("call", operands) => {
                let import = operands.first().and_then(|o| self.import(cx, o, word));
                let import = import.or_else(|| cx.program.functions.get(&i.target()?)?.forwards.as_deref());
                self.move_stack(stackargs::cleanup(cx, source, i, i.target(), import).removed);
                for r in clobbered(cx.program.image.abi).into_iter().filter(|&r| r < VECTOR) {
                    self.set(r as u8, None, None);
                    self.addresses.set(arm64::location(r as u8), None);
                }
            }
            ("push", [o]) => {
                let import = self.import(cx, o, word);
                self.move_stack(-bytes);
                if let Some(at) = self.stack[usize::from(RSP)] {
                    self.store(at, word, import);
                }
            }
            ("pop", [o]) => {
                let import = self.stack[usize::from(RSP)].and_then(|at| self.slots.get(&at).copied());
                self.move_stack(bytes);
                if let Operand::Reg(r) = o {
                    self.set(r.num, import, None);
                }
            }
            ("leave", _) => {
                let frame = self.stack[usize::from(RBP)].map(|p| p + bytes);
                self.set(RSP, None, frame);
                self.set(RBP, None, None);
            }
            ("mov", [Operand::Reg(to), from]) if to.class == RegClass::Gp && to.size == word => {
                let import = self.import(cx, from, word);
                let stack = match from {
                    Operand::Reg(r) if r.class == RegClass::Gp => self.stack[usize::from(r.num) & 31],
                    _ => None,
                };
                self.set(to.num, import, stack);
            }
            // Padding.
            ("lea", [Operand::Reg(to), Operand::Mem(m)]) if m.base == Some(to.num) && m.index.is_none() && m.disp == 0 => {}
            ("lea", [Operand::Reg(to), Operand::Mem(m)]) if to.size == word => self.set(to.num, None, self.position(m)),
            ("add", [Operand::Reg(to), Operand::Imm(n)]) if to.class == RegClass::Gp && to.size == word => {
                self.set(to.num, None, self.stack[usize::from(to.num) & 31].map(|p| p + n));
            }
            ("sub", [Operand::Reg(to), Operand::Imm(n)]) if to.class == RegClass::Gp && to.size == word => {
                self.set(to.num, None, self.stack[usize::from(to.num) & 31].map(|p| p - n));
            }
            ("and", [Operand::Reg(to), Operand::Imm(_)]) if to.num == RSP && to.class == RegClass::Gp => {
                self.set(RSP, None, Some(-REALIGNED));
            }
            (name, operands) => {
                let import = operands.get(1).filter(|_| name == "mov").and_then(|o| self.import(cx, o, word));
                for (n, o) in operands.iter().enumerate() {
                    match o {
                        Operand::Mem(m) if n == 0 => {
                            if let Some(at) = self.position(m) {
                                self.store(at, m.size, import);
                            }
                        }
                        Operand::Reg(r) if r.class != RegClass::Gp => {}
                        Operand::Reg(r) if n == 0 || matches!(name, "xchg" | "xadd") => self.set(r.num, None, None),
                        _ => {}
                    }
                }
                // Instructions that write registers they do not name.
                let implicit: &[u8] = match name {
                    "mul" | "imul" | "div" | "idiv" | "cdq" | "cwd" | "cqo" | "cdqe" | "cwde" | "cbw" | "cmpxchg" => &[RAX, RDX],
                    "cpuid" | "rdtsc" | "rdtscp" | "xgetbv" | "cmpxchg8b" | "cmpxchg16b" => &[RAX, RCX, RDX, 3],
                    "stos" | "scas" | "ins" => &[RCX, RDI],
                    "lods" | "outs" => &[RAX, RCX, RSI],
                    "movs" | "cmps" => &[RCX, RSI, RDI],
                    _ => &[],
                };
                implicit.iter().for_each(|&r| self.set(r, None, None));
            }
        }
    }
}

/// Imports reached by calls and jumps through a pointer, by instruction address.
pub fn through_pointers(cx: &Context, source: &Function) -> BTreeMap<u64, String> {
    let word = cx.program.image.abi.word();
    let mut out = BTreeMap::new();
    let indirect = |i: &Insn| match (i.name, i.operands.first()) {
        ("call" | "jmp", Some(Operand::Reg(_))) => true,
        ("call" | "jmp", Some(Operand::Mem(m))) => !m.rip,
        _ => false,
    };
    let loads = |i: &Insn| matches!((i.name, &i.operands[..]), ("mov", [Operand::Reg(_), Operand::Mem(m)]) if m.rip && cx.program.import_at(m.disp as u64).is_some());
    if !source.instructions().any(indirect) || !source.instructions().any(|i| i.word != 0 || loads(i)) {
        return out;
    }
    let mut entry = State { imports: [None; 32], stack: [None; 32], slots: BTreeMap::new(), addresses: Addresses::default(), word: i64::from(word) };
    entry.stack[usize::from(RSP)] = Some(0);
    let mut before: BTreeMap<u64, State> = BTreeMap::new();
    let mut queue = vec![(source.addr, entry)];
    // States only lose facts, so this ends. The limit is for damaged programs.
    let mut budget = 64 * source.code.len() + 1000;
    while let Some((start, state)) = queue.pop() {
        let mut state = match before.get_mut(&start) {
            None => {
                before.insert(start, state.clone());
                state
            }
            Some(known) => {
                if !known.meet(&state) {
                    continue;
                }
                known.clone()
            }
        };
        let mut at = start;
        while let Some(i) = source.code.get(&at) {
            budget = budget.saturating_sub(1);
            if budget == 0 {
                return BTreeMap::new();
            }
            if indirect(i) {
                match i.operands.first().and_then(|o| state.import(cx, o, word)) {
                    Some(name) => drop(out.insert(at, name.to_string())),
                    None => drop(out.remove(&at)),
                }
            }
            state.step(cx, source, i, word);
            if let Some(table) = source.switches.get(&at) {
                queue.extend(table.targets.iter().map(|&t| (t, state.clone())));
            }
            if matches!(i.name, "j" | "jmp") {
                queue.extend(i.target().map(|t| (t, state.clone())));
            }
            if i.stops() {
                break;
            }
            at = i.end();
            if source.leaders.contains(&at) {
                queue.push((at, state));
                break;
            }
        }
    }
    out
}
