//! Translates instructions into the intermediate representation.
//!
//! At this stage variables 0 to `LOCATIONS` are the registers themselves.
//! Later steps give each assignment its own variable.

use super::arm64::select;
use super::ir::*;
use super::pairs::{high_half, Half};
use super::recent::UPPER;
use crate::image::{Arch, Format, Image};
use crate::x64::*;
use std::collections::BTreeMap;

pub struct Lifter<'a> {
    pub func: &'a mut Func,
    pub stmts: Vec<Stmt>,
    pub(super) at: u64,
    /// Used to tell addresses from numbers in 32-bit code.
    image: Option<&'a Image>,
    /// Constants of the current instruction may be addresses.
    addresses: bool,
    /// Same for the end of the last object of a section.
    compares_now: bool,
    /// The instruction only gives a value to a register.
    sets_register: bool,
    pub(super) program: Option<&'a Image>,
    /// Number of values on the x87 stack.
    pub depth: u8,
    /// How the x87 unit rounds, when it is not to the nearest.
    pub(super) rounds: Option<Un>,
    /// What each instruction that changes the rounding sets.
    pub rounding: BTreeMap<u64, Un>,
    /// Values whose comparison is in the x87 status word.
    pub(super) compared: Option<(Expr, Expr)>,
    /// First half of a 64-bit operation in 32-bit code.
    pub(super) half: Option<Half>,
    pub(super) negated: Option<Half>,
    /// ARM64 register whose bytes hold counts of bits, and the two halves
    /// that were counted.
    pub(super) counted: Option<(u8, Expr, Expr)>,
    /// What a vector register held before the current instruction, by halves.
    pub(super) before: Vec<Expr>,
    /// The function is for a processor where `tzcnt` is not another name for
    /// `bsf`: it gives the size of the number for zero.
    pub counts_zero: bool,
    /// The next instructions test whether a value is below another.
    pub compares: bool,
}

fn reg(num: u8) -> Expr {
    Expr::Var(num as usize)
}

/// How a block ends, before block numbers are known.
pub enum Flow {
    Next,
    Jump(Option<u64>, Option<Expr>),
    Branch(Expr, u64),
    Call(Option<u64>, Option<Expr>),
    Return,
    Stop,
}

/// Whether an address belongs to the program. Loops can count up to the end of
/// an array, or from there, and the last array ends where its section does.
fn in_section(image: &Image, address: u64, or_ends: bool) -> bool {
    let ends = || image.section_at(address.wrapping_sub(1)).is_some_and(|s| !s.exec && s.addr + s.size == address);
    image.section_at(address).is_some() || or_ends && ends()
}

impl<'a> Lifter<'a> {
    pub fn new(func: &'a mut Func) -> Self {
        Lifter {
            func,
            stmts: Vec::new(),
            at: 0,
            image: None,
            addresses: false,
            compares_now: false,
            sets_register: false,
            program: None,
            depth: 0,
            rounds: None,
            rounding: BTreeMap::new(),
            compared: None,
            half: None,
            negated: None,
            counted: None,
            before: Vec::new(),
            counts_zero: false,
            compares: false,
        }
    }

    /// Shows constants that are addresses of this program as such.
    pub fn with_image(self, image: &'a Image) -> Self {
        // Below 64 KiB, small numbers would look like addresses. Programs that can
        // be anywhere in memory start there.
        Lifter { program: Some(image), image: Some(image).filter(|i| i.arch != Arch::Arm64 && i.base >= 0x1_0000), ..self }
    }

    /// Another result of a call, as the bits that its register has.
    pub fn result(&mut self, site: u64, e: super::signature::Extra) -> Expr {
        let v = self.other_result(site, e);
        let bits = if e.float() { Expr::cast(Cast::FloatToBits, e.size, e.size, Expr::Var(v)) } else { Expr::Var(v) };
        Expr::cast(Cast::Zext, e.size, 8, bits)
    }

    /// The variable that receives another result of a call.
    pub fn other_result(&mut self, site: u64, e: super::signature::Extra) -> VarId {
        let v = self.func.new_var(e.size, Origin::Temp);
        self.func.vars[v].float = e.float();
        let call = Call { site, callee: Callee::Result(e.register), args: Vec::new(), types: Vec::new(), guessed_from: 0, size: e.size, float: e.float(), result: None };
        self.stmts.push(Stmt::Assign(v, Expr::Call(Box::new(call)), Origins::default()));
        v
    }

    /// A constant, or the address it stands for.
    fn constant(&self, value: i64, size: u8) -> Expr {
        let address = value as u64 & mask(size);
        // Setting 32 bits of a register clears the others, which is shorter.
        let fits = size == self.func.word || size == 4 && self.sets_register;
        match self.image {
            Some(i) if self.addresses && fits && in_section(i, address, self.compares_now) => Expr::Addr(address),
            _ => Expr::int(value as u64, size),
        }
    }

    pub(super) fn temp(&mut self, value: Expr) -> Expr {
        if matches!(value, Expr::Const(..) | Expr::Addr(_)) {
            return value;
        }
        let size = self.func.size_of(&value);
        let v = self.func.new_var(size, Origin::Temp);
        self.stmts.push(Stmt::Assign(v, value, Origins::default()));
        Expr::Var(v)
    }

    pub(super) fn set(&mut self, location: usize, value: Expr) {
        self.stmts.push(Stmt::Assign(location, value, Origins::default()));
    }

