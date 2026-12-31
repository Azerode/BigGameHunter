//! Lists and texts that grow. In memory they are three numbers, and nothing in a
//! program describes them. The functions of the library that make them larger
//! show the order of these numbers, and the size of the elements.

use super::code::Function;
use super::names;
use crate::arm64::{self, Access, Address, Logic, Op, Select, Shift, Source};
use crate::ctype::CType;
use crate::image::{Abi, Image, Types};
use crate::machine::{Insn, Mem, Operand, RegClass};
use crate::model::identifier;
use crate::symbols::{Field, Record};
use std::collections::{BTreeMap, BTreeSet};

/// The structure of a text that can grow. A list of bytes has the same one.
pub const TEXT: &str = "String";

/// Instructions of the longest function that makes a list larger.
const LONGEST: usize = 90;

/// Registers to follow. The next ones are for vectors.
const REGISTERS: usize = 32;

/// Stands for the stack of the function, where parameters have their position.
const STACK: u8 = u8::MAX;

/// What a register or a place of the stack has.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Value {
    /// What the function receives, by position.
    Param(u8),
    /// A word that this parameter leads to, or a multiple of it. `STACK` is for
    /// those on the stack.
    Word { of: u8, at: i64, times: u64 },
    Number(u64),
    Stack(i64),
}

/// The alignment and the size of an element.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Element {
    align: u64,
    size: u64,
}

impl Element {
    fn new(align: u64, size: u64) -> Option<Element> {
        /// Larger ones are not in lists.
        const MOST: u64 = 1 << 16;
        let fits = align.is_power_of_two() && align <= 64 && (1..=MOST).contains(&size) && size % align == 0;
        fits.then_some(Element { align, size })
    }

    /// With the usual alignment for its size.
    fn of_size(size: u64, word: u64) -> Option<Element> {
        Element::new((1 << size.trailing_zeros().min(6)).min(word), size)
    }
}

/// What a function that makes lists larger is for.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Grows {
    Known(Element),
    /// The caller gives the alignment and the size, from this position.
    Given(u8),
}

/// A function that makes lists larger.
struct Grower {
    grows: Option<Grows>,
    /// The capacity comes before the address.
    capacity_first: bool,
    /// It receives the list on the stack.
    on_stack: bool,
}

/// Follows the values of one function, in the order of its code.
struct Reader {
    abi: Abi,
    word: i64,
    registers: [Option<Value>; REGISTERS],
    stack: BTreeMap<i64, Value>,
    /// Distance between the stack pointer and where it was at the start, and the
    /// largest one.
    top: i64,
    lowest: i64,
}

/// The first parameter on the stack, among those of `Value`. On x86, functions
/// that other files can call receive all of theirs there.
const ON_STACK: u8 = 8;
const MOST_ON_STACK: u8 = 8;

/// Registers of the parameters. On x86, the functions of a program receive two
/// in registers.
fn parameters(abi: Abi) -> &'static [u8] {
    match abi {
        Abi::SysV => &[7, 6, 2, 1, 8, 9],
        Abi::Win64 => &[1, 2, 8, 9],
        Abi::X86 => &[1, 2],
        Abi::Arm64 | Abi::WinArm64 => &[0, 1, 2, 3, 4, 5, 6, 7],
        Abi::Own(_) => &[],
    }
}

/// Registers that a call can change.
fn changed(abi: Abi) -> &'static [u8] {
    match abi {
        Abi::SysV => &[0, 1, 2, 6, 7, 8, 9, 10, 11],
        Abi::Win64 => &[0, 1, 2, 8, 9, 10, 11],
        Abi::X86 => &[0, 1, 2],
        _ => &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17],
    }
}

impl Reader {
    fn new(image: &Image) -> Reader {
        let mut registers = [None; REGISTERS];
        for (n, r) in parameters(image.abi).iter().enumerate() {
            registers[usize::from(*r)] = Some(Value::Param(n as u8));
        }
        // The address where to return comes before them.
        let given = if image.abi == Abi::X86 { 0..MOST_ON_STACK } else { 0..0 };
        let stack = given.map(|n| (4 + 4 * i64::from(n), Value::Param(ON_STACK + n))).collect();
        Reader { abi: image.abi, word: image.abi.word().into(), registers, stack, top: 0, lowest: 0 }
    }

