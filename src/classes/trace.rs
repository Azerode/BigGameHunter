//! Follows the object that a function receives: the tables of methods that the
//! function puts in it, and the functions that it gives it to.

use crate::arm64::{self, Address, Op, LAST};
use crate::exceptions::{Start, Way};
use crate::image::Abi;
use crate::machine::{Insn, Mem, Operand, RegClass};
use crate::model::{Function, Program};
use crate::x64::{RAX, RBP, RBX, RCX, RDI, RDX, RSI, RSP};
use std::collections::{BTreeMap, HashMap, HashSet};

/// What a register can hold, among what matters here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Value {
    /// A parameter, by position, or a place at some distance from it. On x86, 0
    /// is `ecx`, 1 is the first one on the stack.
    Param(u8, i64),
    /// What a call returned, by the address of the call.
    Returned(u64, i64),
    /// A place on the stack, from its top at the start of the function.
    Stack(i64),
    Address(u64),
    /// At some distance from what one of the `Trace::sources` gives.
    Made(usize, i64),
}

/// Where a value comes from, when it is not known itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    /// Read from this place.
    Memory(Value),
    /// An unknown distance after this place, as in an array.
    Beyond(Value),
    /// The base that this object shares with others, at a distance that its
    /// table tells.
    Shared(Value),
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
    /// The arguments of the call before, in the order of `Value::Param`, and
    /// the place that has the address of the function. Only from `follow`.
    Given { args: Vec<Option<Value>>, through: Option<Value> },
    /// The address of a variable of the stack that has this value, given to the
    /// call before as this argument. Only from `follow`.
    Lent { position: u8, value: Value },
    /// Memory that is read or written, with its size. Only from `follow`.
    Access { place: Value, size: u8, float: bool },
    /// What is written there. Only from `follow`.
    Written { place: Value, value: Value },
    /// A word that goes from one place to another. Only from `follow`, in programs
    /// whose library is included with its objects.
    Copied { to: Value, from: Value },
    /// A text of a library, which has the address of its own memory. Only from
    /// `follow`.
    Text(Value),
    /// A loop goes from this place to the next one, at this distance. Only from
    /// `follow`.
    Step { from: Value, by: i64 },
    /// The function ends, with this result.
    Return(Option<Value>),
}

/// What is known at the start of a block, without what is not: most registers
/// have nothing, and large functions have thousands of blocks.
#[derive(PartialEq)]
struct Kept {
    general: Box<[(usize, Value)]>,
    vector: Box<[(usize, Value)]>,
    stack: Box<[(i64, Value)]>,
}

impl Kept {
    fn new(s: &State) -> Kept {
        let known = |(i, v): (usize, &Option<Value>)| Some((i, (*v)?));
        Kept {
            general: s.general.iter().enumerate().filter_map(known).collect(),
            vector: s.vector.iter().flatten().enumerate().filter_map(known).collect(),
            stack: s.stack.iter().map(|(at, v)| (*at, *v)).collect(),
        }
    }

    fn general(&self, register: usize) -> Option<Value> {
        self.general.iter().find(|g| g.0 == register).map(|g| g.1)
    }
}

#[derive(Clone, Default)]
struct State {
    general: [Option<Value>; 32],
    /// The first two addresses that the vector registers have.
    vector: [[Option<Value>; 2]; 32],
    stack: BTreeMap<i64, Value>,
}

struct Tracer<'a> {
    program: &'a Program,
    word: u8,
    events: Vec<Event>,
    /// Follows every value, not only the first parameter.
    all: bool,
    sources: Vec<Source>,
    /// The position of each source in the list.
    numbers: HashMap<Source, usize>,
    /// Like in `Trace`.
    read: u32,
    /// Where such a text has its address, and where its own memory is.
    text: Option<(i64, i64)>,
    /// Whether to tell what goes from one place to another.
    copies: bool,
}

/// Everything that a function does with addresses.
#[derive(Default)]
pub struct Trace {
    pub events: Vec<Event>,
    pub sources: Vec<Source>,
    /// The parameters on the stack that the function reads, by position.
    pub read: u32,
}