    pub(super) fn address(&self, m: &Mem) -> Expr {
        if m.segment.is_some() {
            let plain = Mem { segment: None, rip: false, ..*m };
            let offset = if m.base.is_none() && m.index.is_none() { self.word(m.disp as u64) } else { self.address(&plain) };
            let thread = Expr::Thread(self.func.word);
            return if offset.is_const(0) { thread } else { self.after(thread, offset) };
        }
        if m.rip {
            return Expr::Addr(m.disp as u64);
        }
        let mut parts = Vec::new();
        if let Some(b) = m.base {
            parts.push(reg(b));
        }
        if let Some(i) = m.index {
            let scaled = Expr::bin(Bin::Mul, self.func.word, reg(i), self.word(u64::from(m.scale)));
            parts.push(if m.scale == 1 { reg(i) } else { scaled });
        }
        if m.disp != 0 || parts.is_empty() {
            parts.push(match self.image {
                Some(i) if in_section(i, m.disp as u64 & mask(self.func.word), m.index.is_some()) => Expr::Addr(m.disp as u64 & mask(self.func.word)),
                _ => self.word(m.disp as u64),
            });
        }
        parts.into_iter().reduce(|a, b| self.after(a, b)).unwrap_or(self.word(0))
    }

    /// `address + bytes`.
    pub(super) fn after(&self, address: Expr, bytes: Expr) -> Expr {
        Expr::bin(Bin::Add, self.func.word, address, bytes)
    }

    pub(super) fn word(&self, value: u64) -> Expr {
        Expr::int(value, self.func.word)
    }

    /// Changes the stack pointer.
    pub fn move_stack(&mut self, bytes: i64) {
        let (op, distance) = if bytes < 0 { (Bin::Sub, -bytes) } else { (Bin::Add, bytes) };
        let distance = self.word(distance as u64);
        self.set(RSP as usize, Expr::bin(op, self.func.word, reg(RSP), distance));
    }

    pub fn push_word(&mut self, value: Expr) {
        let size = self.func.word;
        self.move_stack(-i64::from(size));
        self.stmts.push(Stmt::Store { addr: reg(RSP), size, float: false, value, from: Origins::default() });
    }

    fn read_reg(&self, r: &Reg) -> Expr {
        let word = self.func.word;
        match r.class {
            RegClass::Gp => Expr::cast(Cast::Trunc, word, r.size, reg(r.num)),
            RegClass::GpHigh => {
                let shifted = Expr::bin(Bin::Shr, word, reg(r.num), Expr::int(8, word));
                Expr::cast(Cast::Trunc, word, 1, shifted)
            }
            _ => Expr::Unknown(r.size, 0),
        }
    }

    pub(super) fn read(&mut self, o: &Operand, size: u8) -> Expr {
        match o {
            Operand::Reg(r) => self.read_reg(r),
            Operand::Mem(m) if m.segment.is_some() => {
                let word = self.func.word;
                let windows = self.program.is_some_and(|p| p.format == Format::Pe);
                let fixed = m.base.is_none() && m.index.is_none() && m.size == word;
                // The data starts with its own address, or has it at a known place.
                let itself = if !windows { 0 } else if word == 8 { 0x30 } else { 0x18 };
                if fixed && m.disp == itself {
                    Expr::Thread(word)
                } else if fixed && !windows && m.disp == if word == 8 { 0x28 } else { 0x14 } {
                    Expr::Unknown(word, STACK_GUARD)
                } else {
                    Expr::load(self.address(m), m.size)
                }
            }
            Operand::Mem(m) => Expr::load(self.address(m), m.size),
            Operand::Imm(v) => self.constant(*v, size),
            Operand::Target(t) => Expr::Addr(*t),
        }
    }

    fn write_reg(&mut self, r: &Reg, value: Expr) {
        let n = r.num as usize;
        let word = self.func.word;
        let merged = |keep: u64, value: Expr| {
            Expr::bin(Bin::Or, word, Expr::bin(Bin::And, word, reg(r.num), Expr::int(keep, word)), value)
        };
        let value = match (r.class, r.size) {
            (RegClass::Gp, s) if s == word => value,
            (RegClass::Gp, 4) if matches!(value, Expr::Addr(_)) => value,
            // Writing 32 bits clears the upper half.
            (RegClass::Gp, 4) => Expr::cast(Cast::Zext, 4, 8, value),
            (RegClass::Gp, s) => merged(!mask(s), Expr::cast(Cast::Zext, s, word, value)),
            (RegClass::GpHigh, _) => {
                let wide = Expr::cast(Cast::Zext, 1, word, value);
                merged(!0xff00, Expr::bin(Bin::Shl, word, wide, Expr::int(8, word)))
            }
            _ => return,
        };
        self.set(n, value);
    }

    pub(super) fn write(&mut self, o: &Operand, value: Expr) {
        match o {
            Operand::Reg(r) => self.write_reg(r, value),
            Operand::Mem(m) => {
                let addr = self.address(m);
                self.stmts.push(Stmt::Store { addr, size: m.size, float: false, value, from: Origins::default() });
            }
            _ => {}
        }
    }

    /// The constant that the code just put on the stack: compilers write
    /// `push 8` and `pop eax` for a shorter `mov eax, 8`.
    fn pushed_constant(&self, size: u8) -> Option<Expr> {
        for s in self.stmts.iter().rev() {
            match s {
                Stmt::Store { addr: Expr::Var(v), value: value @ Expr::Const(..), size: s, .. } if *v == RSP as usize && *s == size => return Some(value.clone()),
                Stmt::Assign(v, e, _) if *v != RSP as usize && !e.has_call() => {}
                _ => return None,
            }
        }
        None
    }