    /// The number of the stack pointer.
    fn pointer(&self) -> u8 {
        if self.abi.is_arm64() { 31 } else { 4 }
    }

    fn register(&self, n: u8) -> Option<Value> {
        if n == self.pointer() { Some(Value::Stack(self.top)) } else { *self.registers.get(usize::from(n))? }
    }

    fn set(&mut self, n: u8, value: Option<Value>) {
        if n == self.pointer() {
            if let Some(Value::Stack(k)) = value {
                self.top = k;
            }
        } else if let Some(r) = self.registers.get_mut(usize::from(n)) {
            *r = value;
        }
    }

    /// What is at some distance from a register.
    fn read(&self, base: Option<Value>, by: i64, size: u8) -> Option<Value> {
        match base? {
            Value::Param(of) if i64::from(size) == self.word => Some(Value::Word { of, at: by, times: 1 }),
            Value::Stack(k) => {
                let at = k.wrapping_add(by);
                // On x86, calls leave too much there.
                let word = Some(Value::Word { of: STACK, at, times: 1 }).filter(|_| self.abi != Abi::X86 && i64::from(size) == self.word);
                self.stack.get(&at).copied().or(word)
            }
            _ => None,
        }
    }

    /// Writes there, and tells which word of which parameter this changes.
    fn write(&mut self, base: Option<Value>, by: i64, value: Option<Value>) -> Option<(u8, i64)> {
        match base? {
            Value::Param(of) => Some((of, by)),
            Value::Stack(k) => {
                match value {
                    Some(v) => self.stack.insert(k.wrapping_add(by), v),
                    None => self.stack.remove(&k.wrapping_add(by)),
                };
                None
            }
            _ => None,
        }
    }

    /// The argument at a position, counted with the registers first.
    fn argument(&self, n: usize) -> Option<Value> {
        let order = parameters(self.abi);
        if let Some(r) = order.get(n) {
            return self.register(*r);
        }
        // Windows leaves room for those in registers too.
        let on_stack = match self.abi {
            Abi::Win64 => n,
            Abi::X86 if n >= ON_STACK.into() => n - usize::from(ON_STACK),
            _ => n - order.len(),
        };
        self.stack.get(&(self.top + on_stack as i64 * self.word)).copied()
    }

    /// The called function can change what is on the stack.
    fn leave_call(&mut self) {
        changed(self.abi).iter().for_each(|r| self.set(*r, None));
        self.stack.retain(|_, v| matches!(v, Value::Param(_) | Value::Stack(_)));
    }

    /// Follows an instruction that is not a call, and tells which words of its
    /// parameters it writes.
    fn step(&mut self, i: &Insn) -> Vec<(u8, i64)> {
        let changes = if i.word != 0 { self.arm(&arm64::decode(i.word, i.addr)) } else { self.intel(i).into_iter().collect() };
        self.lowest = self.lowest.min(self.top);
        if i.stops() {
            // What comes next is from before the end of the function.
            self.top = self.lowest;
        }
        changes
    }

    fn times(value: Option<Value>, by: u64) -> Option<Value> {
        match value? {
            Value::Word { of, at, times } => Some(Value::Word { of, at, times: times.checked_mul(by)? }),
            _ => None,
        }
    }

    fn sum(a: Option<Value>, b: Option<Value>) -> Option<Value> {
        match (a?, b?) {
            (Value::Word { of, at, times }, Value::Word { of: f, at: t, times: more }) if (of, at) == (f, t) => Some(Value::Word { of, at, times: times.checked_add(more)? }),
            (Value::Stack(k), Value::Number(n)) => Some(Value::Stack(k.wrapping_add(n as i64))),
            (Value::Param(p), Value::Number(0)) => Some(Value::Param(p)),
            _ => None,
        }
    }

    /// The largest of two numbers: the one that comes from the list says more.
    fn either(a: Option<Value>, b: Option<Value>) -> Option<Value> {
        let word = |v: &Option<Value>| matches!(v, Some(Value::Word { .. }));
        if word(&a) { a } else { b.filter(|b| word(&Some(*b))) }
    }

    fn base(&self, m: &Mem) -> Option<Value> {
        self.register(m.base?).filter(|_| m.index.is_none())
    }

