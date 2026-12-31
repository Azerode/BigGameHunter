//! Computes what functions do with known data, one expression at a time.
//!
//! This is not running the program: nothing here reaches the processor or the
//! system. Values that depend on something else are unknown, and stay so.

use super::ir::*;
use super::simplify::fold;
use super::Body;
use crate::image::Image;
use std::collections::{BTreeMap, HashMap};

/// Where the memory that does not come from the file starts. Programs have
/// nothing there.
const STACK: u64 = 0x6000_0000_0000;
const HEAP: u64 = 0x7000_0000_0000;
/// The same for programs with addresses of 32 bits.
const STACK_32: u64 = 0xe000_0000;
const HEAP_32: u64 = 0xf000_0000;
const FRAME: u64 = 1 << 20;
const DEEPEST: u64 = 8;
/// Largest block of memory copied or filled at once.
const LARGEST: u64 = 1 << 16;

type Value = Option<u64>;

/// A value of which only some bits may be known. Compilers often change the
/// low byte of a register and leave the others as they were.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bits {
    value: u64,
    known: u64,
}

impl Bits {
    const NONE: Bits = Bits { value: 0, known: 0 };

    /// The value, if all the bits of its size are known.
    fn all(self, size: u8) -> Value {
        (self.known & mask(size) == mask(size)).then_some(self.value & mask(size))
    }

    fn cut(self, size: u8) -> Bits {
        Bits { value: self.value & mask(size) & self.known, known: self.known | !mask(size) }
    }

    fn zeros(self) -> u64 {
        self.known & !self.value
    }
}

impl From<Value> for Bits {
    fn from(v: Value) -> Bits {
        v.map_or(Bits::NONE, |value| Bits { value, known: u64::MAX })
    }
}

/// The computation cannot go on.
pub struct Stopped;

pub struct Computer<'a> {
    image: &'a Image,
    bodies: &'a BTreeMap<u64, &'a Body>,
    /// Bytes written so far. `None` for unknown ones.
    pub memory: BTreeMap<u64, Option<u8>>,
    /// Expressions that can still be computed.
    left: u32,
    depth: u64,
    heap: u64,
}