    pub(super) fn flags(&mut self, op: FlagOp, size: u8, a: Expr, b: Expr, result: Expr) {
        self.half = None;
        let e = Expr::Flags { op, size, a: Box::new(a), b: Box::new(b), result: Box::new(result) };
        self.set(FLAGS, e);
    }

    pub(super) fn cond(&self, code: u8) -> Expr {
        Expr::Cond(code, Box::new(Expr::Var(FLAGS)))
    }

    fn untranslated(&mut self, i: &Insn) {
        self.stmts.push(Stmt::Asm(i.addr, i.to_string()));
        // Assume the destination register changed.
        if let Some(Operand::Reg(r)) = i.operands.first() {
            let n = r.num as usize;
            match r.class {
                RegClass::Gp | RegClass::GpHigh => self.set(n, Expr::Unknown(self.func.word, 0)),
                RegClass::Vector => {
                    self.set(VECTOR + n, Expr::Unknown(8, 0));
                    self.set(VECTOR_HIGH + n, Expr::Unknown(8, 0));
                    if i.name == "avx" || i.vex.is_some() {
                        self.set(VECTOR + UPPER + n, Expr::Unknown(8, 0));
                        self.set(VECTOR_HIGH + UPPER + n, Expr::Unknown(8, 0));
                    }
                }
                _ => {}
            }
        }
        if matches!(i.name, "cpuid" | "rdtsc" | "syscall" | "xlat" | "cmpxchg8b" | "lods") {
            for r in [RAX, RCX, RDX, RBX] {
                if i.name == "cpuid" || r == RAX || (r == RDX && i.name == "rdtsc") {
                    self.set(r as usize, Expr::Unknown(self.func.word, 0));
                }
            }
        }
        self.set(FLAGS, Expr::Unknown(1, 0));
    }