    fn value(&self, o: &Operand) -> Option<Value> {
        match o {
            Operand::Reg(r) if r.class == RegClass::Gp => self.register(r.num),
            Operand::Imm(v) => Some(Value::Number(*v as u64)),
            Operand::Mem(m) => self.read(self.base(m), m.disp, m.size),
            _ => None,
        }
    }

    fn push(&mut self, value: Option<Value>) {
        self.top -= self.word;
        self.write(Some(Value::Stack(self.top)), 0, value);
    }

    /// Follows an instruction of x86 or x64, and tells which words of its
    /// parameters it writes.
    fn intel(&mut self, i: &Insn) -> Option<(u8, i64)> {
        match (i.name, &i.operands[..]) {
            ("push", [o]) => {
                let v = self.value(o);
                self.push(v);
            }
            ("pop", [Operand::Reg(r)]) => {
                let v = self.stack.get(&self.top).copied();
                self.top += self.word;
                self.set(r.num, v);
            }
            ("mov", [Operand::Mem(m), from]) => return self.write(self.base(m), m.disp, self.value(from)),
            ("mov", [Operand::Reg(r), from]) if r.class == RegClass::Gp => {
                let v = self.value(from);
                self.set(r.num, v);
            }
            ("lea", [Operand::Reg(r), Operand::Mem(m)]) => {
                let v = match (m.base, m.index) {
                    (Some(b), None) => Self::sum(self.register(b), Some(Value::Number(m.disp as u64))),
                    (Some(b), Some(x)) if m.disp == 0 => Self::sum(self.register(b), Self::times(self.register(x), m.scale.into())),
                    (None, Some(x)) if m.disp == 0 => Self::times(self.register(x), m.scale.into()),
                    _ => None,
                };
                self.set(r.num, v);
            }
            ("add", [Operand::Reg(r), b]) => {
                let v = Self::sum(self.register(r.num), self.value(b));
                self.set(r.num, v);
            }
            ("sub", [Operand::Reg(r), Operand::Imm(n)]) => {
                let v = Self::sum(self.register(r.num), Some(Value::Number(n.wrapping_neg() as u64)));
                self.set(r.num, v);
            }
            ("shl", [Operand::Reg(r), Operand::Imm(n @ 0..=15)]) => {
                let v = Self::times(self.register(r.num), 1 << n);
                self.set(r.num, v);
            }
            ("imul", [Operand::Reg(r), from, Operand::Imm(n)]) => {
                let v = Self::times(self.value(from), *n as u64);
                self.set(r.num, v);
            }
            ("xor", [Operand::Reg(a), Operand::Reg(b)]) if a.num == b.num => self.set(a.num, Some(Value::Number(0))),
            ("cmov", [Operand::Reg(r), from]) => {
                let v = Self::either(self.register(r.num), self.value(from));
                self.set(r.num, v);
            }
            ("cmp" | "test", _) => {}
            (_, [Operand::Reg(r), ..]) if r.class == RegClass::Gp => self.set(r.num, None),
            (_, [Operand::Mem(m), ..]) => _ = self.write(self.base(m), m.disp, None),
            _ => {}
        }
        None
    }

    /// The same for ARM64, which can write two words at once.
    fn arm(&mut self, op: &Op) -> Vec<(u8, i64)> {
        const ZERO: u8 = 31;
        let or_zero = |s: &Self, n: u8| if n == ZERO { Some(Value::Number(0)) } else { s.register(n) };
        let (to, v) = match *op {
            Op::Move { d, value, .. } => (d, Some(Value::Number(value))),
            Op::Logic { op: Logic::Or, not: false, flags: false, d, n: ZERO, b: Source::Shifted { m, by: 0, .. }, .. } => (d, or_zero(self, m)),
            Op::AddSub { sub, flags: false, d, n, b: Source::Imm(v), .. } => {
                let v = if sub { v.wrapping_neg() } else { v };
                (d, Self::sum(self.register(n), Some(Value::Number(v))))
            }
            Op::AddSub { sub: false, flags: false, d, n, b: Source::Shifted { m, shift: Shift::Lsl, by: by @ 0..=15 }, .. } => (d, Self::sum(self.register(n), Self::times(self.register(m), 1 << by))),
            Op::Bits { d, n, rotate, top, size, .. } if rotate > 0 => {
                // `lsl`, which this instruction can also be.
                let bits = size * 8;
                let by = bits - rotate.min(bits);
                (d, Self::times(self.register(n), 1 << by.min(63)).filter(|_| by <= 15 && top == bits - 1 - by))
            }
            Op::Select { op: Select::Plain, d, n, m, .. } => (d, Self::either(or_zero(self, n), or_zero(self, m))),
            Op::Access(a) => return self.access(&a),
            _ => {
                arm64::written(op).into_iter().for_each(|r| self.set(r, None));
                return Vec::new();
            }
        };
        if to != ZERO || matches!(v, Some(Value::Stack(_))) {
            self.set(to, v);
        }
        Vec::new()
    }