impl<'a> Computer<'a> {
    pub fn new(image: &'a Image, bodies: &'a BTreeMap<u64, &'a Body>, left: u32) -> Computer<'a> {
        let heap = if image.abi.word() == 4 { HEAP_32 } else { HEAP };
        Computer { image, bodies, memory: BTreeMap::new(), left, depth: 0, heap }
    }

    pub fn left(&self) -> u32 {
        self.left
    }

    /// Address of the variables of the function that is being computed.
    pub fn frame(&self) -> u64 {
        let stack = if self.image.abi.word() == 4 { STACK_32 } else { STACK };
        stack + (DEEPEST + 2 - self.depth) * FRAME
    }

    /// Computes a function from its start.
    pub fn call(&mut self, function: u64, arguments: &[Value]) -> Result<Value, Stopped> {
        let body = *self.bodies.get(&function).ok_or(Stopped)?;
        if self.depth >= DEEPEST {
            return Err(Stopped);
        }
        let mut vars = HashMap::new();
        for (v, a) in body.param_vars.iter().zip(arguments) {
            if let (Some(v), Some(a)) = (v, a) {
                vars.insert(*v, Bits::from(Some(*a)).cut(body.func.vars[*v].size));
            }
        }
        self.depth += 1;
        let result = self.run(&body.func, 0, vars);
        self.depth -= 1;
        result
    }

    /// Computes from the start of a block, where the values given are known.
    pub fn run(&mut self, func: &Func, start: BlockId, mut vars: HashMap<VarId, Bits>) -> Result<Value, Stopped> {
        let mut at = start;
        loop {
            let block = &func.blocks[at];
            for s in &block.stmts {
                match s {
                    Stmt::Assign(v, e, _) => {
                        let x = self.bits(e, func, &vars)?;
                        vars.insert(*v, x.cut(func.vars[*v].size));
                    }
                    Stmt::Store { addr, size, value, .. } => {
                        let to = self.value(addr, func, &vars)?;
                        let value = self.value(value, func, &vars)?;
                        if let Some(to) = to {
                            self.write(to, *size, value);
                        }
                    }
                    Stmt::Eval(e, _) => {
                        self.value(e, func, &vars)?;
                    }
                    Stmt::Asm(..) => return Err(Stopped),
                }
            }
            at = match &block.term {
                Term::Jump(t) | Term::Try(t, _) | Term::Covered { body: t, .. } => *t,
                Term::Branch(c, yes, no) => if self.value(c, func, &vars)?.ok_or(Stopped)? != 0 { *yes } else { *no },
                Term::Switch(e, cases, default) => {
                    let value = self.value(e, func, &vars)?.ok_or(Stopped)?;
                    let value = sign_extend(value, func.size_of(e));
                    cases.iter().find(|c| c.0 == value).map_or(*default, |c| c.1)
                }
                Term::Return(values) => {
                    return values.first().map_or(Ok(None), |e| self.value(e, func, &vars));
                }
                Term::Stop => return Err(Stopped),
            };
            self.step()?;
        }
    }

    fn step(&mut self) -> Result<(), Stopped> {
        self.left = self.left.checked_sub(1).ok_or(Stopped)?;
        Ok(())
    }

    fn value(&mut self, e: &Expr, func: &Func, vars: &HashMap<VarId, Bits>) -> Result<Value, Stopped> {
        Ok(self.bits(e, func, vars)?.all(func.size_of(e)))
    }

    fn bits(&mut self, e: &Expr, func: &Func, vars: &HashMap<VarId, Bits>) -> Result<Bits, Stopped> {
        self.step()?;
        let size = func.size_of(e);
        let found = match e {
            Expr::Const(v, _) | Expr::Addr(v) => Some(*v),
            Expr::Var(v) => return Ok(vars.get(v).copied().unwrap_or(Bits::NONE)),
            Expr::Stack(k) => Some(self.frame().wrapping_add(*k as u64)),
            Expr::Load { addr, size, .. } => {
                let from = self.value(addr, func, vars)?;
                from.and_then(|from| self.read(from, *size))
            }
            Expr::Un(op, size, a) => {
                let a = self.value(a, func, vars)?;
                a.and_then(|a| one(*op, *size, a))
            }
            Expr::Bin(Bin::LogAnd, _, a, b) => match self.value(a, func, vars)? {
                Some(0) => Some(0),
                known => self.value(b, func, vars)?.and_then(|b| if b == 0 { Some(0) } else { known.map(|_| 1) }),
            },
            Expr::Bin(Bin::LogOr, _, a, b) => match self.value(a, func, vars)? {
                Some(0) => self.value(b, func, vars)?.map(|b| u64::from(b != 0)),
                Some(_) => Some(1),
                None => self.value(b, func, vars)?.filter(|b| *b != 0).map(|_| 1),
            },
            Expr::Bin(op @ (Bin::And | Bin::Or | Bin::Xor), _, a, b) => {
                let (a, b) = (self.bits(a, func, vars)?, self.bits(b, func, vars)?);
                return Ok(mix(*op, a, b).cut(size));
            }
            Expr::Bin(op @ (Bin::Shl | Bin::Shr), size, a, b) => {
                let (a, n) = (self.bits(a, func, vars)?.cut(*size), self.value(b, func, vars)?);
                return Ok(n.map_or(Bits::NONE, |n| shift(*op, *size, a, n)).cut(*size));
            }
            Expr::Bin(op @ (Bin::Add | Bin::Sub | Bin::Mul), size, a, b) => {
                let (a, b) = (self.bits(a, func, vars)?, self.bits(b, func, vars)?);
                // Carries go up: the low bits only depend on the low bits.
                let low = (a.known & b.known & mask(*size)).trailing_ones();
                let known = if low >= 64 { u64::MAX } else { (1 << low) - 1 };
                let value = two(*op, *size, a.value, b.value).unwrap_or(0);
                return Ok(Bits { value, known }.cut(*size));
            }
            Expr::Bin(op, size, a, b) => {
                let (x, y) = (self.value(a, func, vars)?, self.value(b, func, vars)?);
                match (x, y) {
                    (Some(x), Some(y)) => two(*op, *size, x, y),
                    _ => None,
                }
            }
            Expr::Cast(op @ (Cast::Zext | Cast::Trunc), from, to, a) => {
                let kept = if *op == Cast::Zext { *from } else { *to };
                return Ok(self.bits(a, func, vars)?.cut(kept));
            }
            Expr::Cast(op, from, _, a) => {
                let a = self.value(a, func, vars)?;
                a.and_then(|a| match op {
                    Cast::Sext => Some(sign_extend(a, *from) as u64),
                    _ => None,
                })
            }
            Expr::Select(c, a, b, _) => match self.value(c, func, vars)? {
                Some(0) => return self.bits(b, func, vars),
                Some(_) => return self.bits(a, func, vars),
                None => None,
            },
            Expr::Call(c) => {
                let mut values = Vec::new();
                for a in &c.args {
                    values.push(self.value(a, func, vars)?);
                }
                match &c.callee {
                    Callee::Address(a) if self.bodies.contains_key(a) => self.call(*a, &values)?,
                    Callee::Import(name) => self.library(name, &values),
                    _ => None,
                }
            }
            Expr::Float(..) | Expr::Flags { .. } | Expr::Cond(..) | Expr::Unknown(..) | Expr::Thread(_) | Expr::Text(_) => None,
        };
        Ok(Bits::from(found).cut(size))
    }

    pub fn read(&self, from: u64, size: u8) -> Value {
        let mut out = 0;
        for i in (0..u64::from(size.min(8))).rev() {
            out = out << 8 | u64::from(self.byte(from.wrapping_add(i))?);
        }
        Some(out)
    }

    fn byte(&self, at: u64) -> Option<u8> {
        match self.memory.get(&at) {
            Some(b) => *b,
            None => self.image.read_uint(at, 1).map(|b| b as u8),
        }
    }

    pub fn write(&mut self, to: u64, size: u8, value: Value) {
        for i in 0..u64::from(size) {
            self.memory.insert(to.wrapping_add(i), value.filter(|_| i < 8).map(|v| (v >> (8 * i)) as u8));
        }
    }

    fn copy(&mut self, to: u64, from: u64, count: u64) {
        let bytes: Vec<Option<u8>> = (0..count.min(LARGEST)).map(|i| self.byte(from.wrapping_add(i))).collect();
        self.memory.extend(bytes.into_iter().enumerate().map(|(i, b)| (to.wrapping_add(i as u64), b)));
    }

    /// Letters before the final zero.
    fn length(&self, text: u64, size: u8) -> Value {
        let letter = |i: u64| self.read(text.wrapping_add(i * u64::from(size)), size);
        let mut n = 0;
        while letter(n)? != 0 {
            n += 1;
            if n > LARGEST {
                return None;
            }
        }
        Some(n)
    }

    /// The few functions of libraries that handle texts and memory. The others
    /// have an unknown result.
    fn library(&mut self, name: &str, values: &[Value]) -> Value {
        let value = |i: usize| values.get(i).copied().flatten();
        let wide = if self.image.abi.is_win64() || self.image.format == crate::image::Format::Pe { 2 } else { 4 };
        match name {
            "strlen" | "lstrlenA" => self.length(value(0)?, 1),
            "wcslen" | "lstrlenW" => self.length(value(0)?, wide),
            "memcpy" | "memmove" | "memcpy_chk" | "__memcpy_chk" | "RtlMoveMemory" => {
                self.copy(value(0)?, value(1)?, value(2)?);
                value(0)
            }
            "strcpy" | "lstrcpyA" | "strcat" | "lstrcatA" => {
                let (to, from) = (value(0)?, value(1)?);
                let after = if name.contains("cat") { self.length(to, 1)? } else { 0 };
                self.copy(to + after, from, self.length(from, 1)? + 1);
                Some(to)
            }
            "memset" => {
                let (to, count) = (value(0)?, value(2)?);
                let byte = value(1).map(|b| b as u8);
                self.memory.extend((0..count.min(LARGEST)).map(|i| (to.wrapping_add(i), byte)));
                Some(to)
            }
            "bgh_fill16" | "bgh_fill32" | "bgh_fill64" => {
                let size = if name.ends_with("16") { 2 } else if name.ends_with("32") { 4 } else { 8 };
                for i in 0..value(2)?.min(LARGEST) / u64::from(size) {
                    self.write(value(0)? + i * u64::from(size), size, value(1));
                }
                None
            }
            "malloc" | "_Znwm" | "_Znam" | "_Znwj" | "_Znaj" => self.reserve(value(0)?, false),
            "calloc" => self.reserve(value(0)?.checked_mul(value(1)?)?, true),
            "LocalAlloc" | "GlobalAlloc" => self.reserve(value(1)?, true),
            "HeapAlloc" => self.reserve(value(2)?, true),
            "VirtualAlloc" => self.reserve(value(1)?, true),
            _ => {
                let (left, bits) = match (name.strip_prefix("bgh_rol"), name.strip_prefix("bgh_ror")) {
                    (Some(bits), _) => (Bin::Rol, bits),
                    (_, Some(bits)) => (Bin::Ror, bits),
                    _ => return None,
                };
                two(left, bits.parse::<u8>().ok()? / 8, value(0)?, value(1)?)
            }
        }
    }

    fn reserve(&mut self, size: u64, zero: bool) -> Value {
        let at = self.heap;
        self.heap += size.min(LARGEST).next_multiple_of(16) + 16;
        if zero {
            self.memory.extend((0..size.min(LARGEST)).map(|i| (at + i, Some(0))));
        }
        Some(at)
    }
}

fn one(op: Un, size: u8, a: u64) -> Value {
    let bits = 8 * u32::from(size);
    let a = a & mask(size);
    match op {
        Un::Neg => Some(a.wrapping_neg()),
        Un::Not => Some(!a),
        Un::LogNot => Some(u64::from(a == 0)),
        Un::Bswap => Some(a.swap_bytes() >> (64 - bits)),
        Un::Popcount => Some(a.count_ones().into()),
        _ => None,
    }
}

fn mix(op: Bin, a: Bits, b: Bits) -> Bits {
    match op {
        Bin::And => Bits { value: a.value & b.value, known: a.known & b.known | a.zeros() | b.zeros() },
        Bin::Or => {
            let ones = a.known & a.value | b.known & b.value;
            Bits { value: ones, known: a.known & b.known | ones }
        }
        _ => Bits { value: a.value ^ b.value, known: a.known & b.known },
    }
}

/// The bits that a shift brings in are zeros.
fn shift(op: Bin, size: u8, a: Bits, n: u64) -> Bits {
    let move_by = |v: u64| fold(op, size, v & mask(size), n);
    match (move_by(a.value), move_by(!a.known)) {
        (Some(value), Some(unknown)) => Bits { value, known: !unknown },
        _ => Bits::NONE,
    }
}

fn two(op: Bin, size: u8, a: u64, b: u64) -> Value {
    let (a, b) = (a & mask(size), b & mask(size));
    let bits = u64::from(size) * 8;
    let n = b % bits.max(1);
    match op {
        Bin::Rol | Bin::Ror if n == 0 => Some(a),
        Bin::Rol => Some(a << n | a >> (bits - n)),
        Bin::Ror => Some(a >> n | a << (bits - n)),
        Bin::UMulHigh => Some(((u128::from(a) * u128::from(b)) >> bits) as u64),
        Bin::SMulHigh => Some(((i128::from(sign_extend(a, size)) * i128::from(sign_extend(b, size))) >> bits) as u64),
        _ => fold(op, size, a, b),
    }
}