    pub fn insn(&mut self, i: &Insn) -> Flow {
        self.at = i.addr;
        if i.word != 0 {
            return self.arm64(i);
        }
        self.addresses = matches!(i.name, "mov" | "movabs" | "push" | "cmp" | "add" | "sub");
        self.compares_now = i.name == "cmp";
        self.sets_register = matches!(i.name, "mov" | "movabs") && matches!(i.operands.first(), Some(Operand::Reg(_)));
        let size = i.size;
        let op = |n: usize| i.operands.get(n).copied().unwrap_or(Operand::Imm(0));
        match i.name {
            "nop" | "endbr64" | "endbr32" | "pause" | "prefetch" | "fwait" | "cld" | "lfence" | "mfence" | "sfence" => {}
            "mov" | "movabs" => {
                if [op(0), op(1)].iter().any(|o| matches!(o, Operand::Reg(r) if !matches!(r.class, RegClass::Gp | RegClass::GpHigh)))
                {
                    self.untranslated(i);
                    return Flow::Next;
                }
                let v = self.read(&op(1), size);
                self.write(&op(0), v);
            }
            "lea" => {
                if let Operand::Mem(m) = op(1) {
                    let m = Mem { segment: None, ..m };
                    let a = Expr::cast(Cast::Trunc, self.func.word, size, self.address(&m));
                    self.write(&op(0), a);
                }
            }
            "movzx" | "movsx" | "movsxd" => {
                let from = match op(1) {
                    Operand::Reg(r) => r.size,
                    Operand::Mem(m) => m.size,
                    _ => size,
                };
                let v = self.read(&op(1), from);
                let kind = if i.name == "movzx" { Cast::Zext } else { Cast::Sext };
                self.write(&op(0), Expr::cast(kind, from, size, v));
            }
            "cdqe" | "cwde" | "cbw" => {
                let v = Expr::cast(Cast::Trunc, self.func.word, size / 2, reg(RAX));
                self.write_reg(&Reg { class: RegClass::Gp, num: RAX, size }, Expr::cast(Cast::Sext, size / 2, size, v));
            }
            "cqo" | "cdq" | "cwd" => {
                let v = Expr::cast(Cast::Trunc, self.func.word, size, reg(RAX));
                let sign = Expr::bin(Bin::Sar, size, v, Expr::int(u64::from(size) * 8 - 1, size));
                self.write_reg(&Reg { class: RegClass::Gp, num: RDX, size }, sign);
            }
            "xchg" => {
                let a = self.read(&op(0), size);
                let b = self.read(&op(1), size);
                let (a, b) = (self.temp(a), self.temp(b));
                self.write(&op(0), b);
                self.write(&op(1), a);
            }
            "push" => {
                let v = self.read(&op(0), size);
                let v = self.temp(v);
                self.move_stack(-i64::from(size));
                self.stmts.push(Stmt::Store { addr: reg(RSP), size, float: false, value: v, from: Origins::default() });
            }
            "pop" => {
                let v = self.pushed_constant(size).unwrap_or_else(|| self.temp(Expr::load(reg(RSP), size)));
                self.move_stack(i64::from(size));
                self.write(&op(0), v);
            }
            "leave" => {
                self.set(RSP as usize, reg(RBP));
                let word = self.func.word;
                self.set(RBP as usize, Expr::load(reg(RSP), word));
                self.move_stack(i64::from(word));
            }
            "add" | "sub" | "and" | "or" | "xor" | "adc" | "sbb" | "cmp" | "test" => self.arithmetic(i),
            "neg" if self.negated.is_some() && self.high_negation(i) => {}
            "inc" | "dec" | "neg" | "not" => {
                let a = self.read(&op(0), size);
                let a = self.temp(a);
                let one = Expr::int(1, size);
                let (value, kind, x, y) = match i.name {
                    "inc" => (Expr::bin(Bin::Add, size, a.clone(), one.clone()), FlagOp::Add, a, one),
                    "dec" => (Expr::bin(Bin::Sub, size, a.clone(), one.clone()), FlagOp::Sub, a, one),
                    "neg" => (Expr::un(Un::Neg, size, a.clone()), FlagOp::Sub, Expr::int(0, size), a),
                    _ => {
                        self.write(&op(0), Expr::un(Un::Not, size, a));
                        return Flow::Next;
                    }
                };
                let r = self.temp(value);
                self.write(&op(0), r.clone());
                self.flags(kind, size, x, y.clone(), r.clone());
                if i.name == "neg" && size == 4 && self.func.word == 4 {
                    self.half = Some(Half::Negated { low: y, high: None, result: r });
                }
            }
            "imul" | "mul" if i.operands.len() == 1 => {
                let a = Expr::cast(Cast::Trunc, self.func.word, size, reg(RAX));
                let b = self.read(&op(0), size);
                let (a, b) = (self.temp(a), self.temp(b));
                if size == 1 {
                    // The product goes to `ax`.
                    let (extend, kind) =
                        if i.name == "mul" { (Cast::Zext, FlagOp::UnsignedMul) } else { (Cast::Sext, FlagOp::SignedMul) };
                    let wide = |x: &Expr| Expr::cast(extend, 1, 2, x.clone());
                    let product = Expr::bin(Bin::Mul, 2, wide(&a), wide(&b));
                    self.write_reg(&Reg { class: RegClass::Gp, num: RAX, size: 2 }, product);
                    self.flags(kind, size, a, b, Expr::int(0, size));
                    return Flow::Next;
                }
                if size == 4 && self.func.word == 4 {
                    let (extend, kind) =
                        if i.name == "mul" { (Cast::Zext, FlagOp::UnsignedMul) } else { (Cast::Sext, FlagOp::SignedMul) };
                    let wide = |x: &Expr| Expr::cast(extend, 4, 8, x.clone());
                    let w = self.temp(Expr::bin(Bin::Mul, 8, wide(&a), wide(&b)));
                    self.set(RAX as usize, Expr::cast(Cast::Trunc, 8, 4, w.clone()));
                    self.set(RDX as usize, high_half(w));
                    self.flags(kind, size, a, b, Expr::int(0, size));
                    return Flow::Next;
                }
                let high = if i.name == "mul" { Bin::UMulHigh } else { Bin::SMulHigh };
                let gp = |num| Reg { class: RegClass::Gp, num, size };
                self.write_reg(&gp(RAX), Expr::bin(Bin::Mul, size, a.clone(), b.clone()));
                self.write_reg(&gp(RDX), Expr::bin(high, size, a.clone(), b.clone()));
                let kind = if i.name == "mul" { FlagOp::UnsignedMul } else { FlagOp::SignedMul };
                self.flags(kind, size, a, b, Expr::int(0, size));
            }
            "imul" => {
                let (x, y) = if i.operands.len() == 3 { (op(1), op(2)) } else { (op(0), op(1)) };
                let a = self.read(&x, size);
                let b = self.read(&y, size);
                let (a, b) = (self.temp(a), self.temp(b));
                self.write(&op(0), Expr::bin(Bin::Mul, size, a.clone(), b.clone()));
                self.flags(FlagOp::SignedMul, size, a, b, Expr::int(0, size));
            }
            "div" | "idiv" => {
                if size == 1 {
                    // Divides `ax`: the result goes to `al`, and the rest to `ah`.
                    let signed = i.name == "idiv";
                    let (div, rem) = if signed { (Bin::SDiv, Bin::SRem) } else { (Bin::UDiv, Bin::URem) };
                    let a = self.temp(Expr::cast(Cast::Trunc, self.func.word, 2, reg(RAX)));
                    let b = self.read(&op(0), 1);
                    let b = self.temp(Expr::cast(if signed { Cast::Sext } else { Cast::Zext }, 1, 2, b));
                    let low = Expr::bin(Bin::And, 2, Expr::bin(div, 2, a.clone(), b.clone()), Expr::int(0xff, 2));
                    let high = Expr::bin(Bin::Shl, 2, Expr::bin(rem, 2, a, b), Expr::int(8, 2));
                    self.write_reg(&Reg { class: RegClass::Gp, num: RAX, size: 2 }, Expr::bin(Bin::Or, 2, low, high));
                    self.set(FLAGS, Expr::Unknown(1, 0));
                    return Flow::Next;
                }
                // Compilers always extend the dividend first, so rdx only repeats the sign.
                let a = self.temp(Expr::cast(Cast::Trunc, self.func.word, size, reg(RAX)));
                let b = self.read(&op(0), size);
                let b = self.temp(b);
                let signed = i.name == "idiv";
                let (div, rem) = if signed { (Bin::SDiv, Bin::SRem) } else { (Bin::UDiv, Bin::URem) };
                let gp = |num| Reg { class: RegClass::Gp, num, size };
                self.write_reg(&gp(RAX), Expr::bin(div, size, a.clone(), b.clone()));
                self.write_reg(&gp(RDX), Expr::bin(rem, size, a, b));
                self.set(FLAGS, Expr::Unknown(1, 0));
            }
            "shl" | "shr" | "sar" if self.completes_shift(i) => {}
            "shl" | "shr" | "sar" | "rol" | "ror" => {
                let a = self.read(&op(0), size);
                let count = self.read(&op(1), 1);
                // The processor only uses the low bits of the count.
                let count = match count {
                    Expr::Const(c, _) => Expr::int(c & if size == 8 { 63 } else { 31 }, size),
                    e => {
                        let wide = Expr::cast(Cast::Zext, 1, size, e);
                        Expr::bin(Bin::And, size, wide, Expr::int(if size == 8 { 63 } else { 31 }, size))
                    }
                };
                let kind = match i.name {
                    "shl" => Bin::Shl,
                    "shr" => Bin::Shr,
                    "sar" => Bin::Sar,
                    "rol" => Bin::Rol,
                    _ => Bin::Ror,
                };
                let r = self.temp(Expr::bin(kind, size, a, count));
                self.write(&op(0), r.clone());
                self.flags(FlagOp::Result, size, r.clone(), Expr::int(0, size), r);
            }
            "shld" | "shrd" if size == 4 && self.func.word == 4 => self.double_shift(i),
            "shld" | "shrd" => {
                let bits = u64::from(size) * 8;
                let (first, second) = if i.name == "shld" { (Bin::Shl, Bin::Shr) } else { (Bin::Shr, Bin::Shl) };
                let a = self.read(&op(0), size);
                let b = self.read(&op(1), size);
                let (x, y) = match op(2) {
                    Operand::Imm(c) if c > 0 && (c as u64) < bits => {
                        let count = c as u64;
                        (Expr::bin(first, size, a, Expr::int(count, size)), Expr::bin(second, size, b, Expr::int(bits - count, size)))
                    }
                    Operand::Reg(_) if size >= 4 => {
                        let count = self.read(&op(2), 1);
                        let count = self.temp(Expr::bin(Bin::And, size, Expr::cast(Cast::Zext, 1, size, count), Expr::int(bits - 1, size)));
                        // In two steps, because the count can be zero.
                        let once = Expr::bin(second, size, b, Expr::int(1, size));
                        let others = Expr::bin(Bin::Xor, size, count.clone(), Expr::int(bits - 1, size));
                        (Expr::bin(first, size, a, count), Expr::bin(second, size, once, others))
                    }
                    _ => {
                        self.untranslated(i);
                        return Flow::Next;
                    }
                };
                self.write(&op(0), Expr::bin(Bin::Or, size, x, y));
                self.set(FLAGS, Expr::Unknown(1, 0));
            }
            "bt" if !matches!((op(0), op(1)), (Operand::Mem(_), Operand::Reg(_))) => {
                let a = self.read(&op(0), size);
                let b = self.read(&op(1), size);
                let b = Expr::bin(Bin::And, size, b, Expr::int(u64::from(size) * 8 - 1, size));
                let bit = Expr::bin(Bin::And, size, Expr::bin(Bin::Shr, size, a, b), Expr::int(1, size));
                let bit = self.temp(bit);
                self.flags(FlagOp::Bit, size, bit.clone(), Expr::int(0, size), bit);
            }
            "bts" | "btr" | "btc" if !matches!((op(0), op(1)), (Operand::Mem(_), Operand::Reg(_))) => {
                let a = self.read(&op(0), size);
                let a = self.temp(a);
                let b = self.read(&op(1), size);
                let b = self.temp(Expr::bin(Bin::And, size, b, Expr::int(u64::from(size) * 8 - 1, size)));
                let bit = Expr::bin(Bin::And, size, Expr::bin(Bin::Shr, size, a.clone(), b.clone()), Expr::int(1, size));
                let bit = self.temp(bit);
                let one = Expr::bin(Bin::Shl, size, Expr::int(1, size), b);
                let result = match i.name {
                    "bts" => Expr::bin(Bin::Or, size, a, one),
                    "btc" => Expr::bin(Bin::Xor, size, a, one),
                    _ => Expr::bin(Bin::And, size, a, Expr::un(Un::Not, size, one)),
                };
                self.write(&op(0), result);
                self.flags(FlagOp::Bit, size, bit.clone(), Expr::int(0, size), bit);
            }
            "set" => {
                let c = self.cond(i.cond.unwrap_or(0));
                self.write(&op(0), c);
            }
            "cmov" => {
                let c = self.cond(i.cond.unwrap_or(0));
                let yes = self.read(&op(1), size);
                let yes = self.temp(yes);
                let no = self.read(&op(0), size);
                self.write(&op(0), Expr::Select(Box::new(c), Box::new(yes), Box::new(no), size));
            }
            "bswap" | "popcnt" | "tzcnt" | "bsf" | "bsr" => {
                let source = if i.name == "bswap" { op(0) } else { op(1) };
                let a = self.read(&source, size);
                let kind = match i.name {
                    "bswap" => Un::Bswap,
                    "popcnt" => Un::Popcount,
                    "bsr" => Un::HighestBit,
                    _ => Un::TrailingZeros,
                };
                let a = self.temp(a);
                let value = match i.name {
                    // Shown with the function that accepts zero.
                    "tzcnt" if self.counts_zero => Expr::un(Un::LeadingZeros, size, Expr::un(Un::ReverseBits, size, a.clone())),
                    _ => Expr::un(kind, size, a.clone()),
                };
                if i.name == "tzcnt" && self.counts_zero {
                    let count = self.temp(value);
                    self.write(&op(0), count.clone());
                    self.flags(FlagOp::Zeros, size, count, a, Expr::int(0, size));
                    return Flow::Next;
                }
                self.write(&op(0), value);
                self.flags(FlagOp::Logic, size, a.clone(), a.clone(), a);
            }
            "xadd" if matches!(op(1), Operand::Reg(_)) => {
                let old = self.read(&op(0), size);
                let add = self.read(&op(1), size);
                let (old, add) = (self.temp(old), self.temp(add));
                let sum = self.temp(Expr::bin(Bin::Add, size, old.clone(), add.clone()));
                self.write(&op(0), sum.clone());
                self.write(&op(1), old.clone());
                self.flags(FlagOp::Add, size, old, add, sum);
            }
            "rcr" if matches!(op(1), Operand::Imm(1)) => {
                let a = self.read(&op(0), size);
                let carry = Expr::cast(Cast::Zext, 1, size, self.cond(2));
                let high = Expr::bin(Bin::Shl, size, carry, Expr::int(u64::from(size) * 8 - 1, size));
                let half = Expr::bin(Bin::Shr, size, a, Expr::int(1, size));
                let value = self.temp(Expr::bin(Bin::Or, size, high, half));
                self.write(&op(0), value);
                self.set(FLAGS, Expr::Unknown(1, 0));
            }
            "cmpxchg" => {
                let old = self.read(&op(0), size);
                let old = self.temp(old);
                let wanted = Reg { class: RegClass::Gp, num: RAX, size };
                let wanted_value = self.read_reg(&wanted);
                let expected = self.temp(wanted_value);
                let new = self.read(&op(1), size);
                let same = Expr::bin(Bin::Eq, size, expected.clone(), old.clone());
                let value = self.temp(select(same, new, old.clone(), size));
                self.write(&op(0), value);
                self.write_reg(&wanted, old.clone());
                let difference = Expr::bin(Bin::Sub, size, expected.clone(), old.clone());
                self.flags(FlagOp::Sub, size, expected, old, difference);
            }
            "stos" | "movs" => self.string(i),
            "j" => {
                let c = self.cond(i.cond.unwrap_or(0));
                return Flow::Branch(c, i.target().unwrap_or(0));
            }
            "jmp" => {
                if let Some(t) = i.target() {
                    return Flow::Jump(Some(t), None);
                }
                let e = self.read(&op(0), size);
                let e = self.temp(e);
                return Flow::Jump(None, Some(e));
            }
            "call" => {
                if let Some(t) = i.target() {
                    return Flow::Call(Some(t), None);
                }
                let e = self.read(&op(0), size);
                let e = self.temp(e);
                return Flow::Call(None, Some(e));
            }
            "ret" => return Flow::Return,
            // Only the system can use `hlt`, so a program that has it wants to stop.
            "ud2" | "hlt" => {
                self.intrinsic("bgh_trap", Vec::new());
                return Flow::Stop;
            }
            "int3" => {
                self.stmts.push(Stmt::Asm(i.addr, i.to_string()));
                return Flow::Stop;
            }
            "sahf" => match self.compared.clone() {
                Some((a, b)) => self.flags(FlagOp::Float, 8, a, b, Expr::int(0, 1)),
                // After a remainder, the flags say whether it is complete: it always is.
                None => self.flags(FlagOp::Logic, 1, Expr::int(1, 1), Expr::int(1, 1), Expr::int(1, 1)),
            },
            name if name.starts_with('f') && self.x87(i) => {}
            _ => {
                let old = i.vex.is_none() && (self.vector(i) || self.packed(i));
                if !old && !self.recent(i) {
                    self.untranslated(i);
                }
            }
        }
        Flow::Next
    }