    fn access(&mut self, a: &Access) -> Vec<(u8, i64)> {
        let (n, by, after) = match a.address {
            Address::Offset { n, by } => (n, by, 0),
            Address::Before { n, by } => (n, by, by),
            Address::After { n, by } => (n, 0, by),
            _ => {
                arm64::written(&Op::Access(*a)).into_iter().for_each(|r| self.set(r, None));
                return Vec::new();
            }
        };
        let base = self.register(n);
        let registers = [(a.t, by)].into_iter().chain(a.second.map(|t| (t, by + i64::from(a.size))));
        let mut out = Vec::new();
        for (t, by) in registers.collect::<Vec<_>>() {
            match (a.load, a.vector) {
                (true, false) => {
                    let v = self.read(base, by, a.size);
                    self.set(t, v);
                }
                (true, true) => {}
                (false, vector) => {
                    let v = if vector { None } else { self.register(t) };
                    out.extend(self.write(base, by, v));
                }
            }
        }
        if after != 0 {
            self.set(n, Self::sum(base, Some(Value::Number(after as u64))));
        }
        out
    }
}

/// Whether a function multiplies something: the one that takes the memory does,
/// unless all the elements have one byte.
fn multiplies(image: &Image, f: &Function) -> bool {
    let mut at = f.start;
    while let Some(i) = image.instruction(at).filter(|_| at < f.end) {
        let arm = i.word != 0 && matches!(arm64::decode(i.word, i.addr), Op::MulAdd { .. } | Op::MulHigh { .. } | Op::Bits { .. });
        if arm || matches!(i.name, "mul" | "imul" | "shl") || i.name == "lea" && i.operands.iter().any(|o| matches!(o, Operand::Mem(m) if m.index.is_some())) {
            return true;
        }
        at = i.end();
    }
    false
}

/// Reads a function that makes a list larger: from the capacity of its first
/// parameter it computes twice as much, calls what takes the memory, and then
/// writes both the address and the capacity.
fn grower(image: &Image, f: &Function, all: &BTreeMap<u64, &Function>) -> Option<Grower> {
    let word = i64::from(image.abi.word());
    let mut r = Reader::new(image);
    let mut at = f.start;
    // The place of the capacity, then the position of the alignment.
    let mut capacity = None;
    let mut list = 0;
    let mut grows = None;
    let mut called = false;
    let mut written = BTreeSet::new();
    let mut kept: BTreeSet<u64> = BTreeSet::new();
    let mut jumped = BTreeMap::new();
    for _ in 0..LONGEST {
        // Before it, there can be a call that stops the program.
        if let Some(known) = jumped.remove(&at) {
            r.registers.iter_mut().zip(known).for_each(|(now, then)| *now = now.take().or(then));
        }
        let Some(i) = image.instruction(at).filter(|_| at < f.end) else { break };
        at = i.end();
        if i.name == "ret" {
            break;
        }
        if let Some(t) = i.target().filter(|t| *t > at && !called && !matches!(i.name, "call" | "jmp")) {
            jumped.insert(t, r.registers.clone());
        }
        if i.name == "call" {
            if i.target() == Some(at) {
                // Finds where the program is.
                r.push(None);
                continue;
            }
            if capacity.is_some() && !called {
                called = true;
                grows = given(&r).or_else(|| kept.first().and_then(|n| Element::of_size(*n, word as u64)).map(Grows::Known)).or_else(|| inside(&i, all, image));
            }
            r.leave_call();
            continue;
        }
        for (_, at) in r.step(&i).into_iter().filter(|c| c.0 == list) {
            if !called {
                return None;
            }
            written.insert(at);
        }
        let twice = |v: &Option<Value>| if let Some(Value::Word { of: of @ (0 | ON_STACK), at, times: 2 }) = v { Some((*of, *at)) } else { None };
        if let Some((of, at)) = r.registers.iter().find_map(twice).filter(|_| capacity.is_none()) {
            (list, capacity) = (of, Some(at));
        }
        if !called {
            // Older versions keep the size of what the list has on the stack.
            kept = r.stack.values().filter_map(|v| if let Value::Word { of, at, times } = v { Some(*times).filter(|_| *of == list && Some(*at) == capacity) } else { None }).collect();
        }
    }
    let capacity = capacity.filter(|c| *c == 0 || *c == word)?;
    let both = written.iter().copied().eq([0, word]);
    both.then_some(Grower { grows, capacity_first: capacity == 0, on_stack: list == ON_STACK })
}

