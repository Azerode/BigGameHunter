//! Translates ARM64 instructions. The vector ones are in `arm64_vector.rs`.
//!
//! Registers are numbered as `arm64::location` says, so that the stack pointer
//! has the same place as on x86.

use super::ir::*;
use crate::image::Arch;
use super::lift::{Flow, Lifter};
use crate::arm64::{self, *};
use crate::x64::{Insn, RSP};

fn bits_of(size: u8) -> u64 {
    u64::from(size) * 8
}

/// The low `count` bits.
fn ones(count: u64) -> u64 {
    if count >= 64 { u64::MAX } else { (1 << count) - 1 }
}

pub(super) fn select(c: Expr, yes: Expr, no: Expr, size: u8) -> Expr {
    Expr::Select(Box::new(c), Box::new(yes), Box::new(no), size)
}

fn number(value: u64, size: u8) -> Expr {
    Expr::int(value, size)
}

/// The usual C operation for each way to round.
fn rounded(mode: Rounding, size: u8, x: Expr) -> Expr {
    let op = match mode {
        Rounding::Up => Un::FCeil,
        Rounding::Down => Un::FFloor,
        Rounding::Zero => Un::FTrunc,
        Rounding::Away => Un::FRound,
        Rounding::Nearest | Rounding::Current | Rounding::Exact => Un::FNearest,
    };
    Expr::un(op, size, x)
}

/// A value converted to an integer.
pub(super) fn to_int(mode: Rounding, signed: bool, from: u8, to: u8, x: Expr) -> Expr {
    let truncate = if signed { Cast::FloatToInt } else { Cast::FloatToUInt };
    match mode {
        Rounding::Zero => Expr::cast(truncate, from, to, x),
        Rounding::Nearest | Rounding::Current | Rounding::Exact if signed => Expr::cast(Cast::FloatRound, from, to, x),
        _ => Expr::cast(truncate, from, to, rounded(mode, from, x)),
    }
}

pub(super) fn float_operation(op: FloatBinary, size: u8, a: Expr, b: Expr) -> Expr {
    let kind = match op {
        FloatBinary::Mul | FloatBinary::NegMul => Bin::FMul,
        FloatBinary::Div => Bin::FDiv,
        FloatBinary::Add => Bin::FAdd,
        FloatBinary::Sub => Bin::FSub,
        FloatBinary::Max => Bin::FMax,
        FloatBinary::Min => Bin::FMin,
        FloatBinary::MaxNumber => Bin::FMaxNumber,
        FloatBinary::MinNumber => Bin::FMinNumber,
    };
    let e = Expr::bin(kind, size, a, b);
    if op == FloatBinary::NegMul { Expr::un(Un::FNeg, size, e) } else { e }
}