    fn arithmetic(&mut self, i: &Insn) {
        let size = i.size;
        let (x, y) = (i.operands[0], i.operands[1]);
        // `xor eax, eax` and `sub eax, eax` are the usual ways to write zero.
        if x == y && matches!(i.name, "xor" | "sub") && matches!(x, Operand::Reg(_)) {
            let zero = Expr::int(0, size);
            self.write(&x, zero.clone());
            return self.flags(FlagOp::Logic, size, zero.clone(), zero.clone(), zero);
        }
        let a = self.read(&x, size);
        let b = self.read(&y, size);
        let (a, b) = (self.temp(a), self.temp(b));
        let bin = |op| Expr::bin(op, size, a.clone(), b.clone());
        match i.name {
            "cmp" => {
                let difference = bin(Bin::Sub);
                self.flags(FlagOp::Sub, size, a.clone(), b.clone(), difference);
                if size == 4 && self.func.word == 4 {
                    self.half = Some(Half::Sum { op: Bin::Sub, a, b, result: None });
                }
            }
            "test" => {
                let r = bin(Bin::And);
                self.flags(FlagOp::Logic, size, r.clone(), Expr::int(0, size), r);
            }
            "adc" | "sbb" if size == 4 && x != y && self.high_sum(i, &a, &b) => {}
            "adc" | "sbb" => {
                let carry = Expr::cast(Cast::Zext, 1, size, self.cond(2));
                let op = if i.name == "adc" { Bin::Add } else { Bin::Sub };
                // `sbb x, x` only depends on the carry.
                let base = if i.name == "sbb" && x == y { Expr::int(0, size) } else { bin(op) };
                let r = Expr::bin(op, size, base, carry);
                let r = self.temp(r);
                self.write(&x, r.clone());
                self.flags(FlagOp::Result, size, r.clone(), Expr::int(0, size), r);
            }
            name => {
                let (op, flag) = match name {
                    "add" => (Bin::Add, FlagOp::Add),
                    "sub" => (Bin::Sub, FlagOp::Sub),
                    "and" => (Bin::And, FlagOp::Logic),
                    "or" => (Bin::Or, FlagOp::Logic),
                    _ => (Bin::Xor, FlagOp::Logic),
                };
                let r = bin(op);
                let r = self.temp(r);
                self.write(&x, r.clone());
                self.flags(flag, size, a.clone(), b.clone(), r.clone());
                if size == 4 && self.func.word == 4 && matches!(op, Bin::Add | Bin::Sub) {
                    self.half = Some(Half::Sum { op, a, b, result: Some(r) });
                }
            }
        }
    }