/// Lists that a function must give back the memory of, to be the one of the
/// library.
const USUAL: usize = 4;

/// Position of the alignment in what takes the memory, after its result, the
/// capacity, the address and the new capacity. The size is next.
const ALIGNMENT: usize = 4;

fn given(r: &Reader) -> Option<Grows> {
    match (r.argument(ALIGNMENT)?, r.argument(ALIGNMENT + 1)?) {
        (Value::Number(align), Value::Number(size)) => Element::new(align, size).map(Grows::Known),
        (Value::Param(a), Value::Param(s)) if s == a + 1 && usize::from(a) != ALIGNMENT => Some(Grows::Given(a)),
        _ => None,
    }
}

/// When all the elements of a program have one byte, the compiler does not give
/// their size.
fn inside(i: &Insn, all: &BTreeMap<u64, &Function>, image: &Image) -> Option<Grows> {
    let f = all.get(&i.target()?)?;
    (!multiplies(image, f)).then(|| Grows::Known(Element { align: 1, size: 1 }))
}

/// The type of an element, and what to call it.
struct Named {
    name: String,
    t: CType,
}

impl Named {
    /// Only from its size.
    fn of(e: Element) -> Named {
        let align = e.align.min(8) as u8;
        let t = if align == 1 { CType::Int(1, false) } else { CType::Int(align, true) };
        // Most elements of this size have another alignment.
        let usual = Element::of_size(e.size, 8) == Some(e);
        let name = if usual { format!("{}_bytes", e.size) } else { format!("{}_bytes_by_{}", e.size, e.align) };
        Named { name, t }
    }

    /// From what the source says. Only texts and numbers have a type of their
    /// own.
    fn read(full: &str, e: Element, word: u8) -> Named {
        let t = match full {
            "alloc::string::String" => CType::Record(TEXT.into()),
            "f32" => CType::Float(4),
            "f64" => CType::Float(8),
            "bool" => CType::Int(1, false),
            "u16" | "u32" | "u64" | "usize" => CType::Int(e.align as u8, false),
            _ if full.starts_with(['&', '*']) && e.size == word.into() => CType::Void.pointer(),
            _ => Named::of(e).t,
        };
        let last = full.trim_start_matches(['&', '*']).split('<').next().and_then(|n| n.rsplit("::").next()).unwrap_or_default();
        let name = identifier(last);
        // Something without a name, such as a pair.
        if name.trim_matches('_').is_empty() || full.starts_with(['(', '[', '<']) { Named { t, ..Named::of(e) } } else { Named { name, t } }
    }
}

/// What a list is called, and its structure.
struct Shapes {
    word: u8,
    capacity_first: bool,
    records: BTreeMap<String, Record>,
}

impl Shapes {
    fn record(&self, content: &str, t: CType) -> Record {
        let word = u64::from(self.word);
        let field = |name: &str, offset, t| Field { name: name.into(), offset, t, bits: None };
        let number = || CType::Int(self.word, false);
        let (capacity, address) = if self.capacity_first { (0, word) } else { (word, 0) };
        let mut fields = vec![field("capacity", capacity, number()), field(content, address, t.pointer()), field("length", 2 * word, number())];
        fields.sort_by_key(|f| f.offset);
        Record { union: false, size: 3 * word, fields }
    }

    /// The structure for a text.
    fn text(&mut self) -> String {
        let r = self.record("text", CType::Char);
        self.records.insert(TEXT.into(), r);
        TEXT.into()
    }