impl Lifter<'_> {
    /// Value of a general register. Number 31 reads as zero.
    pub(super) fn general(&self, n: u8, size: u8) -> Expr {
        if n == LAST {
            return number(0, size);
        }
        Expr::cast(Cast::Trunc, 8, size, Expr::Var(usize::from(location(n))))
    }

    /// Same, but number 31 is the stack pointer.
    fn general_or_stack(&self, n: u8, size: u8) -> Expr {
        Expr::cast(Cast::Trunc, 8, size, Expr::Var(usize::from(location(n))))
    }

    /// Writing 32 bits clears the upper half.
    pub(super) fn set_general(&mut self, n: u8, size: u8, value: Expr) {
        if n != LAST {
            self.set(usize::from(location(n)), Expr::cast(Cast::Zext, size, 8, value));
        }
    }

    fn set_general_or_stack(&mut self, n: u8, size: u8, value: Expr) {
        self.set(usize::from(location(n)), Expr::cast(Cast::Zext, size, 8, value));
    }

    /// The low bytes of a vector register.
    pub(super) fn vector_low(&self, n: u8, size: u8) -> Expr {
        Expr::cast(Cast::Trunc, 8, size, Expr::Var(VECTOR + usize::from(n)))
    }

    pub(super) fn vector_float(&self, n: u8, size: u8) -> Expr {
        Expr::cast(Cast::BitsToFloat, size, size, self.vector_low(n, size))
    }

    /// Every write to part of a vector register clears the rest.
    pub(super) fn set_vector_low(&mut self, n: u8, size: u8, value: Expr) {
        self.set(VECTOR + usize::from(n), Expr::cast(Cast::Zext, size, 8, value));
        self.set(VECTOR_HIGH + usize::from(n), number(0, 8));
    }

    pub(super) fn set_vector_float(&mut self, n: u8, size: u8, value: Expr) {
        self.set_vector_low(n, size, Expr::cast(Cast::FloatToBits, size, size, value));
    }

    fn holds(&self, cond: u8) -> Expr {
        match cond {
            14 | 15 => number(1, 1),
            _ => self.cond(common_condition(cond)),
        }
    }

    fn source(&self, b: Source, size: u8) -> Expr {
        let scaled = |x: Expr, by: u8| {
            if by == 0 { x } else { Expr::bin(Bin::Mul, size, x, number(1 << by, size)) }
        };
        match b {
            Source::Imm(v) => number(v, size),
            Source::Shifted { m, shift: _, by: 0 } => self.general(m, size),
            // Compilers scale an index this way.
            Source::Shifted { m, shift: Shift::Lsl, by: by @ 1..=4 } if size == 8 => scaled(self.general(m, size), by),
            Source::Shifted { m, shift, by } => Expr::bin(shift_kind(shift), size, self.general(m, size), number(by.into(), size)),
            Source::Extended { m, signed, size: from, by } => {
                let from = from.min(size);
                let kind = if signed { Cast::Sext } else { Cast::Zext };
                scaled(Expr::cast(kind, from, size, self.general(m, from)), by)
            }
        }
    }

    /// Address of an access, and the new value of the base register when the
    /// instruction moves it afterwards.
    fn memory(&mut self, address: Address) -> (Expr, Option<(u8, Expr)>) {
        let base = |s: &Self, n: u8| s.general_or_stack(n, 8);
        let moved = |s: &Self, n: u8, by: i64| if by == 0 { base(s, n) } else { s.after(base(s, n), number(by as u64, 8)) };
        match address {
            Address::Fixed(a) => (Expr::Addr(a), None),
            Address::Offset { n, by } => (moved(self, n, by), None),
            Address::Before { n, by } => {
                let to = moved(self, n, by);
                if n == LAST {
                    self.set(RSP.into(), to);
                    return (base(self, n), None);
                }
                let to = self.temp(to);
                (to.clone(), Some((n, to)))
            }
            Address::After { n, by } => {
                if n == LAST {
                    return (base(self, n), Some((n, moved(self, n, by))));
                }
                let from = base(self, n);
                let from = self.temp(from);
                (from.clone(), Some((n, self.after(from, number(by as u64, 8)))))
            }
            Address::Indexed { n, m, signed, size, shift } => {
                let index = self.source(Source::Extended { m, signed, size, by: shift }, 8);
                (self.after(base(self, n), index), None)
            }
        }
    }

    fn access(&mut self, a: Access) {
        let (addr, after) = self.memory(a.address);
        let at = |s: &Self, by: u8| if by == 0 { addr.clone() } else { s.after(addr.clone(), number(by.into(), 8)) };
        let registers: Vec<(u8, u8)> = [Some(a.t), a.second].into_iter().flatten().zip([0, a.size]).collect();
        if a.load {
            // Both are read before either register changes.
            let mut values = Vec::new();
            for &(_, by) in &registers {
                let halves: &[(u8, u8)] = if a.size == 16 { &[(0, 8), (8, 8)] } else { &[(0, a.size)] };
                for &(part, size) in halves {
                    let value = Expr::load(at(self, by + part), size);
                    values.push(if registers.len() > 1 || halves.len() > 1 || after.is_some() { self.temp(value) } else { value });
                }
            }
            let mut values = values.into_iter();
            for (t, _) in registers {
                let Some(value) = values.next() else { break };
                match (a.vector, a.signed) {
                    (true, _) if a.size == 16 => {
                        self.set(VECTOR + usize::from(t), value);
                        self.set(VECTOR_HIGH + usize::from(t), values.next().unwrap_or(number(0, 8)));
                    }
                    (true, _) => self.set_vector_low(t, a.size, value),
                    (_, Some(to)) => self.set_general(t, to, Expr::cast(Cast::Sext, a.size, to, value)),
                    _ => self.set_general(t, a.size, value),
                }
            }
        } else {
            for (t, by) in registers {
                if a.vector && a.size == 16 {
                    for (part, place) in [(0, VECTOR), (8, VECTOR_HIGH)] {
                        let addr = at(self, by + part);
                        self.stmts.push(Stmt::Store { addr, size: 8, float: false, value: Expr::Var(place + usize::from(t)), from: Origins::default() });
                    }
                    continue;
                }
                let value = if a.vector { self.vector_low(t, a.size) } else { self.general(t, a.size) };
                self.stmts.push(Stmt::Store { addr: at(self, by), size: a.size, float: false, value, from: Origins::default() });
            }
        }
        if let Some((n, to)) = after {
            self.set_general_or_stack(n, 8, to);
        }
    }

    fn add_or_subtract(&mut self, sub: bool, flags: bool, size: u8, d: u8, n: u8, b: Source) {
        // Only the forms without a shift can use the stack pointer.
        let stack = !matches!(b, Source::Shifted { .. });
        let a = if stack { self.general_or_stack(n, size) } else { self.general(n, size) };
        let b = self.source(b, size);
        if !flags {
            let value = match (&b, sub) {
                (Expr::Const(0, _), _) => a,
                (_, true) if a.is_const(0) => Expr::un(Un::Neg, size, b),
                (_, true) => Expr::bin(Bin::Sub, size, a, b),
                (_, false) => Expr::bin(Bin::Add, size, a, b),
            };
            return if stack { self.set_general_or_stack(d, size, value) } else { self.set_general(d, size, value) };
        }
        let (a, b) = (self.temp(a), self.temp(b));
        let result = Expr::bin(if sub { Bin::Sub } else { Bin::Add }, size, a.clone(), b.clone());
        let result = if d == LAST { result } else { self.temp(result) };
        self.set_general(d, size, result.clone());
        self.compare(sub, size, a, b, result);
    }

    /// Flags of an addition or a subtraction.
    fn sum_flags(sub: bool, size: u8, a: Expr, b: Expr, result: Expr) -> Expr {
        let (op, b) = match b {
            b if sub => (FlagOp::Sub, b),
            // Adding a constant sets the flags as subtracting its opposite.
            Expr::Const(v, _) if v != 0 => (FlagOp::Sub, number(v.wrapping_neg(), size)),
            b => (FlagOp::ArmAdd, b),
        };
        Expr::Flags { op, size, a: Box::new(a), b: Box::new(b), result: Box::new(result) }
    }

    fn compare(&mut self, sub: bool, size: u8, a: Expr, b: Expr, result: Expr) {
        let flags = Self::sum_flags(sub, size, a, b, result);
        self.set(FLAGS, flags);
    }

    /// Sets the flags to `flags`, or to a constant when the condition is false.
    fn compare_if(&mut self, cond: u8, flags: Expr, otherwise: u8) {
        let c = self.holds(cond);
        let c = self.temp(c);
        self.set(FLAGS, select(c, flags, number(otherwise.into(), 1), 1));
    }

    fn field(&mut self, field: Field, size: u8, d: u8, n: u8, rotate: u8, top: u8) {
        let bits = bits_of(size);
        let (rotate, top) = (u64::from(rotate), u64::from(top));
        let x = self.general(n, size);
        let shift = |op, e: Expr, by: u64| if by == 0 { e } else { Expr::bin(op, size, e, number(by, size)) };
        // Bits `rotate` to `top` move to the bottom, or the low bits move up.
        let (width, up, down) =
            if top >= rotate { (top - rotate + 1, 0, rotate) } else { (top + 1, bits - rotate, 0) };
        let whole = |kind, e: Expr| {
            let part = (width / 8) as u8;
            Expr::cast(kind, part, size, Expr::cast(Cast::Trunc, size, part, e))
        };
        let is_type = matches!(width, 8 | 16 | 32);
        let value = match field {
            Field::Unsigned if top == bits - 1 || up > 0 && up + width == bits => {
                shift(Bin::Shl, shift(Bin::Shr, x, down), up)
            }
            Field::Unsigned if is_type => shift(Bin::Shl, whole(Cast::Zext, shift(Bin::Shr, x, down)), up),
            Field::Unsigned => {
                let part = Expr::bin(Bin::And, size, shift(Bin::Shr, x, down), number(ones(width), size));
                shift(Bin::Shl, part, up)
            }
            Field::Signed if top == bits - 1 => shift(Bin::Sar, x, down),
            Field::Signed if is_type => shift(Bin::Shl, whole(Cast::Sext, shift(Bin::Shr, x, down)), up),
            Field::Signed => {
                let left = bits - 1 - top;
                shift(Bin::Shl, shift(Bin::Sar, shift(Bin::Shl, x, left), left + down), up)
            }
            Field::Insert => {
                let place = ones(width) << up;
                let old = Expr::bin(Bin::And, size, self.general(d, size), number(!place, size));
                let new = Expr::bin(Bin::And, size, shift(Bin::Shr, x, down), number(ones(width), size));
                Expr::bin(Bin::Or, size, old, shift(Bin::Shl, new, up))
            }
        };
        self.set_general(d, size, value);
    }

    fn atomic(&mut self, op: Atomic, size: u8, s: u8, t: u8, n: u8) {
        let addr = self.general_or_stack(n, 8);
        let addr = self.temp(addr);
        let old = self.temp(Expr::load(addr.clone(), size));
        let given = self.general(s, size);
        let given = self.temp(given);
        let bin = |op| Expr::bin(op, size, old.clone(), given.clone());
        let pick = |test| select(bin(test), old.clone(), given.clone(), size);
        let value = match op {
            Atomic::Add => bin(Bin::Add),
            Atomic::Clear => Expr::bin(Bin::And, size, old.clone(), Expr::un(Un::Not, size, given.clone())),
            Atomic::Xor => bin(Bin::Xor),
            Atomic::Set => bin(Bin::Or),
            Atomic::SMin => pick(Bin::SLt),
            Atomic::UMin => pick(Bin::ULt),
            Atomic::SMax => select(bin(Bin::SLt), given.clone(), old.clone(), size),
            Atomic::UMax => select(bin(Bin::ULt), given.clone(), old.clone(), size),
            Atomic::Swap => given.clone(),
            Atomic::Compare => select(bin(Bin::Eq), self.general(t, size), old.clone(), size),
        };
        let value = self.temp(value);
        self.stmts.push(Stmt::Store { addr, size, float: false, value, from: Origins::default() });
        self.set_general(if op == Atomic::Compare { s } else { t }, size, old);
    }

    fn unknown_result(&mut self, i: &Insn) {
        self.stmts.push(Stmt::Asm(i.addr, i.to_string()));
        // Where most instructions have their destination.
        let d = usize::from(i.word as u8 & 31);
        if i.word >> 25 & 7 == 7 {
            self.set(VECTOR + d, Expr::Unknown(8, 0));
            self.set(VECTOR_HIGH + d, Expr::Unknown(8, 0));
        } else if i.word >> 25 & 0x5f == 0b0000110 {
            // Loads and stores of several vectors, which may move the address.
            for n in (d..d + 4).filter(|_| i.word >> 22 & 1 == 1) {
                self.set(VECTOR + n % 32, Expr::Unknown(8, 0));
                self.set(VECTOR_HIGH + n % 32, Expr::Unknown(8, 0));
            }
            if i.word >> 23 & 1 == 1 {
                self.set(usize::from(location((i.word >> 5) as u8 & 31)), Expr::Unknown(8, 0));
            }
        } else if d != usize::from(LAST) {
            self.set(usize::from(location(d as u8)), Expr::Unknown(8, 0));
        }
    }

    pub(super) fn arm64(&mut self, i: &Insn) -> Flow {
        let op = arm64::decode(i.word, i.addr);
        let counted = self.counted.take();
        if let Op::Vector(v) = op {
            if self.count_bits(&v, counted).is_some() {
                return Flow::Next;
            }
        }
        match op {
            Op::Address { d, to, .. } => self.set_general(d, 8, Expr::Addr(to)),
            Op::AddSub { sub, flags, size, d, n, b } => self.add_or_subtract(sub, flags, size, d, n, b),
            Op::Logic { op, not, flags, size, d, n, b } => {
                let b = self.source(b, size);
                let b = if not { Expr::un(Un::Not, size, b) } else { b };
                let a = self.general(n, size);
                let value = match op {
                    // `mov` and `mvn`.
                    Logic::Or | Logic::Xor if n == LAST => b,
                    Logic::And => Expr::bin(Bin::And, size, a, b),
                    Logic::Or => Expr::bin(Bin::Or, size, a, b),
                    Logic::Xor => Expr::bin(Bin::Xor, size, a, b),
                };
                if flags {
                    let value = self.temp(value);
                    self.set_general(d, size, value.clone());
                    self.flags(FlagOp::ArmLogic, size, value.clone(), number(0, size), value);
                } else if matches!(i.word >> 23 & 63, 0b100100) {
                    self.set_general_or_stack(d, size, value);
                } else {
                    self.set_general(d, size, value);
                }
            }
            Op::Move { size, d, value } => self.set_general(d, size, number(value, size)),
            Op::MoveKeep { size, d, value, by } => {
                let old = Expr::bin(Bin::And, size, self.general(d, size), number(!(0xffff << by), size));
                self.set_general(d, size, Expr::bin(Bin::Or, size, old, number(u64::from(value) << by, size)));
            }
            Op::Bits { field, size, d, n, rotate, top } => self.field(field, size, d, n, rotate, top),
            Op::Extract { size, d, n, m, by } => {
                let (a, b) = (self.general(n, size), self.general(m, size));
                let count = |c: u64| number(c, size);
                let value = if by == 0 {
                    b
                } else if n == m {
                    Expr::bin(Bin::Ror, size, a, count(by.into()))
                } else {
                    let high = Expr::bin(Bin::Shl, size, a, count(bits_of(size) - u64::from(by)));
                    Expr::bin(Bin::Or, size, high, Expr::bin(Bin::Shr, size, b, count(by.into())))
                };
                self.set_general(d, size, value);
            }
            Op::AddCarry { sub, flags, size, d, n, m } => {
                let (a, b) = (self.general(n, size), self.general(m, size));
                // The flag is the opposite of a borrow.
                let carry = Expr::cast(Cast::Zext, 1, size, self.cond(if sub { 2 } else { 3 }));
                let op = if sub { Bin::Sub } else { Bin::Add };
                let value = Expr::bin(op, size, Expr::bin(op, size, a, b), carry);
                let value = self.temp(value);
                self.set_general(d, size, value.clone());
                if flags {
                    self.flags(FlagOp::Result, size, value.clone(), number(0, size), value);
                }
            }
            Op::Select { op, size, d, n, m, cond } => self.choose(op, size, d, n, m, cond),
            Op::CompareIf { add, size, n, b, otherwise, cond } => {
                let (a, b) = (self.general(n, size), self.source(b, size));
                let (a, b) = (self.temp(a), self.temp(b));
                let result = Expr::bin(if add { Bin::Add } else { Bin::Sub }, size, a.clone(), b.clone());
                self.compare_if(cond, Self::sum_flags(!add, size, a, b, result), otherwise);
            }
            Op::Unary { op, size, d, n } => {
                let a = self.general(n, size);
                let bits = bits_of(size);
                let value = match op {
                    Unary::ReverseBits => Expr::un(Un::ReverseBits, size, a),
                    Unary::ReverseBytes(group) if group == size => Expr::un(Un::Bswap, size, a),
                    Unary::ReverseBytes(4) => Expr::bin(Bin::Ror, 8, Expr::un(Un::Bswap, 8, a), number(32, 8)),
                    Unary::ReverseBytes(_) if size == 4 => {
                        let a = self.temp(a);
                        let half = |e: Expr| Expr::cast(Cast::Zext, 2, 4, Expr::un(Un::Bswap, 2, Expr::cast(Cast::Trunc, 4, 2, e)));
                        let sixteen = || number(16, 4);
                        let high = half(Expr::bin(Bin::Shr, 4, a.clone(), sixteen()));
                        Expr::bin(Bin::Or, 4, half(a), Expr::bin(Bin::Shl, 4, high, sixteen()))
                    }
                    Unary::ReverseBytes(_) => {
                        let a = self.temp(a);
                        let part = |op, keep: u64| {
                            Expr::bin(op, size, Expr::bin(Bin::And, size, a.clone(), number(keep, size)), number(8, size))
                        };
                        let (odd, even) = (0xff00_ff00_ff00_ff00, 0x00ff_00ff_00ff_00ff);
                        Expr::bin(Bin::Or, size, part(Bin::Shr, odd), part(Bin::Shl, even))
                    }
                    Unary::LeadingZeros => Expr::un(Un::LeadingZeros, size, a),
                    Unary::LeadingSigns => {
                        let a = self.temp(a);
                        let sign = Expr::bin(Bin::Sar, size, a.clone(), number(bits - 1, size));
                        let zeros = Expr::un(Un::LeadingZeros, size, Expr::bin(Bin::Xor, size, a, sign));
                        Expr::bin(Bin::Sub, size, zeros, number(1, size))
                    }
                };
                self.set_general(d, size, value);
            }
            Op::Binary { op, size, d, n, m } => {
                let (a, b) = (self.general(n, size), self.general(m, size));
                let value = match op {
                    Binary::UDiv => Expr::bin(Bin::UDiv, size, a, b),
                    Binary::SDiv => Expr::bin(Bin::SDiv, size, a, b),
                    // The processor only uses the low bits of the count.
                    Binary::Shift(s) => {
                        let by = Expr::bin(Bin::And, size, b, number(bits_of(size) - 1, size));
                        Expr::bin(shift_kind(s), size, a, by)
                    }
                };
                self.set_general(d, size, value);
            }
            Op::MulAdd { sub, size, d, n, m, a } => {
                let product = Expr::bin(Bin::Mul, size, self.general(n, size), self.general(m, size));
                let value = self.accumulate(sub, size, a, product);
                self.set_general(d, size, value);
            }
            Op::MulAddLong { sub, signed, d, n, m, a } => {
                let kind = if signed { Cast::Sext } else { Cast::Zext };
                let wide = |r| Expr::cast(kind, 4, 8, self.general(r, 4));
                let product = Expr::bin(Bin::Mul, 8, wide(n), wide(m));
                let value = self.accumulate(sub, 8, a, product);
                self.set_general(d, 8, value);
            }
            Op::MulHigh { signed, d, n, m } => {
                let op = if signed { Bin::SMulHigh } else { Bin::UMulHigh };
                self.set_general(d, 8, Expr::bin(op, 8, self.general(n, 8), self.general(m, 8)));
            }
            Op::Access(a) => self.access(a),
            // Another thread writing in between makes the program try again,
            // which changes nothing to what it computes.
            Op::StoreExclusive { size, s, t, second, n, order } => {
                let address = Address::Offset { n, by: 0 };
                self.access(Access { load: false, vector: false, size, signed: None, t, second, address, order });
                self.set_general(s, 4, number(0, 4));
            }
            Op::LoadExclusive { size, t, second, n, order } => {
                let address = Address::Offset { n, by: 0 };
                self.access(Access { load: true, vector: false, size, signed: None, t, second, address, order });
            }
            Op::Atomic { op, size, s, t, n, .. } => self.atomic(op, size, s, t, n),
            Op::Jump(to) => return Flow::Jump(Some(to), None),
            Op::JumpIf { cond: 14 | 15, to } => return Flow::Jump(Some(to), None),
            Op::JumpIf { cond, to } => return Flow::Branch(self.holds(cond), to),
            Op::JumpZero { size, t, zero, to } => {
                let test = if zero { Bin::Eq } else { Bin::Ne };
                return Flow::Branch(Expr::bin(test, size, self.general(t, size), number(0, size)), to);
            }
            Op::JumpBit { t, bit, set, to } => {
                let test = match bit {
                    // The sign of the whole register.
                    31 | 63 => {
                        let size = bit / 8 + 1;
                        let negative = Expr::bin(Bin::SLt, size, self.general(t, size), number(0, size));
                        if set { negative } else { Expr::un(Un::LogNot, 1, negative) }
                    }
                    _ => {
                        let size = if bit < 32 { 4 } else { 8 };
                        let masked = Expr::bin(Bin::And, size, self.general(t, size), number(1 << bit, size));
                        Expr::bin(if set { Bin::Ne } else { Bin::Eq }, size, masked, number(0, size))
                    }
                };
                return Flow::Branch(test, to);
            }
            Op::Call(to) => return Flow::Call(Some(to), None),
            Op::CallRegister(n) => {
                let to = self.general(n, 8);
                return Flow::Call(None, Some(self.temp(to)));
            }
            Op::JumpRegister(n) => {
                let to = self.general(n, 8);
                return Flow::Jump(None, Some(self.temp(to)));
            }
            Op::Return(_) => return Flow::Return,
            Op::Trap(..) => {
                self.intrinsic("bgh_trap", Vec::new());
                return Flow::Stop;
            }
            Op::ThreadPointer { d } => self.set_general(d, 8, Expr::Thread(8)),
            Op::Hint(_) => {}
            // Half precision numbers and larger ones have no type in the output.
            Op::FloatUnary { size: 2 | 16, .. }
            | Op::FloatUnary { op: FloatUnary::Convert(2 | 16), .. }
            | Op::FloatBinary { size: 2 | 16, .. }
            | Op::FloatMulAdd { size: 2 | 16, .. }
            | Op::FloatCompare { size: 2 | 16, .. }
            | Op::FloatCompareIf { size: 2 | 16, .. }
            | Op::FloatSelect { size: 2 | 16, .. }
            | Op::FloatImm { size: 2 | 16, .. }
            | Op::ToInt { float: 2 | 16, .. }
            | Op::ToFloat { float: 2 | 16, .. } => self.unknown_result(i),
            Op::FloatUnary { op: FloatUnary::Move, size, d, n } => {
                let value = self.vector_low(n, size);
                self.set_vector_low(d, size, value);
            }
            Op::FloatUnary { op, size, d, n } => {
                let x = self.vector_float(n, size);
                let (value, to) = match op {
                    FloatUnary::Abs => (Expr::un(Un::FAbs, size, x), size),
                    FloatUnary::Neg => (Expr::un(Un::FNeg, size, x), size),
                    FloatUnary::Sqrt => (Expr::un(Un::FSqrt, size, x), size),
                    FloatUnary::Convert(to) => (Expr::cast(Cast::FloatToFloat, size, to, x), to),
                    FloatUnary::Round(mode) => (rounded(mode, size, x), size),
                    FloatUnary::Move => (x, size),
                };
                self.set_vector_float(d, to, value);
            }
            Op::FloatBinary { op, size, d, n, m } => {
                let value = float_operation(op, size, self.vector_float(n, size), self.vector_float(m, size));
                self.set_vector_float(d, size, value);
            }
            Op::FloatMulAdd { size, d, n, m, a, negate_product, negate_a } => {
                let product = Expr::bin(Bin::FMul, size, self.vector_float(n, size), self.vector_float(m, size));
                let a = self.vector_float(a, size);
                let value = match (negate_product, negate_a) {
                    (false, false) => Expr::bin(Bin::FAdd, size, a, product),
                    (true, false) => Expr::bin(Bin::FSub, size, a, product),
                    (false, true) => Expr::bin(Bin::FSub, size, product, a),
                    (true, true) => Expr::bin(Bin::FSub, size, Expr::un(Un::FNeg, size, a), product),
                };
                self.set_vector_float(d, size, value);
            }
            Op::FloatCompare { size, n, m, .. } => {
                let flags = self.float_flags(size, n, m);
                self.set(FLAGS, flags);
            }
            Op::FloatCompareIf { size, n, m, otherwise, cond, .. } => {
                let flags = self.float_flags(size, n, Some(m));
                self.compare_if(cond, flags, otherwise);
            }
            Op::FloatSelect { size, d, n, m, cond } => {
                let c = self.holds(cond);
                let value = select(c, self.vector_float(n, size), self.vector_float(m, size), size);
                self.set_vector_float(d, size, value);
            }
            Op::FloatImm { size, d, bits } => {
                let bits = if size == 4 { u64::from((f64::from_bits(bits) as f32).to_bits()) } else { bits };
                self.set_vector_low(d, size, number(bits, size));
            }
            Op::ToInt { signed, round, int, float, d, n, fraction } => {
                let mut x = self.vector_float(n, float);
                if fraction > 0 {
                    x = Expr::bin(Bin::FMul, float, x, Expr::Float(2f64.powi(fraction.into()), float));
                }
                self.set_general(d, int, to_int(round, signed, float, int, x));
            }
            Op::ToFloat { signed, int, float, d, n, fraction } => {
                let kind = if signed { Cast::SIntToFloat } else { Cast::UIntToFloat };
                let mut value = Expr::cast(kind, int, float, self.general(n, int));
                if fraction > 0 {
                    value = Expr::bin(Bin::FDiv, float, value, Expr::Float(2f64.powi(fraction.into()), float));
                }
                self.set_vector_float(d, float, value);
            }
            Op::FloatBits { to_float: true, d, n, upper: true, .. } => {
                let value = self.general(n, 8);
                self.set(VECTOR_HIGH + usize::from(d), value);
            }
            Op::FloatBits { to_float: false, d, n, upper: true, .. } => {
                self.set_general(d, 8, Expr::Var(VECTOR_HIGH + usize::from(n)));
            }
            Op::FloatBits { to_float: true, size, d, n, .. } => {
                let value = self.general(n, size);
                self.set_vector_low(d, size, value);
            }
            Op::FloatBits { size, d, n, .. } => {
                let value = self.vector_low(n, size);
                self.set_general(d, size, value);
            }
            Op::Vector(v) => {
                if self.arm64_vector(&v).is_none() {
                    self.unknown_result(i);
                }
            }
            Op::System("mrs", _) | Op::Unknown(_) => self.unknown_result(i),
            Op::System("svc", 0) => self.ask_system(Arch::Arm64),
            Op::System(name, _) => {
                self.stmts.push(Stmt::Asm(i.addr, i.to_string()));
                if name == "svc" {
                    self.set(0, Expr::Unknown(8, 0));
                }
            }
        }
        Flow::Next
    }

    fn accumulate(&self, sub: bool, size: u8, a: u8, product: Expr) -> Expr {
        match (a == LAST, sub) {
            (true, false) => product,
            (true, true) => Expr::un(Un::Neg, size, product),
            (false, false) => Expr::bin(Bin::Add, size, self.general(a, size), product),
            (false, true) => Expr::bin(Bin::Sub, size, self.general(a, size), product),
        }
    }

    fn float_flags(&mut self, size: u8, n: u8, m: Option<u8>) -> Expr {
        let a = self.vector_float(n, size);
        let b = m.map_or(Expr::Float(0.0, size), |m| self.vector_float(m, size));
        let (a, b) = (self.temp(a), self.temp(b));
        Expr::Flags { op: FlagOp::ArmFloat, size, a: Box::new(a), b: Box::new(b), result: Box::new(number(0, 1)) }
    }

    fn choose(&mut self, op: Select, size: u8, d: u8, n: u8, m: u8, cond: u8) {
        let (yes, no) = (self.general(n, size), self.general(m, size));
        let changed = |e: Expr| match op {
            Select::Plain => e,
            Select::Increment => Expr::bin(Bin::Add, size, e, number(1, size)),
            Select::Invert => Expr::un(Un::Not, size, e),
            Select::Negate => Expr::un(Un::Neg, size, e),
        };
        // `cset` and its relatives name the condition for the changed value.
        let value = if n == m && op != Select::Plain && cond < 14 {
            let opposite = self.holds(cond ^ 1);
            let new = if n == LAST { number(if op == Select::Increment { 1 } else { u64::MAX }, size) } else { changed(no) };
            match op {
                Select::Invert if n == LAST => Expr::un(Un::Neg, size, Expr::cast(Cast::Zext, 1, size, opposite)),
                _ => select(opposite, new, yes, size),
            }
        } else {
            select(self.holds(cond), yes, changed(no), size)
        };
        self.set_general(d, size, value);
    }
}

fn shift_kind(shift: Shift) -> Bin {
    match shift {
        Shift::Lsl => Bin::Shl,
        Shift::Lsr => Bin::Shr,
        Shift::Asr => Bin::Sar,
        Shift::Ror => Bin::Ror,
    }
}