    /// `rep stos` and `rep movs` become `memset` and `memcpy`.
    fn string(&mut self, i: &Insn) {
        let size = u64::from(i.size);
        let repeated = i.repeat == Repeat::Rep;
        let bytes = if repeated {
            let count = self.temp(reg(RCX));
            self.temp(Expr::bin(Bin::Mul, self.func.word, count, self.word(size)))
        } else {
            self.word(size)
        };
        let to = self.temp(reg(RDI));
        if i.name == "movs" {
            let from = self.temp(reg(RSI));
            if repeated {
                self.intrinsic("memcpy", vec![to.clone(), from.clone(), bytes.clone()]);
            } else {
                let value = Expr::load(from.clone(), i.size);
                self.stmts.push(Stmt::Store { addr: to.clone(), size: i.size, float: false, value, from: Origins::default() });
            }
            self.set(RSI as usize, self.after(from, bytes.clone()));
        } else {
            let value = Expr::cast(Cast::Trunc, self.func.word, i.size, reg(RAX));
            if repeated {
                let name = ["memset", "bgh_fill16", "bgh_fill32", "bgh_fill64"][size.trailing_zeros() as usize & 3];
                let value = self.temp(value);
                let value = if size == 1 { Expr::cast(Cast::Zext, 1, 4, value) } else { value };
                self.intrinsic(name, vec![to.clone(), value, bytes.clone()]);
            } else {
                self.stmts.push(Stmt::Store { addr: to.clone(), size: i.size, float: false, value, from: Origins::default() });
            }
        }
        self.set(RDI as usize, self.after(to, bytes));
        if repeated {
            self.set(RCX as usize, self.word(0));
        }
    }

