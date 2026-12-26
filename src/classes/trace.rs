//! Follows the object that a function receives: the tables of methods that the
//! function puts in it, and the functions that it gives it to.

use crate::arm64::{self, Address, Op, Source, LAST};
use crate::image::Abi;
use crate::machine::{Insn, Mem, Operand, RegClass};
use crate::model::{Function, Program};
use crate::x64::{RAX, RBP, RBX, RCX, RDI, RDX, RSI, RSP};
use std::collections::{BTreeMap, HashSet};

/// What a register can hold, among what matters here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Value {
    /// A parameter, by position, or a place at some distance from it. On x86, 0
    /// is `ecx`, 1 is the first one on the stack.
    Param(u8, i64),
    /// What a call returned, by the address of the call.
    Returned(u64, i64),
    /// A place on the stack, from its top at the start of the function.
    Stack(i64),
    Address(u64),
}

/// The function that a call leads to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Code(u64),
    Import(String),
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The address of a place without code, stored in an object.
    Stored { object: Value, address: u64 },
    /// A call, with its address and what can be its first argument.
    Call { at: u64, target: Target, first: Vec<Value> },
    /// The function ends, with this result.
    Return(Option<Value>),
}

#[derive(Clone, Default)]
struct State {
    general: [Option<Value>; 32],
    /// The first eight bytes of the vector registers.
    vector: [Option<Value>; 32],
    stack: BTreeMap<i64, Value>,
}

struct Tracer<'a> {
    program: &'a Program,
    word: u8,
    events: Vec<Event>,
}

/// What a function does, in the order of its blocks.
pub fn trace(program: &Program, f: &Function) -> Vec<Event> {
    /// Longer ones do not only create or destroy an object.
    const LONGEST: usize = 20_000;
    if f.code.len() > LONGEST {
        return Vec::new();
    }
    let mut t = Tracer { program, word: program.image.abi.word(), events: Vec::new() };
    let mut seen: HashSet<u64> = HashSet::new();
    let mut queue = vec![(f.addr, t.start())];
    // Each block is read once, with what the first way to reach it knows.
    while let Some((start, mut state)) = queue.pop() {
        let mut later = Vec::new();
        for (&at, insn) in f.code.range(start..) {
            if !seen.insert(at) {
                break;
            }
            if insn.name == "ret" {
                t.events.push(Event::Return(state.general[0]));
            }
            t.step(&mut state, insn);
            let inside = insn.target().filter(|t| insn.name != "call" && f.code.contains_key(t));
            later.extend(inside.map(|t| (t, state.clone())));
            if let Some(table) = f.switches.get(&at) {
                later.extend(table.targets.iter().map(|t| (*t, state.clone())));
            }
            if insn.name == "jmp" && inside.is_none() && !f.switches.contains_key(&at) {
                t.call(&mut state, insn);
            }
            if insn.stops() || !f.code.contains_key(&insn.end()) {
                break;
            }
        }
        queue.extend(later.into_iter().filter(|l| !seen.contains(&l.0)));
    }
    t.events
}

/// The function that another one leads to after it moved the object by some
/// bytes, and does nothing else.
pub fn adjusted(program: &Program, f: &Function) -> Option<(u64, i64)> {
    if f.code.len() > 5 || f.instructions().last()?.name != "jmp" {
        return None;
    }
    let target = f.instructions().last()?.target()?;
    match &trace(program, f)[..] {
        [Event::Call { target: Target::Code(t), first, .. }] if *t == target => first.iter().find_map(|v| match v {
            Value::Param(_, by) if *by != 0 => Some((target, *by)),
            _ => None,
        }),
        _ => None,
    }
}