    fn list(&mut self, e: Element, source: Option<&str>) -> String {
        if e.size == 1 {
            return self.text();
        }
        let named = source.map_or_else(|| Named::of(e), |s| Named::read(s, e, self.word));
        if matches!(named.t, CType::Record(_)) {
            self.text();
        }
        let name = format!("Vec_{}", named.name);
        let r = self.record("array", named.t);
        // Two types can have the same last name.
        match self.records.get(&name) {
            Some(old) if *old != r && source.is_some() => return self.list(e, None),
            _ => self.records.insert(name.clone(), r),
        };
        name
    }
}

/// The elements of the list that a function of the library is for: `Vec<T>`, and
/// `RawVec<T>`, which is inside.
fn element(full: &str) -> Option<&str> {
    let (_, rest) = full.split_once("raw_vec::RawVec<")?;
    let mut depth = 0;
    let end = rest.char_indices().find(|(n, c)| {
        depth += match c {
            '<' | '(' | '[' => 1,
            '>' if !rest[..*n].ends_with('-') => -1,
            ')' | ']' => -1,
            _ => 0,
        };
        depth < 0 || depth == 0 && *c == ','
    });
    // Older names only have the letter of the source.
    end.map(|e| rest[..e.0].trim()).filter(|t| t.len() > 1 && *t != "_")
}

/// Functions of the library that make a text, by the end of their names. The
/// place for it is their first parameter.
const MAKERS: &[&str] = &[
    "fmt::format::format_inner",
    "<alloc::string::String as core::clone::Clone>::clone",
    "as alloc::string::ToString>::to_string",
    "<str>::to_lowercase",
    "<str>::to_uppercase",
    "<str>::repeat",
    "<str>::replace",
    "alloc::str::<impl str>::to_lowercase",
    "alloc::str::<impl str>::to_uppercase",
    "alloc::str::<impl str>::repeat",
    "alloc::str::<impl str>::replace",
];

/// Whether the first parameter of a function leads to a text, from its name.
fn takes_text(full: &str) -> bool {
    let dropped = names::dropped_type(full).is_some_and(|_| full.contains("<alloc::string::String>"));
    let method = full.starts_with("<alloc::string::String as core::fmt::Write>::");
    dropped || method || MAKERS.iter().any(|m| full.ends_with(m))
}

/// Finds the functions of the library that receive a list or a text, and gives
/// them their types. `names` has all those of each function: compilers keep one
/// for several types. Gives those that make lists larger, which have no result.
pub fn describe(image: &Image, all: &[Function], names: &BTreeMap<u64, Vec<String>>, types: &mut Types) -> Vec<u64> {
    if parameters(image.abi).is_empty() {
        return Vec::new();
    }
    let by_start: BTreeMap<u64, &Function> = all.iter().map(|f| (f.start, f)).collect();
    let growers: BTreeMap<u64, Grower> = all.iter().filter_map(|f| Some((f.start, grower(image, f, &by_start)?))).collect();
    if growers.is_empty() {
        return Vec::new();
    }
    let first = growers.values().filter(|g| g.capacity_first).count() * 2 > growers.len();
    let mut shapes = Shapes { word: image.abi.word(), capacity_first: first, records: BTreeMap::new() };
    let mut found: BTreeMap<u64, String> = BTreeMap::new();
    let mut open: BTreeMap<u64, u8> = BTreeMap::new();
    for (addr, g) in &growers {
        let said: BTreeSet<&str> = names.get(addr).into_iter().flatten().filter_map(|n| element(n)).collect();
        let source = if let (Some(one), 1) = (said.first(), said.len()) { Some(*one) } else { None };
        match g.grows {
            Some(Grows::Known(e)) => drop(found.insert(*addr, shapes.list(e, source))),
            Some(Grows::Given(position)) => drop(open.insert(*addr, position)),
            None => {}
        }
    }
    for (addr, all) in names {
        if !found.contains_key(addr) && !all.is_empty() && all.iter().all(|n| takes_text(n)) {
            found.insert(*addr, shapes.text());
        }
    }
    let word = i64::from(image.abi.word());
    let order = if first { [word, 0] } else { [0, word] };
    let calls: Vec<(u64, Calls)> = all.iter().map(|f| (f.start, calls(image, f, &open, order))).collect();
    let mut votes: BTreeMap<u64, usize> = BTreeMap::new();
    for (target, _, _) in calls.iter().flat_map(|c| &c.1.free) {
        *votes.entry(*target).or_default() += 1;
    }
    types.frees = votes.iter().filter(|v| *v.1 >= USUAL).map(|v| *v.0).collect();
    for (start, c) in calls {
        for (at, e) in c.grow {
            types.receives.insert(at, CType::Record(shapes.list(e, None)).pointer());
        }
        let mut kept: BTreeMap<(u8, i64), Option<Element>> = BTreeMap::new();
        for (_, place, e) in c.free.into_iter().filter(|f| votes[&f.0] >= USUAL) {
            let known = kept.entry(place).or_insert(Some(e));
            *known = known.filter(|k| *k == e);
        }
        // At another time, the same place can have something else, which gives the
        // memory back from another word.
        let other = |of: u8, start: i64| {
            let frees = c.first.iter().filter(|(f, place)| votes.get(f).is_some_and(|v| *v >= USUAL) && place.0 == of);
            frees.map(|(_, place)| place.1 - start).any(|by| (0..3 * word).contains(&by) && by != order[0])
        };
        for ((of, at), e) in kept.into_iter().filter_map(|(k, e)| Some((k, e?))).filter(|((of, at), _)| !other(*of, *at)) {
            // After `ecx`, the program counts those on the stack.
            let position = match of {
                STACK => None,
                1.. if image.abi == Abi::X86 => match of.checked_sub(ON_STACK) {
                    Some(n) => Some(n + 1),
                    None => continue,
                },
                n => Some(n),
            };
            types.kept.entry(start).or_default().insert((position, at), shapes.list(e, None));
        }
    }
    for (addr, record) in found {
        if growers.get(&addr).is_some_and(|g| g.on_stack) {
            types.kept.entry(addr).or_default().insert((Some(1), 0), record.clone());
        }
        types.receives.insert(addr, CType::Record(record).pointer());
    }
    for name in shapes.records.keys() {
        types.short.insert(name.clone(), if name == TEXT { "text" } else { "list" });
    }
    types.records.extend(shapes.records);
    growers.into_keys().collect()
}