    /// The routines of some languages for the same thing.
    pub fn block(&mut self, b: &crate::image::Block) {
        let word = self.func.word;
        let to = self.temp(Expr::bin(Bin::Add, word, Expr::Var(b.to), Expr::int(b.by as u64, word)));
        let size = self.word(b.size);
        match b.from {
            Some(from) => {
                let from = self.temp(Expr::Var(from));
                self.intrinsic("memcpy", vec![to, from, size]);
            }
            None => self.intrinsic("memset", vec![to, Expr::int(0, 4), size]),
        }
    }

    pub(super) fn intrinsic(&mut self, name: &str, args: Vec<Expr>) {
        let guessed_from = args.len();
        let callee = Callee::Import(name.to_string());
        let call = Call { site: self.at, callee, args, types: Vec::new(), guessed_from, size: self.func.word, float: false, result: None };
        self.stmts.push(Stmt::Eval(Expr::Call(Box::new(call)), Origins::default()));
    }

    pub(super) fn vector_bits(&mut self, o: &Operand, size: u8) -> Expr {
        match o {
            Operand::Reg(r) if r.class == RegClass::Vector => {
                Expr::cast(Cast::Trunc, 8, size, self.half(r.num.into(), false))
            }
            Operand::Mem(m) => self.read(&Operand::Mem(Mem { size, ..*m }), size),
            _ => self.read(o, size),
        }
    }

    fn float(&mut self, o: &Operand, size: u8) -> Expr {
        let bits = self.vector_bits(o, size);
        Expr::cast(Cast::BitsToFloat, size, size, bits)
    }

    fn write_float(&mut self, o: &Operand, size: u8, value: Expr) {
        if let Operand::Reg(r) = o {
            let bits = Expr::cast(Cast::FloatToBits, size, size, value);
            self.set(VECTOR + r.num as usize, Expr::cast(Cast::Zext, size, 8, bits));
        }
    }

    /// The two 64-bit halves of a 128-bit operand.
    fn halves(&mut self, o: &Operand) -> Option<(Expr, Expr)> {
        match o {
            Operand::Reg(r) if r.class == RegClass::Vector => {
                let n = r.num as usize;
                Some((self.half(n, false), self.half(n, true)))
            }
            Operand::Mem(m) if m.segment.is_none() => {
                let a = self.address(m);
                let high = self.after(a.clone(), self.word(8));
                Some((Expr::load(a, 8), Expr::load(high, 8)))
            }
            _ => None,
        }
    }

