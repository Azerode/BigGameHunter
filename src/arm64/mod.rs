//! ARM64 instruction decoding and printing.

mod decode;
mod format;

pub use decode::decode;
pub use format::{text, CONDITIONS};

use crate::machine::{Insn, Mem, Operand, Reg, RegClass, Repeat};

/// Number of the stack pointer, or of the register that always reads as zero.
/// Which one it is depends on the instruction.
pub const LAST: u8 = 31;
/// Register that holds the return address.
pub const LINK: u8 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shift {
    Lsl,
    Lsr,
    Asr,
    Ror,
}

/// Last operand of an arithmetic or logical instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Imm(u64),
    Shifted { m: u8, shift: Shift, by: u8 },
    /// The low `size` bytes of a register, extended, then shifted left.
    Extended { m: u8, signed: bool, size: u8, by: u8 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Logic {
    And,
    Or,
    Xor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Signed,
    Unsigned,
    /// Leaves the other bits of the destination.
    Insert,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Select {
    Plain,
    Increment,
    Invert,
    Negate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unary {
    ReverseBits,
    /// Swaps the bytes inside each group of this many bytes.
    ReverseBytes(u8),
    LeadingZeros,
    LeadingSigns,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Binary {
    UDiv,
    SDiv,
    Shift(Shift),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Address {
    /// Base register and distance.
    Offset { n: u8, by: i64 },
    /// The base register takes the new address before the access.
    Before { n: u8, by: i64 },
    /// The base register moves after the access.
    After { n: u8, by: i64 },
    Indexed { n: u8, m: u8, signed: bool, size: u8, shift: u8 },
    Fixed(u64),
}

/// Order of memory accesses between threads that an access asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    None,
    /// `ldur` and `stur`, which only differ in how they are written.
    Unscaled,
    Ordered,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Access {
    pub load: bool,
    pub vector: bool,
    /// Bytes in memory, for each register.
    pub size: u8,
    /// Size of the register when the value is extended with its sign.
    pub signed: Option<u8>,
    pub t: u8,
    pub second: Option<u8>,
    pub address: Address,
    pub order: Order,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Atomic {
    Add,
    Clear,
    Xor,
    Set,
    SMax,
    SMin,
    UMax,
    UMin,
    Swap,
    /// Stores `t` when the memory holds `s`.
    Compare,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatUnary {
    Move,
    Abs,
    Neg,
    Sqrt,
    /// To another size in bytes.
    Convert(u8),
    /// Rounds to a whole number, kept as a float.
    Round(Rounding),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rounding {
    Nearest,
    Up,
    Down,
    Zero,
    /// Halfway cases go away from zero.
    Away,
    Current,
    Exact,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatBinary {
    Mul,
    Div,
    Add,
    Sub,
    Max,
    Min,
    MaxNumber,
    MinNumber,
    NegMul,
}

/// A vector instruction. `name` says what it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vector {
    pub name: &'static str,
    pub shape: Shape,
    /// Works on 16 bytes rather than 8.
    pub full: bool,
    /// Size of the elements of the destination, in bytes.
    pub lane: u8,
    pub d: u8,
    pub n: u8,
    pub m: u8,
    /// Constant, element number or shift.
    pub imm: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// `d` and `n`, same elements.
    Two,
    /// `d`, `n` and `m`, same elements.
    Three,
    /// One element: `d` and `n`.
    ScalarTwo,
    ScalarThree,
    /// One result from all elements of `n`.
    Across,
    /// One result from the two elements of `n`.
    Pair,
    Shift,
    ScalarShift,
    /// Elements of `d` are twice those of `n`.
    Longer,
    /// Elements of `d` are twice those of `n` and `m`.
    LongerThree,
    /// As `LongerThree`, but `n` has the size of `d`.
    WiderThree,
    /// Elements of `d` are half those of `n`.
    Shorter,
    /// As `Shorter`, from `n` and `m`.
    ShorterThree,
    LongerShift,
    ShorterShift,
    /// Compares with zero.
    Zero,
    ScalarZero,
    /// All elements receive a general register.
    FromRegister,
    /// All elements receive one element of `n`.
    FromElement,
    /// One element of `d`, chosen by `imm`, receives a general register.
    InsertRegister,
    /// Element `imm` of `d` receives element `m` of `n`.
    InsertElement,
    /// A general register receives an element.
    Extract,
    ExtractSigned,
    /// The whole register `d` receives an element.
    ScalarElement,
    Imm,
    /// `m` is one element, chosen by `imm`.
    ByElement,
    ScalarByElement,
    /// `imm` is a position in bytes.
    Position,
    /// Bytes of `d` are chosen by `m` among those of `imm` registers from `n`.
    Table,
    /// Reads or writes `m` registers, one after the other.
    Load,
    Store,
    /// Same, and the base register moves after them.
    LoadAfter,
    StoreAfter,
    /// Reads one element for each of `m` registers, into all its elements.
    LoadAll,
    LoadAllAfter,
    /// Reads or writes element `imm` of `m` registers.
    LoadElement,
    StoreElement,
    LoadElementAfter,
    StoreElementAfter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Address { d: u8, to: u64, page: bool },
    AddSub { sub: bool, flags: bool, size: u8, d: u8, n: u8, b: Source },
    Logic { op: Logic, not: bool, flags: bool, size: u8, d: u8, n: u8, b: Source },
    Move { size: u8, d: u8, value: u64 },
    /// Replaces 16 bits.
    MoveKeep { size: u8, d: u8, value: u16, by: u8 },
    Bits { field: Field, size: u8, d: u8, n: u8, rotate: u8, top: u8 },
    Extract { size: u8, d: u8, n: u8, m: u8, by: u8 },
    AddCarry { sub: bool, flags: bool, size: u8, d: u8, n: u8, m: u8 },
    Select { op: Select, size: u8, d: u8, n: u8, m: u8, cond: u8 },
    /// Compares when `cond` holds, otherwise sets the flags to `otherwise`.
    CompareIf { add: bool, size: u8, n: u8, b: Source, otherwise: u8, cond: u8 },
    Unary { op: Unary, size: u8, d: u8, n: u8 },
    Binary { op: Binary, size: u8, d: u8, n: u8, m: u8 },
    MulAdd { sub: bool, size: u8, d: u8, n: u8, m: u8, a: u8 },
    /// Product of two 32-bit numbers, added to 64 bits.
    MulAddLong { sub: bool, signed: bool, d: u8, n: u8, m: u8, a: u8 },
    MulHigh { signed: bool, d: u8, n: u8, m: u8 },
    Access(Access),
    /// Store that only happens when no other thread wrote there. `s` receives 0 then.
    StoreExclusive { size: u8, s: u8, t: u8, second: Option<u8>, n: u8, order: Order },
    LoadExclusive { size: u8, t: u8, second: Option<u8>, n: u8, order: Order },
    Atomic { op: Atomic, size: u8, s: u8, t: u8, n: u8, acquire: bool, release: bool },
    Jump(u64),
    JumpIf { cond: u8, to: u64 },
    JumpZero { size: u8, t: u8, zero: bool, to: u64 },
    JumpBit { t: u8, bit: u8, set: bool, to: u64 },
    Call(u64),
    CallRegister(u8),
    JumpRegister(u8),
    Return(u8),
    FloatUnary { op: FloatUnary, size: u8, d: u8, n: u8 },
    FloatBinary { op: FloatBinary, size: u8, d: u8, n: u8, m: u8 },
    /// `a + n * m`, with the signs of both terms.
    FloatMulAdd { size: u8, d: u8, n: u8, m: u8, a: u8, negate_product: bool, negate_a: bool },
    /// `m` is `None` for a comparison with zero.
    FloatCompare { size: u8, n: u8, m: Option<u8>, signals: bool },
    FloatCompareIf { size: u8, n: u8, m: u8, otherwise: u8, cond: u8, signals: bool },
    FloatSelect { size: u8, d: u8, n: u8, m: u8, cond: u8 },
    /// The 64-bit pattern of a `double`.
    FloatImm { size: u8, d: u8, bits: u64 },
    /// `fraction` is the number of bits after the binary point.
    ToInt { signed: bool, round: Rounding, int: u8, float: u8, d: u8, n: u8, fraction: u8 },
    ToFloat { signed: bool, int: u8, float: u8, d: u8, n: u8, fraction: u8 },
    /// Same bits, between register files. `upper` is the upper half of a vector register.
    FloatBits { to_float: bool, size: u8, d: u8, n: u8, upper: bool },
    Vector(Vector),
    /// Address of the data of the current thread.
    ThreadPointer { d: u8 },
    /// Has no effect on what the program computes.
    Hint(&'static str),
    System(&'static str, u32),
    Trap(&'static str, u16),
    /// Valid or not, the decoder does not know it.
    Unknown(u32),
}

/// Register numbers used by the rest of the program: 4 is the stack pointer on
/// every processor, so `x4` takes the last number.
pub fn location(register: u8) -> u8 {
    match register {
        4 => LAST,
        LAST => 4,
        n => n,
    }
}

/// Fills the common record. `None` when the word can never be an instruction.
pub fn instruction(word: u32, addr: u64) -> Option<Insn> {
    let op = decode(word, addr);
    let register = |n: u8, size: u8| Operand::Reg(Reg { class: RegClass::Gp, num: location(n), size });
    let (name, cond, operands) = match op {
        Op::Trap("udf", _) => return None,
        Op::Trap(..) => ("ud2", None, vec![]),
        Op::Jump(t) => ("jmp", None, vec![Operand::Target(t)]),
        Op::Call(t) => ("call", None, vec![Operand::Target(t)]),
        Op::JumpIf { cond: 14 | 15, to } => ("jmp", None, vec![Operand::Target(to)]),
        Op::JumpIf { cond, to } => ("j", Some(common_condition(cond)), vec![Operand::Target(to)]),
        Op::JumpZero { to, zero, .. } => ("j", Some(if zero { 4 } else { 5 }), vec![Operand::Target(to)]),
        Op::JumpBit { to, set, .. } => ("j", Some(if set { 5 } else { 4 }), vec![Operand::Target(to)]),
        Op::CallRegister(n) => ("call", None, vec![register(n, 8)]),
        Op::JumpRegister(n) => ("jmp", None, vec![register(n, 8)]),
        Op::Return(_) => ("ret", None, vec![]),
        Op::Address { d, to, page: false } => ("lea", None, vec![register(d, 8), fixed(to, 0)]),
        Op::AddSub { sub: true, flags: true, d: LAST, size, n, b: Source::Imm(v) } => {
            ("cmp", None, vec![register(n, size), Operand::Imm(v as i64)])
        }
        Op::Hint(name) => (if name == "bti" { "endbr64" } else { "nop" }, None, vec![]),
        _ => ("op", None, vec![]),
    };
    Some(Insn { addr, len: 4, name, cond, size: 8, repeat: Repeat::None, lock: false, operands, vex: None, word })
}

/// A place in memory at an address known in advance.
pub fn fixed(at: u64, size: u8) -> Operand {
    Operand::Mem(Mem { segment: None, base: None, index: None, scale: 1, disp: at as i64, rip: true, word: 8, size })
}

/// Condition codes after a comparison, in the order that x86 uses.
pub fn common_condition(cond: u8) -> u8 {
    [4, 5, 3, 2, 8, 9, 0, 1, 7, 6, 13, 12, 15, 14, 14, 14][usize::from(cond & 15)]
}

/// Follows the addresses that code builds in registers, usually in two steps:
/// the start of a page, then the position in it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Addresses {
    /// By register number. The last one is the stack pointer.
    known: [Option<u64>; 32],
}

impl Addresses {
    /// Follows positions in the stack frame as well. `top` stands for the stack
    /// pointer at the start of the function.
    pub fn with_stack(top: u64) -> Self {
        let mut all = Self::default();
        all.known[usize::from(LAST)] = Some(top);
        all
    }

    pub fn get(&self, register: u8) -> Option<u64> {
        self.known[usize::from(register & 31)]
    }

    pub fn set(&mut self, register: u8, address: Option<u64>) {
        if register < LAST {
            self.known[usize::from(register)] = address;
        }
    }

    /// Address of a memory access.
    pub fn place(&self, address: Address) -> Option<u64> {
        match address {
            Address::Fixed(a) => Some(a),
            Address::Offset { n, by } | Address::Before { n, by } => Some(self.get(n)?.wrapping_add(by as u64)),
            Address::After { n, .. } => self.get(n),
            _ => None,
        }
    }

    /// New value of the base register of an access that moves it.
    fn moved_base(&self, op: &Op) -> Option<(u8, Option<u64>)> {
        let Op::Access(Access { address: Address::Before { n, by } | Address::After { n, by }, .. }) = *op else { return None };
        Some((n, self.get(n).map(|a| a.wrapping_add(by as u64))))
    }

    /// Notes what an instruction changes. Returns the register and the address
    /// it receives, when it computes one. `read` gives the content of memory.
    pub fn step(&mut self, op: &Op, read: &dyn Fn(u64) -> Option<u64>) -> Option<(u8, u64)> {
        let (d, value) = match *op {
            Op::Address { d, to, .. } => (d, Some(to)),
            Op::AddSub { sub, flags: false, size: 8, d, n, b: Source::Imm(v) } => {
                let by = if sub { v.wrapping_neg() } else { v };
                let to = self.get(n).map(|a| a.wrapping_add(by));
                if d == LAST {
                    self.known[usize::from(LAST)] = to;
                    return None;
                }
                (d, to)
            }
            Op::Logic { op: Logic::Or, not: false, size: 8, d, n: LAST, b: Source::Shifted { m, by: 0, .. }, .. } if m != LAST => {
                (d, self.get(m))
            }
            Op::Access(a) if a.load && !a.vector && a.size == 8 && a.second.is_none() => {
                (a.t, self.place(a.address).and_then(read))
            }
            // An address built from its parts, which can also be a mere number.
            Op::Move { size: 8, d, value } => {
                self.set(d, Some(value));
                return None;
            }
            Op::MoveKeep { size: 8, d, value, by } => {
                let rest = |a: u64| a & !(0xffff << by) | u64::from(value) << by;
                self.set(d, self.get(d).map(rest));
                return None;
            }
            _ => {
                let moved = self.moved_base(op);
                written(op).into_iter().for_each(|r| self.set(r, None));
                if let Some((n, to)) = moved {
                    self.known[usize::from(n & 31)] = to;
                }
                return None;
            }
        };
        let moved = self.moved_base(op);
        written(op).into_iter().for_each(|r| self.set(r, None));
        if let Some((n, to)) = moved {
            self.known[usize::from(n & 31)] = to;
        }
        self.set(d, value);
        Some((d, value?))
    }
}

/// General registers an instruction may change. Calls are not included.
pub fn written(op: &Op) -> Vec<u8> {
    let mut out = match *op {
        Op::Address { d, .. }
        | Op::AddSub { d, .. }
        | Op::Logic { d, .. }
        | Op::Move { d, .. }
        | Op::MoveKeep { d, .. }
        | Op::Bits { d, .. }
        | Op::Extract { d, .. }
        | Op::AddCarry { d, .. }
        | Op::Select { d, .. }
        | Op::Unary { d, .. }
        | Op::Binary { d, .. }
        | Op::MulAdd { d, .. }
        | Op::MulAddLong { d, .. }
        | Op::MulHigh { d, .. }
        | Op::ToInt { d, .. }
        | Op::FloatBits { to_float: false, d, .. }
        | Op::ThreadPointer { d } => vec![d],
        Op::Access(a) => {
            let mut out = Vec::new();
            if a.load && !a.vector {
                out.extend([Some(a.t), a.second].into_iter().flatten());
            }
            if let Address::Before { n, .. } | Address::After { n, .. } = a.address {
                out.push(n);
            }
            out
        }
        Op::StoreExclusive { s, .. } => vec![s],
        Op::LoadExclusive { t, second, .. } => [Some(t), second].into_iter().flatten().collect(),
        Op::Atomic { s, t, .. } => vec![s, t],
        Op::Vector(v) => vec![v.d, v.n],
        Op::Unknown(w) | Op::System(_, w) => vec![w as u8 & 31],
        _ => Vec::new(),
    };
    out.retain(|r| *r != LAST);
    out
}