/// What the calls of a function tell about lists.
#[derive(Default)]
struct Calls {
    /// Those that give the alignment and the size of the elements, by address.
    grow: Vec<(u64, Element)>,
    /// Those that give the memory of a list back: the called function, where the
    /// list is, and its elements.
    free: Vec<(u64, (u8, i64), Element)>,
    /// The words that are the first argument of a call, with its function.
    first: Vec<(u64, (u8, i64))>,
}

/// Reads the calls of a function. `address` is where a list has the address of
/// its elements, and `capacity` how many it has room for.
fn calls(image: &Image, f: &Function, open: &BTreeMap<u64, u8>, [address, capacity]: [i64; 2]) -> Calls {
    let mut r = Reader::new(image);
    let mut out = Calls::default();
    let mut at = f.start;
    while let Some(i) = image.instruction(at).filter(|_| at < f.end) {
        at = i.end();
        let leaves = i.name == "jmp" && i.target().is_none_or(|t| !(f.start..f.end).contains(&t));
        if i.name != "call" && !leaves {
            r.step(&i);
            continue;
        }
        if i.target() == Some(at) {
            r.push(None);
            continue;
        }
        let target = i.target().or_else(|| super::code::kept_target(image, &i));
        if let Some(p) = target.and_then(|t| open.get(&t)) {
            if let (Some(Value::Number(align)), Some(Value::Number(size))) = (r.argument((*p).into()), r.argument(usize::from(*p) + 1)) {
                out.grow.extend(Element::new(align, size).map(|e| (i.addr, e)));
            }
        }
        let firsts = [Some(0), Some(usize::from(ON_STACK)).filter(|_| image.abi == Abi::X86)];
        for first in firsts.into_iter().flatten() {
            let args = (r.argument(first), r.argument(first + 1), r.argument(first + 2));
            if let (Some(t), Some(Value::Word { of, at, times: 1 })) = (target, args.0) {
                out.first.push((t, (of, at)));
            }
            let (Some(target), (Some(Value::Word { of, at, times: 1 }), Some(Value::Word { of: f, at: t, times }), Some(Value::Number(align)))) = (target, args) else { continue };
            let start = at.wrapping_sub(address);
            if f == of && start == t.wrapping_sub(capacity) {
                out.free.extend(Element::new(align, times).map(|e| (target, (of, start), e)));
            }
        }
        r.leave_call();
        if leaves {
            r.step(&i);
        }
    }
    out
}