    /// Returns false when the instruction is not supported.
    pub(super) fn vector(&mut self, i: &Insn) -> bool {
        let (Some(&x), Some(&y)) = (i.operands.first(), i.operands.get(1)) else { return false };
        let xmm = |o: &Operand| match o {
            Operand::Reg(r) if r.class == RegClass::Vector => Some(r.num as usize),
            _ => None,
        };
        let has_mmx = |o: &Operand| matches!(o, Operand::Reg(r) if r.class == RegClass::Mmx);
        if has_mmx(&x) || has_mmx(&y) {
            return false;
        }
        let single = i.name.ends_with("ss");
        let fsize = if single { 4 } else { 8 };
        match i.name {
            "movss" | "movsd" | "movq" | "movd" => {
                let size = match i.name {
                    "movss" | "movd" => 4,
                    _ => 8,
                };
                let bits = self.vector_bits(&y, size);
                match xmm(&x) {
                    Some(n) => {
                        self.set(VECTOR + n, Expr::cast(Cast::Zext, size, 8, bits));
                        // Loads and `movq` clear the rest, register moves keep it.
                        if matches!(y, Operand::Mem(_)) || matches!(i.name, "movq" | "movd") {
                            self.set(VECTOR_HIGH + n, Expr::int(0, 8));
                        }
                    }
                    None => {
                        let target = match x {
                            Operand::Mem(m) => Operand::Mem(Mem { size, ..m }),
                            other => other,
                        };
                        self.write(&target, bits);
                    }
                }
            }
            "movaps" | "movapd" | "movups" | "movupd" | "movdqa" | "movdqu" | "lddqu" | "movntdqa" | "movntps" | "movntpd" | "movntdq" => {
                let Some((low, high)) = self.halves(&y) else { return false };
                match x {
                    Operand::Mem(m) => {
                        let a = self.address(&m);
                        let (low, high) = (self.temp(low), self.temp(high));
                        let second = self.after(a.clone(), self.word(8));
                        self.stmts.push(Stmt::Store { addr: a, size: 8, float: false, value: low, from: Origins::default() });
                        self.stmts.push(Stmt::Store { addr: second, size: 8, float: false, value: high, from: Origins::default() });
                    }
                    _ => {
                        let Some(n) = xmm(&x) else { return false };
                        let high = self.temp(high);
                        self.set(VECTOR + n, low);
                        self.set(VECTOR_HIGH + n, high);
                    }
                }
            }
            "movhps" | "movhpd" => match (xmm(&x), xmm(&y)) {
                (Some(n), None) => {
                    let v = self.vector_bits(&y, 8);
                    self.set(VECTOR_HIGH + n, v);
                }
                (None, Some(n)) => self.write(&x, Expr::Var(VECTOR_HIGH + n)),
                _ => return false,
            },
            "movlps" | "movlpd" => match (xmm(&x), xmm(&y)) {
                (Some(n), None) => {
                    let v = self.vector_bits(&y, 8);
                    self.set(VECTOR + n, v);
                }
                (None, Some(n)) => self.write(&x, Expr::Var(VECTOR + n)),
                _ => return false,
            },
            "movlhps" | "punpcklqdq" | "unpcklpd" => {
                let Some(n) = xmm(&x) else { return false };
                let v = self.vector_bits(&y, 8);
                self.set(VECTOR_HIGH + n, v);
            }
            "pxor" | "xorps" | "xorpd" | "por" | "orps" | "orpd" | "pand" | "andps" | "andpd" => {
                let Some(n) = xmm(&x) else { return false };
                if x == y {
                    if i.name.contains("xor") {
                        self.set(VECTOR + n, Expr::int(0, 8));
                        self.set(VECTOR_HIGH + n, Expr::int(0, 8));
                    }
                    return true;
                }
                let op = if i.name.contains("xor") {
                    Bin::Xor
                } else if i.name.contains("or") {
                    Bin::Or
                } else {
                    Bin::And
                };
                let Some((low, high)) = self.halves(&y) else { return false };
                let high = self.temp(high);
                self.set(VECTOR + n, Expr::bin(op, 8, Expr::Var(VECTOR + n), low));
                self.set(VECTOR_HIGH + n, Expr::bin(op, 8, Expr::Var(VECTOR_HIGH + n), high));
            }
            "addss" | "addsd" | "subss" | "subsd" | "mulss" | "mulsd" | "divss" | "divsd" | "minss" | "minsd"
            | "maxss" | "maxsd" => {
                let op = match &i.name[..3] {
                    "add" => Bin::FAdd,
                    "sub" => Bin::FSub,
                    "mul" => Bin::FMul,
                    "div" => Bin::FDiv,
                    "min" => Bin::FMin,
                    _ => Bin::FMax,
                };
                let a = self.float(&x, fsize);
                let b = self.float(&y, fsize);
                self.write_float(&x, fsize, Expr::bin(op, fsize, a, b));
            }
            "sqrtss" | "sqrtsd" => {
                let a = self.float(&y, fsize);
                self.write_float(&x, fsize, Expr::un(Un::FSqrt, fsize, a));
            }
            "cvtss2sd" | "cvtsd2ss" => {
                let (from, to) = if i.name == "cvtss2sd" { (4, 8) } else { (8, 4) };
                let a = self.float(&y, from);
                self.write_float(&x, to, Expr::cast(Cast::FloatToFloat, from, to, a));
            }
            "cvtsi2ss" | "cvtsi2sd" => {
                let to = if i.name == "cvtsi2ss" { 4 } else { 8 };
                let a = self.read(&y, i.size);
                self.write_float(&x, to, Expr::cast(Cast::SIntToFloat, i.size, to, a));
            }
            "cvttss2si" | "cvttsd2si" | "cvtss2si" | "cvtsd2si" => {
                let from = if i.name.contains("ss2") { 4 } else { 8 };
                let kind = if i.name.starts_with("cvtt") { Cast::FloatToInt } else { Cast::FloatRound };
                let a = self.float(&y, from);
                self.write(&x, Expr::cast(kind, from, i.size, a));
            }
            "ucomiss" | "ucomisd" | "comiss" | "comisd" => {
                let a = self.float(&x, fsize);
                let b = self.float(&y, fsize);
                let (a, b) = (self.temp(a), self.temp(b));
                self.flags(FlagOp::Float, fsize, a, b, Expr::int(0, 1));
            }
            _ => return false,
        }
        true
    }
}