impl Tracer<'_> {
    fn start(&self) -> State {
        let mut state = State::default();
        let first = match self.program.image.abi {
            Abi::SysV => RDI,
            Abi::Win64 | Abi::X86 => RCX,
            Abi::Arm64 | Abi::WinArm64 => 0,
        };
        state.general[usize::from(first)] = Some(Value::Param(0, 0));
        let top = if self.program.image.abi.is_arm64() { LAST } else { RSP };
        state.general[usize::from(top)] = Some(Value::Stack(0));
        if self.program.image.abi == Abi::X86 {
            state.stack.insert(4, Value::Param(1, 0));
        }
        state
    }

    fn step(&mut self, state: &mut State, insn: &Insn) {
        if self.program.image.abi.is_arm64() {
            self.step_arm64(state, insn)
        } else if insn.name == "call" {
            self.call(state, insn)
        } else {
            self.step_x86(state, insn)
        }
    }

    /// What is in memory.
    fn load(&self, state: &State, place: Value) -> Option<Value> {
        match place {
            Value::Stack(at) => state.stack.get(&at).copied(),
            // Tables of addresses that the program fills when it starts.
            Value::Address(a) => {
                let image = &self.program.image;
                let fixed = image.pointers.contains(&a) || image.section_at(a).is_some_and(|s| !s.write);
                let value = image.read_uint(a, self.word.into()).filter(|_| fixed && !image.imports.contains_key(&a))?;
                image.section_at(value).map(|_| Value::Address(value))
            }
            _ => None,
        }
    }

    fn store(&mut self, state: &mut State, place: Option<Value>, value: Option<Value>, size: u8) {
        let object = match place {
            Some(Value::Stack(at)) => {
                state.stack.retain(|k, _| *k + i64::from(self.word) <= at || *k >= at + i64::from(size.max(1)));
                if let Some(v) = value {
                    state.stack.insert(at, v);
                }
                return;
            }
            Some(object @ (Value::Param(..) | Value::Returned(..))) => object,
            _ => return,
        };
        if let Some(Value::Address(address)) = value.filter(|_| size >= self.word) {
            if !self.program.image.is_code(address) {
                self.events.push(Event::Stored { object, address });
            }
        }
    }

    fn call(&mut self, state: &mut State, insn: &Insn) {
        let p = self.program;
        let abi = p.image.abi;
        let target = match (insn.target(), insn.operands.first()) {
            (Some(t), _) => match p.functions.get(&t).and_then(|f| f.forwards.clone()) {
                Some(name) => Target::Import(name),
                None => Target::Code(t),
            },
            (_, Some(Operand::Mem(m))) if m.rip => p.image.imports.get(&(m.disp as u64)).map_or(Target::Unknown, |i| Target::Import(i.name.clone())),
            _ => Target::Unknown,
        };
        let first = match abi {
            Abi::X86 => {
                let mut top = state.general[usize::from(RSP)];
                if insn.name == "jmp" {
                    // The address where to return is still there.
                    top = top.map(|v| shifted(v, 4));
                }
                let pushed = top.and_then(|t| self.load(state, t));
                [state.general[usize::from(RCX)], pushed].into_iter().flatten().collect()
            }
            Abi::SysV => state.general[usize::from(RDI)].into_iter().collect(),
            Abi::Win64 => state.general[usize::from(RCX)].into_iter().collect(),
            Abi::Arm64 | Abi::WinArm64 => state.general[0].into_iter().collect(),
        };
        self.events.push(Event::Call { at: insn.addr, target, first });
        let lost: &[u8] = match abi {
            Abi::X86 => &[RAX, RCX, RDX],
            Abi::SysV => &[RAX, RCX, RDX, RSI, RDI, 8, 9, 10, 11],
            Abi::Win64 => &[RAX, RCX, RDX, 8, 9, 10, 11],
            Abi::Arm64 | Abi::WinArm64 => &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 30],
        };
        lost.iter().for_each(|r| state.general[usize::from(*r)] = None);
        state.vector = [None; 32];
        state.general[0] = Some(Value::Returned(insn.addr, 0));
    }

    /// The address that a memory operand stands for.
    fn place(&self, state: &State, m: &Mem) -> Option<Value> {
        if m.rip {
            return Some(Value::Address(m.disp as u64));
        }
        if m.segment.is_some() || m.index.is_some() {
            return None;
        }
        let base = m.base?;
        match (state.general[usize::from(base & 31)], self.program.image.got) {
            (Some(v), _) => Some(shifted(v, m.disp)),
            // x86 code keeps there the address that others are counted from.
            (None, Some(got)) if base == RBX => Some(Value::Address(got.wrapping_add(m.disp as u64) & 0xffff_ffff)),
            _ => None,
        }
    }

    fn read(&self, state: &State, o: &Operand) -> Option<Value> {
        match o {
            Operand::Reg(r) if r.class == RegClass::Gp && r.size == self.word => state.general[usize::from(r.num & 31)],
            Operand::Reg(r) if r.class == RegClass::Vector => state.vector[usize::from(r.num & 31)],
            Operand::Mem(m) if m.size >= self.word => self.load(state, self.place(state, m)?),
            Operand::Imm(v) => {
                let address = if self.word == 4 { *v as u64 & 0xffff_ffff } else { *v as u64 };
                self.program.image.section_at(address).map(|_| Value::Address(address))
            }
            _ => None,
        }
    }

    fn write(&mut self, state: &mut State, o: &Operand, value: Option<Value>, size: u8) {
        match o {
            Operand::Reg(r) if matches!(r.class, RegClass::Gp | RegClass::GpHigh) => state.general[usize::from(r.num & 31)] = value,
            Operand::Reg(r) if r.class == RegClass::Vector => state.vector[usize::from(r.num & 31)] = value,
            Operand::Mem(m) => self.store(state, self.place(state, m), value, size),
            _ => {}
        }
    }

    fn step_x86(&mut self, state: &mut State, insn: &Insn) {
        let top = usize::from(RSP);
        let word = i64::from(self.word);
        match (insn.name, &insn.operands[..]) {
            ("mov" | "movabs", [to, from]) => {
                let size = match (to, from) {
                    (Operand::Mem(m), _) => m.size,
                    // The upper half of the register becomes zero.
                    (Operand::Reg(r), Operand::Imm(_)) if r.size >= 4 => self.word,
                    (Operand::Reg(r), _) => r.size,
                    _ => 0,
                };
                let value = self.read(state, from).filter(|_| size >= self.word);
                self.write(state, to, value, size);
            }
            ("movq" | "movd" | "movaps" | "movapd" | "movups" | "movupd" | "movdqa" | "movdqu", [to, from]) => {
                let value = self.read(state, from);
                let size = if let Operand::Mem(m) = to { m.size } else { self.word };
                self.write(state, to, value, size);
            }
            // The first half stays.
            ("movhps" | "movhpd" | "movlhps" | "punpcklqdq" | "pinsrq" | "punpckldq" | "pinsrd", [Operand::Reg(_), ..]) => {}
            ("lea", [to, Operand::Mem(m)]) => {
                let value = self.place(state, m);
                self.write(state, to, value, self.word);
            }
            ("add" | "sub", [to @ Operand::Reg(_), Operand::Imm(by)]) => {
                let by = if insn.name == "add" { *by } else { -*by };
                let value = self.read(state, to).map(|v| shifted(v, by));
                self.write(state, to, value, self.word);
            }
            ("push", [from]) => {
                let value = self.read(state, from);
                state.general[top] = state.general[top].map(|v| shifted(v, -word));
                self.store(state, state.general[top], value, self.word);
            }
            ("pop", [to]) => {
                let value = state.general[top].and_then(|t| self.load(state, t));
                self.write(state, to, value, self.word);
                state.general[top] = state.general[top].map(|v| shifted(v, word));
            }
            ("leave", _) => {
                let frame = state.general[usize::from(RBP)];
                state.general[usize::from(RBP)] = frame.and_then(|f| self.load(state, f));
                state.general[top] = frame.map(|f| shifted(f, word));
            }
            // Only aligns the stack.
            ("and", [Operand::Reg(r), _]) if r.num == RSP => {}
            ("cmp" | "test" | "bt" | "nop" | "jmp" | "j" | "ret", _) => {}
            ("xchg" | "xadd", [a, b]) => {
                self.write(state, a, None, self.word);
                self.write(state, b, None, self.word);
            }
            ("mul" | "imul" | "div" | "idiv", [_]) => (state.general[usize::from(RAX)], state.general[usize::from(RDX)]) = (None, None),
            (_, [to, ..]) => self.write(state, to, None, insn.size),
            _ => {}
        }
    }

    fn step_arm64(&mut self, state: &mut State, insn: &Insn) {
        let op = arm64::decode(insn.word, insn.addr);
        let get = |state: &State, r: u8| state.general[usize::from(r & 31)];
        match op {
            Op::Address { d, to, .. } => state.general[usize::from(d)] = Some(Value::Address(to)),
            Op::AddSub { sub, flags: false, size: 8, d, n, b: Source::Imm(v) } => {
                let by = if sub { (v as i64).wrapping_neg() } else { v as i64 };
                state.general[usize::from(d)] = get(state, n).map(|v| shifted(v, by));
            }
            Op::Logic { op: arm64::Logic::Or, not: false, size: 8, d, n: LAST, b: Source::Shifted { m, by: 0, .. }, .. } if d != LAST => {
                state.general[usize::from(d)] = if m == LAST { None } else { get(state, m) };
            }
            Op::Access(a) => {
                let (place, moved) = match a.address {
                    Address::Offset { n, by } => (get(state, n).map(|v| shifted(v, by)), None),
                    Address::Before { n, by } => {
                        let to = get(state, n).map(|v| shifted(v, by));
                        (to, Some((n, to)))
                    }
                    Address::After { n, by } => (get(state, n), Some((n, get(state, n).map(|v| shifted(v, by))))),
                    Address::Fixed(at) => (Some(Value::Address(at)), None),
                    Address::Indexed { .. } => (None, None),
                };
                let registers = [Some(a.t), a.second].into_iter().flatten().zip([0, i64::from(a.size)]);
                for (r, by) in registers {
                    let place = place.map(|p| shifted(p, by));
                    if a.load && !a.vector && r != LAST {
                        state.general[usize::from(r)] = place.filter(|_| a.size == 8).and_then(|p| self.load(state, p));
                    } else if !a.load {
                        let value = if a.vector || r == LAST { None } else { get(state, r) };
                        self.store(state, place, value, a.size);
                    }
                }
                if let Some((n, to)) = moved {
                    state.general[usize::from(n & 31)] = to;
                }
            }
            _ if insn.name == "call" => self.call(state, insn),
            _ => arm64::written(&op).into_iter().for_each(|r| state.general[usize::from(r)] = None),
        }
    }
}

fn shifted(value: Value, by: i64) -> Value {
    match value {
        Value::Param(n, at) => Value::Param(n, at.wrapping_add(by)),
        Value::Returned(n, at) => Value::Returned(n, at.wrapping_add(by)),
        Value::Stack(at) => Value::Stack(at.wrapping_add(by)),
        Value::Address(a) => Value::Address(a.wrapping_add(by as u64)),
    }
}