/// Distance between the stack of a function and the one of its `catch`.
const APART: i64 = 0x10_0000;

/// Parameters on the stack to look at, on x86.
const MOST_PARAMS: u8 = 12;

/// Elements of an array on the stack to look at.
const MOST_LENT: i64 = 16;

/// Words that a function may write in an object that it receives.
const WRITTEN: i64 = 3;

/// Times that a block is read with other values.
const MOST_VISITS: usize = 4;

/// Registers of the first parameters. On x86, only `ecx` can be one.
pub fn registers(abi: Abi) -> &'static [u8] {
    match abi {
        Abi::SysV => &[RDI, RSI, RDX, RCX, 8, 9],
        Abi::Win64 => &[RCX, RDX, 8, 9],
        Abi::X86 => &[RCX],
        Abi::Arm64 | Abi::WinArm64 => &[0, 1, 2, 3, 4, 5, 6, 7],
        // Objects are not followed there.
        Abi::Own(_) => &[],
    }
}

/// What a function does, in the order of its blocks.
pub fn trace(program: &Program, f: &Function) -> Vec<Event> {
    run(program, f, false).events
}

/// The same for all the values that the function handles.
pub fn follow(program: &Program, f: &Function) -> Trace {
    run(program, f, true)
}

fn run(program: &Program, f: &Function, all: bool) -> Trace {
    /// Longer ones do not only create or destroy an object.
    const LONGEST: usize = 20_000;
    if f.code.len() > LONGEST {
        return Trace { read: u32::MAX, ..Trace::default() };
    }
    let text = program.pack.text_object(&program.image).filter(|t| all && t.small > t.text).map(|t| (t.text as i64, t.small as i64));
    let mut t = Tracer { program, word: program.image.abi.word(), events: Vec::new(), all, sources: Vec::new(), numbers: HashMap::new(), read: 0, text, copies: all && !program.image.told.types.short.is_empty() };
    let mut seen: HashSet<u64> = HashSet::new();
    let mut visits: HashMap<u64, Vec<Kept>> = HashMap::new();
    let mut queue = vec![(f.addr, t.start())];
    // Each block is read once, with what the first way to reach it knows. To
    // follow everything, other ways with other values matter too.
    while let Some((start, mut state)) = queue.pop() {
        if all {
            let before = visits.entry(start).or_default();
            if before.len() >= MOST_VISITS {
                continue;
            }
            let now = Kept::new(&state);
            if before.contains(&now) {
                continue;
            }
            t.events.extend(steps(before, &now));
            before.push(now);
        }
        let mut later = Vec::new();
        for (&at, insn) in f.code.range(start..) {
            if all && at != start && f.leaders.contains(&at) {
                later.push((at, state));
                break;
            }
            if !all && !seen.insert(at) {
                break;
            }
            if let Some(to) = f.detours.get(&at).filter(|_| all && !f.ways.is_empty()) {
                // The function of a `catch` goes back to the one around it.
                let top = usize::from(if program.image.abi.is_arm64() { LAST } else { RSP });
                state.general[top] = state.general[top].map(|v| shifted(v, APART));
                later.push((*to, state));
                break;
            }
            if insn.name == "ret" {
                t.events.push(Event::Return(state.general[0]));
            }
            t.step(&mut state, insn);
            if all {
                let ways = f.ways.get(&at).into_iter().flatten();
                later.extend(ways.map(|w| (w.start, t.caught(&state, f, w))));
            }
            let inside = insn.target().filter(|t| insn.name != "call" && f.code.contains_key(t));
            later.extend(inside.map(|t| (t, state.clone())));
            if let Some(table) = f.switches.get(&at) {
                later.extend(table.targets.iter().map(|t| (*t, state.clone())));
            }
            if insn.name == "jmp" && inside.is_none() && !f.switches.contains_key(&at) {
                // The next function reads its parameters.
                t.read = u32::MAX;
                t.call(&mut state, insn);
            }
            if insn.stops() || !f.code.contains_key(&insn.end()) {
                break;
            }
        }
        queue.extend(later.into_iter().filter(|l| !seen.contains(&l.0)));
    }
    // All of them are kept until the whole program is read.
    Trace { events: t.events.into_iter().collect::<Box<[_]>>().into(), sources: t.sources.into_iter().collect::<Box<[_]>>().into(), read: t.read }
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

/// The registers that moved by the same distance each time that a block was read.
fn steps(before: &[Kept], now: &Kept) -> Vec<Event> {
    /// Between the elements of an array.
    const LARGEST_STEP: i64 = 1 << 16;
    let [.., first, last] = before else { return Vec::new() };
    let all = first.general.iter();
    all.filter_map(|&(register, a)| {
        let (b, c) = (last.general(register)?, now.general(register)?);
        let by = distance(a, b)?;
        ((1..LARGEST_STEP).contains(&by) && distance(b, c) == Some(by)).then_some(Event::Step { from: a, by })
    })
    .collect()
}

/// The distance between two places of the same object.
fn distance(a: Value, b: Value) -> Option<i64> {
    match (a, b) {
        (Value::Param(x, a), Value::Param(y, b)) if x == y => b.checked_sub(a),
        (Value::Returned(x, a), Value::Returned(y, b)) if x == y => b.checked_sub(a),
        (Value::Made(x, a), Value::Made(y, b)) if x == y => b.checked_sub(a),
        (Value::Stack(a), Value::Stack(b)) => b.checked_sub(a),
        (Value::Address(a), Value::Address(b)) => i64::try_from(b.checked_sub(a)?).ok(),
        _ => None,
    }
}

impl Tracer<'_> {
    fn start(&self) -> State {
        let mut state = State::default();
        let first = match self.program.image.abi {
            Abi::SysV => RDI,
            Abi::Win64 | Abi::X86 => RCX,
            Abi::Arm64 | Abi::WinArm64 | Abi::Own(_) => 0,
        };
        state.general[usize::from(first)] = Some(Value::Param(0, 0));
        let top = if self.program.image.abi.is_arm64() { LAST } else { RSP };
        state.general[usize::from(top)] = Some(Value::Stack(0));
        if self.program.image.abi == Abi::X86 {
            let count = if self.all { MOST_PARAMS } else { 1 };
            state.stack.extend((1..=count).map(|n| (4 * i64::from(n), Value::Param(n, 0))));
        } else if self.all {
            for (n, r) in registers(self.program.image.abi).iter().enumerate() {
                state.general[usize::from(*r)] = Some(Value::Param(n as u8, 0));
            }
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

    /// What a `catch` knows at its start. What it receives is the result of a call
    /// that has its address.
    fn caught(&mut self, after: &State, f: &Function, way: &Way) -> State {
        let mut state = after.clone();
        let object = Some(Value::Returned(way.start, 0));
        for insn in way.path.iter().filter_map(|a| self.program.decode(*a)) {
            self.step(&mut state, &insn);
        }
        if let Start::Apart { object: place, copied, .. } = way.catch.place {
            let image = &self.program.image;
            let (frame, before) = image.protected.iter().find(|p| p.start == f.addr).and_then(|p| p.frame).unwrap_or((RSP, 0));
            let start = if image.abi.is_arm64() { Some(Value::Stack(0)) } else { state.general[usize::from(frame)].map(|v| shifted(v, -i64::from(before))) };
            if let (Some(Value::Stack(at)), Some(place), false) = (start, place, copied) {
                state.stack.extend(object.map(|o| (at + place, o)));
            }
            let (second, top) = match image.abi {
                Abi::X86 => (RBP, RSP),
                abi if abi.is_arm64() => (1, LAST),
                _ => (RDX, RSP),
            };
            state.general[usize::from(second)] = start;
            // The function of the `catch` has a frame of its own.
            state.general[usize::from(top)] = start.map(|v| shifted(v, -APART));
        } else {
            state.general[0] = object;
        }
        state
    }

    /// What is in memory.
    fn load(&mut self, state: &State, place: Value) -> Option<Value> {
        let known = self.known(state, place);
        if let Some(Value::Param(n, _)) = known {
            self.read |= 1 << n;
        }
        if known.is_some() || !self.all || matches!(place, Value::Stack(_)) && !self.copies {
            return known;
        }
        self.make(Source::Memory(place))
    }

    fn make(&mut self, source: Source) -> Option<Value> {
        let next = self.sources.len();
        let n = *self.numbers.entry(source).or_insert(next);
        if n == next {
            self.sources.push(source);
        }
        Some(Value::Made(n, 0))
    }

    /// An address and a number added to it.
    fn sum(&mut self, a: Option<Value>, b: Option<Value>) -> Option<Value> {
        match (a, b) {
            (Some(base), None) | (None, Some(base)) => self.make(Source::Beyond(base)),
            (Some(a), Some(b)) => {
                let object = [(a, b), (b, a)].into_iter().find(|(object, by)| self.in_table_of(*object, *by))?.0;
                self.make(Source::Shared(object))
            }
            _ => None,
        }
    }

    /// Whether a value was read before the methods in the table of an object.
    fn in_table_of(&self, object: Value, value: Value) -> bool {
        let read = |v: Value| match v {
            Value::Made(n, by) => match self.sources[n] {
                Source::Memory(place) => Some((place, by)),
                _ => None,
            },
            _ => None,
        };
        match read(value) {
            Some((place @ Value::Made(_, at), 0)) if at < 0 => read(shifted(place, -at)) == Some((object, 0)),
            _ => false,
        }
    }

    /// The imported function whose address was read before.
    fn imported(&self, value: Value) -> Option<String> {
        let Value::Made(n, 0) = value else { return None };
        let Source::Memory(Value::Address(place)) = self.sources[n] else { return None };
        self.program.image.imports.get(&place).map(|i| i.name.clone())
    }

    fn known(&self, state: &State, place: Value) -> Option<Value> {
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
        if let (Some((text, small)), Some(place)) = (self.text, place) {
            if value == Some(shifted(place, small - text)) && size >= self.word {
                self.events.push(Event::Text(shifted(place, -text)));
            }
        }
        if let (true, Some(to), Some(Value::Made(n, 0))) = (self.copies && size >= self.word, place, value) {
            if let Source::Memory(from) = self.sources[n] {
                self.events.push(Event::Copied { to, from });
            }
        }
        let object = match place {
            Some(Value::Stack(at)) => {
                state.stack.retain(|k, _| *k + i64::from(self.word) <= at || *k >= at + i64::from(size.max(1)));
                if let Some(v) = value {
                    state.stack.insert(at, v);
                }
                return;
            }
            Some(object) => object,
            None => return,
        };
        if let Some(value) = value.filter(|_| self.all && size >= self.word) {
            self.events.push(Event::Written { place: object, value });
        }
        if matches!(object, Value::Address(_) | Value::Made(..)) && !self.all {
            return;
        }
        if let Some(Value::Address(address)) = value.filter(|_| size >= self.word) {
            if !self.program.image.is_code(address) {
                self.events.push(Event::Stored { object, address });
            }
        }
    }

    fn call(&mut self, state: &mut State, insn: &Insn) {
        let p = self.program;
        let abi = p.image.abi;
        if abi == Abi::X86 && insn.name == "call" && insn.target() == Some(insn.end()) {
            // Only finds where the program is: the next instruction takes the address.
            let top = state.general[usize::from(RSP)].map(|v| shifted(v, -4));
            state.general[usize::from(RSP)] = top;
            return self.store(state, top, None, 4);
        }
        if let Some(register) = insn.target().filter(|_| abi == Abi::X86 && insn.name == "call").and_then(|t| crate::decompile::switch::gives_position(&p.image, t)) {
            // The same, in a function of its own that changes nothing else.
            state.general[usize::from(register)] = Some(Value::Address(insn.end()));
            return;
        }
        let target = match (insn.target(), insn.operands.first()) {
            (Some(t), _) => match p.functions.get(&t).and_then(|f| f.forwards.clone()) {
                Some(name) => Target::Import(name),
                None => Target::Code(t),
            },
            (_, Some(Operand::Mem(m))) if m.rip => p.image.imports.get(&(m.disp as u64)).map_or(Target::Unknown, |i| Target::Import(i.name.clone())),
            (_, Some(o)) => self.read(state, o).and_then(|v| self.imported(v)).map_or(Target::Unknown, Target::Import),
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
            Abi::Arm64 | Abi::WinArm64 | Abi::Own(_) => state.general[0].into_iter().collect(),
        };
        // With some conventions of x86, the called function removes its arguments.
        let removed = if abi == Abi::X86 && insn.name == "call" { crate::decompile::removed(p, &target).unwrap_or(0) } else { 0 };
        self.events.push(Event::Call { at: insn.addr, target, first });
        if self.all {
            let (args, through) = (self.arguments(state, insn), self.through(state, insn));
            let mut lent = Vec::new();
            for (n, v) in args.iter().enumerate() {
                let Some(Value::Stack(at)) = v else { continue };
                // All that an array has.
                let next = |i: i64| state.stack.get(&(at + i * i64::from(self.word)));
                lent.extend((0..MOST_LENT).map_while(next).map(|v| Event::Lent { position: n as u8, value: *v }));
            }
            if self.copies {
                // The called function can write an object there.
                for at in args.iter().filter_map(|v| if let Some(Value::Stack(at)) = v { Some(*at) } else { None }) {
                    state.stack.retain(|k, _| *k < at || *k >= at + WRITTEN * i64::from(self.word));
                }
            }
            self.events.push(Event::Given { args, through });
            self.events.extend(lent);
        }
        let lost: &[u8] = match abi {
            Abi::X86 => &[RAX, RCX, RDX],
            Abi::SysV => &[RAX, RCX, RDX, RSI, RDI, 8, 9, 10, 11],
            Abi::Win64 => &[RAX, RCX, RDX, 8, 9, 10, 11],
            Abi::Own(_) => &[0, 1, 2, 3, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
            Abi::Arm64 | Abi::WinArm64 => &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 30],
        };
        lost.iter().for_each(|r| state.general[usize::from(*r)] = None);
        // Windows keeps the last registers of x64.
        let kept = if self.program.image.abi == Abi::Win64 { 6..16 } else { 0..0 };
        state.vector.iter_mut().enumerate().filter(|(i, _)| !kept.contains(i)).for_each(|(_, v)| *v = [None; 2]);
        state.general[0] = Some(Value::Returned(insn.addr, 0));
        let top = &mut state.general[usize::from(if abi.is_arm64() { LAST } else { RSP })];
        *top = top.map(|v| shifted(v, removed));
    }

    /// What a call gives, in the order of `Value::Param`.
    fn arguments(&mut self, state: &State, insn: &Insn) -> Vec<Option<Value>> {
        let abi = self.program.image.abi;
        if abi != Abi::X86 {
            // Linux keeps a register apart for the address of a large result.
            let result = (abi == Abi::Arm64).then_some(8);
            let mut args: Vec<Option<Value>> = registers(abi).iter().copied().chain(result).map(|r| state.general[usize::from(r)]).collect();
            if abi == Abi::Win64 {
                // The others come after the place kept for the registers.
                let over = if insn.name == "jmp" { 8 } else { 0 };
                let top = state.general[usize::from(RSP)].map(|v| shifted(v, over));
                args.extend((args.len() as i64..i64::from(MOST_PARAMS)).map(|n| top.and_then(|t| self.known(state, shifted(t, 8 * n)))));
            }
            return args;
        }
        let over = if insn.name == "jmp" { 4 } else { 0 };
        let top = state.general[usize::from(RSP)].map(|v| shifted(v, over));
        let on_stack = (0..i64::from(MOST_PARAMS)).map(|n| top.and_then(|t| self.known(state, shifted(t, 4 * n))));
        std::iter::once(state.general[usize::from(RCX)]).chain(on_stack).collect()
    }

    /// The place that has the address of the function that a call goes to.
    fn through(&mut self, state: &State, insn: &Insn) -> Option<Value> {
        let from = match insn.operands.first()? {
            Operand::Mem(m) if !m.rip => return self.place(state, m),
            o => self.read(state, o)?,
        };
        match from {
            Value::Made(n, 0) => match self.sources[n] {
                Source::Memory(place) => Some(place),
                Source::Beyond(_) | Source::Shared(_) => None,
            },
            _ => None,
        }
    }

    /// The memory that an instruction reads or writes itself.
    fn note(&mut self, state: &State, insn: &Insn) {
        if matches!(insn.name, "lea" | "nop" | "call" | "jmp" | "prefetch" | "push" | "pop") {
            return;
        }
        let float = insn.operands.iter().any(|o| matches!(o, Operand::Reg(r) if r.class == RegClass::Vector)) && !insn.name.starts_with("cvtsi2") && !insn.name.starts_with("mov");
        let float = float || matches!(insn.name, "movss" | "movsd" | "fld" | "fst" | "fstp" | "fadd" | "fmul" | "fsub" | "fdiv" | "fcom" | "fcomp");
        for m in insn.operands.iter().filter_map(|o| if let Operand::Mem(m) = o { Some(m) } else { None }) {
            self.access(self.place_of(state, m), m.size, float);
        }
    }

    fn access(&mut self, place: Option<Value>, size: u8, float: bool) {
        if let Some(place) = place.filter(|p| self.all && !matches!(p, Value::Stack(_) | Value::Address(_))) {
            self.events.push(Event::Access { place, size, float });
        }
    }

    /// The address that a memory operand stands for.
    fn place(&mut self, state: &State, m: &Mem) -> Option<Value> {
        let known = self.place_of(state, m);
        if known.is_some() || !self.all || m.index.is_none() || m.segment.is_some() {
            return known;
        }
        let base = state.general[usize::from(m.base? & 31)]?;
        let index = state.general[usize::from(m.index? & 31)];
        match index.filter(|_| m.scale == 1) {
            Some(index) => self.sum(Some(base), Some(index)).map(|v| shifted(v, m.disp)),
            None => self.make(Source::Beyond(shifted(base, m.disp))),
        }
    }

    fn place_of(&self, state: &State, m: &Mem) -> Option<Value> {
        if m.rip {
            return Some(Value::Address(m.disp as u64));
        }
        if m.segment.is_some() || m.index.is_some() {
            return None;
        }
        let Some(base) = m.base else {
            let address = if self.word == 4 { m.disp as u64 & 0xffff_ffff } else { m.disp as u64 };
            return self.program.image.section_at(address).map(|_| Value::Address(address));
        };
        match (state.general[usize::from(base & 31)], self.program.image.got) {
            (Some(v), _) => Some(shifted(v, m.disp)),
            // x86 code keeps there the address that others are counted from.
            (None, Some(got)) if base == RBX => Some(Value::Address(got.wrapping_add(m.disp as u64) & 0xffff_ffff)),
            _ => None,
        }
    }

    fn read(&mut self, state: &State, o: &Operand) -> Option<Value> {
        match o {
            Operand::Reg(r) if r.class == RegClass::Gp && r.size == self.word => state.general[usize::from(r.num & 31)],
            Operand::Reg(r) if r.class == RegClass::Vector => state.vector[usize::from(r.num & 31)][0],
            Operand::Mem(m) if m.size >= self.word => {
                let place = self.place(state, m)?;
                self.load(state, place)
            }
            Operand::Imm(v) => {
                let address = if self.word == 4 { *v as u64 & 0xffff_ffff } else { *v as u64 };
                self.program.image.section_at(address).map(|_| Value::Address(address))
            }
            _ => None,
        }
    }

    /// The two addresses that a vector register or its place in memory has.
    fn pair(&mut self, state: &State, o: &Operand) -> [Option<Value>; 2] {
        match o {
            Operand::Reg(r) if r.class == RegClass::Vector => state.vector[usize::from(r.num & 31)],
            Operand::Mem(m) if m.size >= 2 * self.word => {
                let place = self.place(state, m);
                [0, i64::from(self.word)].map(|by| place.and_then(|p| self.load(state, shifted(p, by))))
            }
            _ => [self.read(state, o), None],
        }
    }

    fn write(&mut self, state: &mut State, o: &Operand, value: Option<Value>, size: u8) {
        match o {
            Operand::Reg(r) if matches!(r.class, RegClass::Gp | RegClass::GpHigh) => state.general[usize::from(r.num & 31)] = value,
            Operand::Reg(r) if r.class == RegClass::Vector => state.vector[usize::from(r.num & 31)] = [value, None],
            Operand::Mem(m) => {
                let place = self.place(state, m);
                self.store(state, place, value, size)
            }
            _ => {}
        }
    }

    fn step_x86(&mut self, state: &mut State, insn: &Insn) {
        let top = usize::from(RSP);
        let word = i64::from(self.word);
        if self.all {
            self.note(state, insn);
        }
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
                let pair = self.pair(state, from);
                match to {
                    Operand::Reg(r) if r.class == RegClass::Vector => state.vector[usize::from(r.num & 31)] = pair,
                    Operand::Mem(m) => {
                        let place = self.place(state, m);
                        self.store(state, place, pair[0], m.size);
                        if m.size >= 2 * self.word && pair[1].is_some() {
                            self.store(state, place.map(|p| shifted(p, word)), pair[1], self.word);
                        }
                    }
                    _ => self.write(state, to, pair[0], self.word),
                }
            }
            // The first half stays, and the second one changes.
            ("movhps" | "movhpd" | "movlhps" | "punpcklqdq" | "pinsrq" | "punpckldq" | "pinsrd", [Operand::Reg(r), from, ..]) if r.class == RegClass::Vector => {
                state.vector[usize::from(r.num & 31)][1] = self.read(state, from);
            }
            ("lea", [to, Operand::Mem(m)]) => {
                let value = self.place(state, m);
                self.write(state, to, value, self.word);
            }
            ("add" | "sub", [to @ Operand::Reg(_), Operand::Imm(by)]) => {
                let by = if insn.name == "add" { *by } else { -*by };
                let value = self.read(state, to).map(|v| shifted(v, by));
                self.write(state, to, value, self.word);
            }
            // An element of an array, by its number.
            ("add", [to @ Operand::Reg(r), Operand::Reg(by)]) if self.all && r.size == self.word => {
                let (a, b) = (self.read(state, to), self.read(state, &Operand::Reg(*by)));
                let base = self.sum(a, b);
                self.write(state, to, base, self.word);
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
            // Only aligns the stack, which is one address below a multiple of 16
            // when the function starts.
            ("and", [Operand::Reg(r), mask]) if r.num == RSP => {
                let align = if let Operand::Imm(m) = mask { -i64::from(*m as i32) } else { 0 };
                if let (Some(Value::Stack(at)), 1..=16) = (state.general[top], align) {
                    state.general[top] = Some(Value::Stack((at + word).div_euclid(align) * align - word));
                }
            }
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
            Op::AddSub { sub, flags: false, size: 8, d, n, b: arm64::Source::Imm(v) } => {
                let by = if sub { (v as i64).wrapping_neg() } else { v as i64 };
                state.general[usize::from(d)] = get(state, n).map(|v| shifted(v, by));
            }
            Op::Logic { op: arm64::Logic::Or, not: false, size: 8, d, n: LAST, b: arm64::Source::Shifted { m, by: 0, .. }, .. } if d != LAST => {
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
                    Address::Indexed { n, .. } => {
                        let base = get(state, n).filter(|_| self.all);
                        (base.and_then(|b| self.make(Source::Beyond(b))), None)
                    }
                };
                let registers = [Some(a.t), a.second].into_iter().flatten().zip([0, i64::from(a.size)]);
                for (r, by) in registers {
                    let place = place.map(|p| shifted(p, by));
                    self.access(place, a.size, a.vector);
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
            Op::AddSub { sub: false, flags: false, size: 8, d, n, b: arm64::Source::Shifted { m, .. } } if self.all && d != LAST => {
                state.general[usize::from(d)] = self.sum(get(state, n), get(state, m));
            }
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
        Value::Made(n, at) => Value::Made(n, at.wrapping_add(by)),
    }
}
