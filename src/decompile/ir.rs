//! Intermediate representation shared by every decompilation step.

use crate::ctype::CType;
use crate::model::CaseMap;
use crate::objects::Action;
use std::collections::{BTreeMap, BTreeSet};

/// Index into `Func::vars`.
pub type VarId = usize;
pub type BlockId = usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Un {
    Neg,
    Not,
    FNeg,
    FSqrt,
    FAbs,
    /// True when the operand is zero.
    LogNot,
    Bswap,
    Popcount,
    TrailingZeros,
    HighestBit,
    /// Number of zero bits above the highest one: all of them for zero.
    LeadingZeros,
    ReverseBits,
    FFloor,
    FCeil,
    FTrunc,
    /// Halfway cases go away from zero.
    FRound,
    /// Halfway cases go to the even number.
    FNearest,
}

impl Un {
    pub fn is_float(self) -> bool {
        use Un::*;
        matches!(self, FNeg | FSqrt | FAbs | FFloor | FCeil | FTrunc | FRound | FNearest)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Bin {
    Add,
    Sub,
    Mul,
    UDiv,
    SDiv,
    URem,
    SRem,
    And,
    Or,
    Xor,
    Shl,
    Shr,
    Sar,
    Rol,
    Ror,
    /// High half of a full multiplication.
    UMulHigh,
    SMulHigh,
    Eq,
    Ne,
    ULt,
    ULe,
    SLt,
    SLe,
    FAdd,
    FSub,
    FMul,
    FDiv,
    /// The second operand when either one is not a number.
    FMin,
    FMax,
    /// The other operand when one is not a number, like `fmin` and `fmax`.
    FMinNumber,
    FMaxNumber,
    FEq,
    FNe,
    FLt,
    FLe,
    /// Status word of the x87 unit after it compared two values.
    FStatus,
    /// True when either operand is not a number.
    FUnordered,
    LogAnd,
    LogOr,
}

impl Bin {
    pub fn is_compare(self) -> bool {
        use Bin::*;
        matches!(
            self,
            Eq | Ne | ULt | ULe | SLt | SLe | FEq | FNe | FLt | FLe | FUnordered | LogAnd | LogOr
        )
    }

    pub fn is_float(self) -> bool {
        use Bin::*;
        matches!(
            self,
            FAdd | FSub | FMul | FDiv | FMin | FMax | FMinNumber | FMaxNumber | FEq | FNe | FLt | FLe | FUnordered
        )
    }

    pub fn commutes(self) -> bool {
        matches!(self, Bin::Add | Bin::Mul | Bin::And | Bin::Or | Bin::Xor | Bin::Eq | Bin::Ne)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Cast {
    Zext,
    Sext,
    Trunc,
    SIntToFloat,
    UIntToFloat,
    /// Rounds towards zero.
    FloatToInt,
    FloatToUInt,
    /// Rounds to nearest.
    FloatRound,
    FloatToFloat,
    /// Same bits, other kind of register.
    BitsToFloat,
    FloatToBits,
    /// A value of a known type, kept as one that can be of any type.
    Boxed,
}

/// What produced the processor flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FlagOp {
    Sub,
    Add,
    Logic,
    /// Products that may not fit in the operand size.
    UnsignedMul,
    SignedMul,
    /// Only the result is meaningful.
    Result,
    Bit,
    Float,
    /// Whether the first value is zero, and as the carry, whether the second is.
    Zeros,
    /// ARM64 sets its carry the other way round for additions. Conditions keep
    /// the numbers they have for subtractions, so they need another reading.
    ArmAdd,
    ArmLogic,
    ArmFloat,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Callee {
    Address(u64),
    Import(String),
    Pointer(Box<Expr>),
    /// A member of an object, which is the first argument, and the function of
    /// the program behind it. The code can have a number instead of a name.
    Member { name: String, action: Action, function: Option<u64>, number: Option<i32> },
    /// The argument itself, seen as another type.
    Same,
    /// Another result of the call at the same address, in this register.
    Result(usize),
    /// What a `catch` receives, by its number in the function.
    Caught(usize),
    /// Throws an object of this type: its value, or what its constructor
    /// receives when it has a name. Without a type, throws again what was caught.
    Throw { what: Option<String>, maker: Option<String> },
    /// Makes an object of this class. The argument is the call of its
    /// constructor, whose first argument is the call that takes the memory.
    New(String),
    /// Destroys the object of the first argument and gives its memory back. The
    /// others are the calls that do it.
    Delete,
    /// A calculation that has no operator in C, by the name of the function that
    /// does it. Most only depend on their arguments.
    Value(&'static str),
    /// Starts the call of its argument, and goes on without waiting. The second
    /// argument is the function that the compiler goes through, when it is known.
    Start,
    /// The same, when the function returns.
    Later,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    /// Address of the call instruction.
    pub site: u64,
    pub callee: Callee,
    pub args: Vec<Expr>,
    /// Declared types of the first arguments, when the function is known.
    pub types: Vec<CType>,
    /// Arguments that were guessed: they are dropped when their value is unknown.
    pub guessed_from: usize,
    pub size: u8,
    pub float: bool,
    /// Type of the result, when the callee does not tell it.
    pub result: Option<CType>,
}

/// Calculations that give another result each time.
const CHANGING: [&str; 3] = ["bgh_clock", "bgh_random", super::syscalls::REQUEST];

impl Call {
    /// Only reads a property, like a value in memory.
    fn is_read(&self) -> bool {
        matches!(&self.callee, Callee::Member { action: Action::Get | Action::Name, .. } | Callee::Same | Callee::Result(_)) || self.is_value()
    }

    /// Always gives the same result for the same arguments.
    pub fn is_value(&self) -> bool {
        matches!(&self.callee, Callee::Value(name) if !CHANGING.contains(name))
    }

    /// Declared type of an argument. `Void` marks one without a declaration.
    pub fn declared(&self, index: usize) -> Option<&CType> {
        self.types.get(index).filter(|t| **t != CType::Void)
    }
}

/// Sizes are in bytes. Comparisons produce a one-byte 0 or 1.
#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Const(u64, u8),
    Float(f64, u8),
    /// An address inside the program: function, string or global data.
    Addr(u64),
    Var(VarId),
    /// The address of a text that the code writes piece by piece.
    Text(Box<str>),
    /// Address inside the stack frame, relative to the stack pointer at entry.
    Stack(i64),
    Load { addr: Box<Expr>, size: u8, float: bool },
    Un(Un, u8, Box<Expr>),
    Bin(Bin, u8, Box<Expr>, Box<Expr>),
    Cast(Cast, u8, u8, Box<Expr>),
    Select(Box<Expr>, Box<Expr>, Box<Expr>, u8),
    Call(Box<Call>),
    Flags { op: FlagOp, size: u8, a: Box<Expr>, b: Box<Expr>, result: Box<Expr> },
    /// Condition code applied to flags.
    Cond(u8, Box<Expr>),
    /// A value the decompiler could not determine. The tag is the address of
    /// the call that destroyed a register, `STACK_GUARD`, or 0.
    Unknown(u8, u64),
    /// Address of the data that the system keeps for the current thread.
    Thread(u8),
}

/// Added to the tag of a call: what it left in `edx`, which holds the upper
/// half of 64-bit results in 32-bit code.
pub const HIGH_HALF: u64 = 1 << 63;

/// Added to the tag of a call that gives no result: what it left in the register
/// for results.
pub const NO_RESULT: u64 = 1 << 62;

/// Added to the tag of a call: what it left in a register that can hold anything
/// after a call. Compilers never read it, but they can pass it on when the
/// function that receives it does not need it.
pub const UNSET: u64 = 1 << 61;

/// Tag of the random value that guards the stack frame.
pub const STACK_GUARD: u64 = 1;

/// The expressions directly inside something. They are looked at so often that
/// a list of them would take more time than the work itself.
pub struct Parts<'a> {
    list: std::slice::Iter<'a, Expr>,
    more: std::array::IntoIter<Option<&'a Expr>, 3>,
}

/// The same, to change them.
pub struct PartsMut<'a> {
    list: std::slice::IterMut<'a, Expr>,
    more: std::array::IntoIter<Option<&'a mut Expr>, 3>,
}

impl<'a> Parts<'a> {
    fn of(more: [Option<&'a Expr>; 3]) -> Self {
        Parts { list: [].iter(), more: more.into_iter() }
    }
}

impl<'a> PartsMut<'a> {
    fn of(more: [Option<&'a mut Expr>; 3]) -> Self {
        PartsMut { list: [].iter_mut(), more: more.into_iter() }
    }
}

impl<'a> Iterator for Parts<'a> {
    type Item = &'a Expr;

    fn next(&mut self) -> Option<&'a Expr> {
        self.list.next().or_else(|| self.more.next().flatten())
    }
}

impl<'a> Iterator for PartsMut<'a> {
    type Item = &'a mut Expr;

    fn next(&mut self) -> Option<&'a mut Expr> {
        self.list.next().or_else(|| self.more.next().flatten())
    }
}

impl Expr {
    /// True when both expressions always have the same value.
    pub fn same_value(&self, other: &Expr) -> bool {
        self == other && !self.any(&mut |e| matches!(e, Expr::Unknown(_, 0)) || matches!(e, Expr::Call(c) if !c.is_value()) || e.is_unset())
    }

    /// Only what a call left in a register.
    pub fn is_unset(&self) -> bool {
        matches!(self, Expr::Unknown(_, tag) if tag & UNSET != 0)
    }

    pub fn int(value: u64, size: u8) -> Expr {
        Expr::Const(value & mask(size), size)
    }

    pub fn bin(op: Bin, size: u8, a: Expr, b: Expr) -> Expr {
        Expr::Bin(op, size, Box::new(a), Box::new(b))
    }

    pub fn un(op: Un, size: u8, a: Expr) -> Expr {
        Expr::Un(op, size, Box::new(a))
    }

    pub fn cast(op: Cast, from: u8, to: u8, a: Expr) -> Expr {
        if from == to && matches!(op, Cast::Zext | Cast::Sext | Cast::Trunc | Cast::FloatToFloat) {
            return a;
        }
        Expr::Cast(op, from, to, Box::new(a))
    }

    pub fn load(addr: Expr, size: u8) -> Expr {
        Expr::Load { addr: Box::new(addr), size, float: false }
    }

    pub fn as_const(&self) -> Option<u64> {
        match self {
            Expr::Const(v, _) => Some(*v),
            _ => None,
        }
    }

    pub fn is_const(&self, value: u64) -> bool {
        self.as_const() == Some(value)
    }

    pub fn children(&self) -> Parts<'_> {
        match self {
            Expr::Load { addr, .. } => Parts::of([Some(addr), None, None]),
            Expr::Un(_, _, a) | Expr::Cast(_, _, _, a) | Expr::Cond(_, a) => Parts::of([Some(a), None, None]),
            Expr::Bin(_, _, a, b) => Parts::of([Some(a), Some(b), None]),
            Expr::Select(a, b, c, _) => Parts::of([Some(a), Some(b), Some(c)]),
            Expr::Flags { a, b, result, .. } => Parts::of([Some(a), Some(b), Some(result)]),
            Expr::Call(c) => {
                let pointer = if let Callee::Pointer(p) = &c.callee { Some(&**p) } else { None };
                Parts { list: c.args.iter(), more: [pointer, None, None].into_iter() }
            }
            _ => Parts::of([None, None, None]),
        }
    }

    pub fn children_mut(&mut self) -> PartsMut<'_> {
        match self {
            Expr::Load { addr, .. } => PartsMut::of([Some(addr), None, None]),
            Expr::Un(_, _, a) | Expr::Cast(_, _, _, a) | Expr::Cond(_, a) => PartsMut::of([Some(a), None, None]),
            Expr::Bin(_, _, a, b) => PartsMut::of([Some(a), Some(b), None]),
            Expr::Select(a, b, c, _) => PartsMut::of([Some(a), Some(b), Some(c)]),
            Expr::Flags { a, b, result, .. } => PartsMut::of([Some(a), Some(b), Some(result)]),
            Expr::Call(c) => {
                let pointer = if let Callee::Pointer(p) = &mut c.callee { Some(&mut **p) } else { None };
                PartsMut { list: c.args.iter_mut(), more: [pointer, None, None].into_iter() }
            }
            _ => PartsMut::of([None, None, None]),
        }
    }

    pub fn visit(&self, f: &mut dyn FnMut(&Expr)) {
        f(self);
        for c in self.children() {
            c.visit(f);
        }
    }

    /// Visits children before their parent.
    pub fn visit_mut(&mut self, f: &mut dyn FnMut(&mut Expr)) {
        for c in self.children_mut() {
            c.visit_mut(f);
        }
        f(self);
    }

    /// The arguments of the calls that are inside.
    pub fn arguments(&self) -> Vec<&Expr> {
        let own = if let Expr::Call(c) = self { &c.args[..] } else { &[] };
        own.iter().chain(self.children().into_iter().flat_map(Expr::arguments)).collect()
    }

    pub fn any(&self, f: &mut dyn FnMut(&Expr) -> bool) -> bool {
        f(self) || self.children().into_iter().any(|c| c.any(f))
    }

    pub fn reads_memory(&self) -> bool {
        self.any(&mut |e| matches!(e, Expr::Load { .. }) || e.is_property())
    }

    /// Reads a property of an object.
    pub fn is_property(&self) -> bool {
        matches!(self, Expr::Call(c) if c.is_read() && !c.is_value())
    }

    /// Calls a function, which can do anything.
    pub fn has_call(&self) -> bool {
        self.any(&mut |e| matches!(e, Expr::Call(c) if !c.is_read()))
    }

    pub fn nodes(&self) -> usize {
        1 + self.children().map(|c| c.nodes()).sum::<usize>()
    }
}

/// The most bytes of a number. What is larger is an object that the code moves.
pub const LARGEST_NUMBER: u8 = 8;

pub fn mask(size: u8) -> u64 {
    if size >= 8 { u64::MAX } else { (1 << (8 * u32::from(size))) - 1 }
}

pub fn sign_extend(value: u64, size: u8) -> i64 {
    let shift = 64 - 8 * u32::from(size.clamp(1, 8));
    ((value << shift) as i64) >> shift
}

/// Addresses of the instructions that something comes from, in order.
#[derive(Debug, Clone, Default)]
pub struct Origins(Vec<u64>);

impl Origins {
    pub fn at(addr: u64) -> Origins {
        Origins(vec![addr])
    }

    pub fn add(&mut self, other: &Origins) {
        for a in &other.0 {
            if let Err(i) = self.0.binary_search(a) {
                self.0.insert(i, *a);
            }
        }
    }

    pub fn with(mut self, other: &Origins) -> Origins {
        self.add(other);
        self
    }

    pub fn addresses(&self) -> &[u64] {
        &self.0
    }
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Assign(VarId, Expr, Origins),
    Store { addr: Expr, size: u8, float: bool, value: Expr, from: Origins },
    /// An expression evaluated for its side effects.
    Eval(Expr, Origins),
    /// An instruction that was not translated, shown as a comment.
    Asm(u64, String),
}

impl Stmt {
    pub fn exprs(&self) -> Parts<'_> {
        match self {
            Stmt::Assign(_, e, _) | Stmt::Eval(e, _) => Parts::of([Some(e), None, None]),
            Stmt::Store { addr, value, .. } => Parts::of([Some(addr), Some(value), None]),
            Stmt::Asm(..) => Parts::of([None, None, None]),
        }
    }

    pub fn exprs_mut(&mut self) -> PartsMut<'_> {
        match self {
            Stmt::Assign(_, e, _) | Stmt::Eval(e, _) => PartsMut::of([Some(e), None, None]),
            Stmt::Store { addr, value, .. } => PartsMut::of([Some(addr), Some(value), None]),
            Stmt::Asm(..) => PartsMut::of([None, None, None]),
        }
    }

    pub fn origins(&self) -> Origins {
        match self {
            Stmt::Assign(_, _, o) | Stmt::Eval(_, o) | Stmt::Store { from: o, .. } => o.clone(),
            Stmt::Asm(addr, _) => Origins::at(*addr),
        }
    }

    /// Addresses of the instructions that it comes from.
    pub fn addresses(&self) -> &[u64] {
        match self {
            Stmt::Assign(_, _, o) | Stmt::Eval(_, o) | Stmt::Store { from: o, .. } => o.addresses(),
            Stmt::Asm(addr, _) => std::slice::from_ref(addr),
        }
    }

    pub fn add_origins(&mut self, new: &Origins) {
        match self {
            Stmt::Assign(_, _, o) | Stmt::Eval(_, o) | Stmt::Store { from: o, .. } => o.add(new),
            Stmt::Asm(..) => {}
        }
    }

    pub fn has_effect(&self) -> bool {
        match self {
            Stmt::Assign(_, e, _) => e.has_call(),
            _ => true,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Term {
    Jump(BlockId),
    Branch(Expr, BlockId, BlockId),
    Switch(Expr, Vec<(i64, BlockId)>, BlockId),
    Return(Vec<Expr>),
    /// The last call of the block can throw. Goes on at the first block, or at
    /// one of the others when the exception is caught there.
    Try(BlockId, Vec<BlockId>),
    /// A whole `try`: the code that it protects, each `catch`, and where the
    /// code goes on. Takes the place of the others once variables are final.
    Covered { body: BlockId, caught: Vec<BlockId>, after: Option<BlockId> },
    /// Execution does not continue: after `exit`, or an invalid instruction.
    Stop,
}

impl Term {
    pub fn targets(&self) -> Vec<BlockId> {
        match self {
            Term::Jump(t) => vec![*t],
            Term::Branch(_, a, b) => vec![*a, *b],
            Term::Try(next, caught) => std::iter::once(next).chain(caught).copied().collect(),
            Term::Covered { body, caught, after } => std::iter::once(body).chain(caught).chain(after).copied().collect(),
            Term::Switch(_, cases, default) => {
                let mut out: Vec<BlockId> = Vec::new();
                for t in cases.iter().map(|c| c.1).chain([*default]) {
                    if !out.contains(&t) {
                        out.push(t);
                    }
                }
                out
            }
            Term::Return(_) | Term::Stop => Vec::new(),
        }
    }

    pub fn targets_mut(&mut self) -> Vec<&mut BlockId> {
        match self {
            Term::Jump(t) => vec![t],
            Term::Branch(_, a, b) => vec![a, b],
            Term::Try(next, caught) => std::iter::once(next).chain(caught).collect(),
            Term::Covered { body, caught, after } => std::iter::once(body).chain(caught).chain(after).collect(),
            Term::Switch(_, cases, default) => cases.iter_mut().map(|c| &mut c.1).chain([default]).collect(),
            Term::Return(_) | Term::Stop => Vec::new(),
        }
    }

    pub fn exprs(&self) -> Parts<'_> {
        match self {
            Term::Branch(e, ..) | Term::Switch(e, ..) => Parts::of([Some(e), None, None]),
            Term::Return(values) => Parts { list: values.iter(), more: [None, None, None].into_iter() },
            _ => Parts::of([None, None, None]),
        }
    }

    pub fn exprs_mut(&mut self) -> PartsMut<'_> {
        match self {
            Term::Branch(e, ..) | Term::Switch(e, ..) => PartsMut::of([Some(e), None, None]),
            Term::Return(values) => PartsMut { list: values.iter_mut(), more: [None, None, None].into_iter() },
            _ => PartsMut::of([None, None, None]),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Phi {
    pub var: VarId,
    /// One value per predecessor.
    pub args: Vec<(BlockId, Expr)>,
}

#[derive(Debug, Clone)]
pub struct Block {
    pub addr: u64,
    pub phis: Vec<Phi>,
    pub stmts: Vec<Stmt>,
    pub term: Term,
    /// Where `term` comes from.
    pub from: Origins,
}

/// Where a variable came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Origin {
    Register(u8),
    StackSlot(i64),
    /// Another value kept in the slot of a variable that has a name.
    Named(i64),
    Temp,
}

#[derive(Debug, Clone)]
pub struct Var {
    pub size: u8,
    pub float: bool,
    pub origin: Origin,
    /// Set when the variable holds a value received by the function.
    pub param: Option<usize>,
    /// The variable of the source that it holds.
    pub source: Option<Named>,
}

/// A variable of the source, by its position in the symbols.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Named {
    pub variable: u32,
    /// It belongs to the function, and not to one copied inside it.
    pub own: bool,
}

/// Locations 0-31 are general registers, then come the low halves of vector
/// registers, their high halves, the flags, the x87 stack from its bottom, and
/// the x87 status word.
pub const VECTOR: usize = 32;
pub const VECTOR_HIGH: usize = 64;
pub const FLAGS: usize = 96;
pub const FP_STACK: usize = 97;
pub const FP_STATUS: usize = 105;
pub const LOCATIONS: usize = 106;

#[derive(Debug, Clone)]
pub struct Func {
    pub addr: u64,
    /// Size of an address in bytes.
    pub word: u8,
    pub blocks: Vec<Block>,
    pub vars: Vec<Var>,
    /// Where the variables of the stack that stay in memory start.
    pub starts: BTreeSet<i64>,
    /// Lowest place of the stack pointer.
    pub bottom: i64,
    /// Stack slots that the symbols give a name.
    pub named: BTreeSet<i64>,
    /// Declared sizes of parameters, which narrowing keeps.
    pub widths: BTreeMap<VarId, u8>,
    /// Where the values come from that a phi takes, once they are constants:
    /// by variable and address of the block before.
    pub inputs: BTreeMap<(VarId, u64), Origins>,
    /// Tables of bytes that give the cases of switches.
    pub maps: Vec<CaseMap>,
    /// Variables of the stack can be temporaries of the compiler.
    pub loose: bool,
    /// Calls to a method of an object, by their address.
    pub methods: BTreeSet<u64>,
    /// What each `catch` receives. Nothing for any type.
    pub caught: Vec<Option<String>>,
    /// Results that a call writes where the caller of this function wants its
    /// own: by call and register, the parameter with this place.
    pub passed: BTreeMap<(u64, usize), VarId>,
}

impl Func {
    /// A function without any code, that has a variable for each register.
    pub fn new(addr: u64, word: u8) -> Func {
        let mut func = Func {
            addr,
            word,
            blocks: Vec::new(),
            vars: Vec::new(),
            starts: BTreeSet::new(),
            bottom: 0,
            named: BTreeSet::new(),
            widths: BTreeMap::new(),
            inputs: BTreeMap::new(),
            maps: Vec::new(),
            loose: false,
            methods: BTreeSet::new(),
            caught: Vec::new(),
            passed: BTreeMap::new(),
        };
        for n in 0..LOCATIONS {
            let size = match n {
                FLAGS => 1,
                VECTOR..FLAGS | FP_STACK..FP_STATUS => 8,
                FP_STATUS => 2,
                _ => word,
            };
            func.new_var(size, Origin::Register(n as u8));
        }
        func
    }

    pub fn new_var(&mut self, size: u8, origin: Origin) -> VarId {
        self.vars.push(Var { size, float: false, origin, param: None, source: None });
        self.vars.len() - 1
    }

    /// Gives a variable its value, everywhere.
    pub fn set(&mut self, v: VarId, value: u64) {
        let size = self.vars[v].size;
        self.for_each_expr_mut(&mut |e| {
            e.visit_mut(&mut |e| {
                if *e == Expr::Var(v) {
                    *e = Expr::int(value, size);
                }
            })
        });
    }

    pub fn predecessors(&self) -> Vec<Vec<BlockId>> {
        let mut out = vec![Vec::new(); self.blocks.len()];
        for (i, b) in self.blocks.iter().enumerate() {
            for t in b.term.targets() {
                out[t].push(i);
            }
        }
        out
    }

    pub fn size_of(&self, e: &Expr) -> u8 {
        match e {
            Expr::Const(_, s) | Expr::Float(_, s) | Expr::Unknown(s, _) | Expr::Thread(s) => *s,
            Expr::Addr(_) | Expr::Text(_) | Expr::Stack(_) => self.word,
            Expr::Var(v) => self.vars[*v].size,
            Expr::Load { size, .. } => *size,
            Expr::Un(Un::LogNot, ..) | Expr::Cond(..) => 1,
            Expr::Un(_, s, _) | Expr::Select(_, _, _, s) => *s,
            Expr::Bin(op, s, ..) => if op.is_compare() { 1 } else { *s },
            Expr::Cast(_, _, to, _) => *to,
            Expr::Call(c) => c.size,
            Expr::Flags { .. } => 1,
        }
    }

    /// Calls `f` on every expression, outermost first.
    pub fn for_each_expr(&self, f: &mut dyn FnMut(&Expr)) {
        for b in &self.blocks {
            for p in &b.phis {
                p.args.iter().for_each(|(_, e)| f(e));
            }
            for s in &b.stmts {
                s.exprs().into_iter().for_each(&mut *f);
            }
            b.term.exprs().into_iter().for_each(&mut *f);
        }
    }

    pub fn for_each_expr_mut(&mut self, f: &mut dyn FnMut(&mut Expr)) {
        for b in &mut self.blocks {
            for p in &mut b.phis {
                p.args.iter_mut().for_each(|(_, e)| f(e));
            }
            for s in &mut b.stmts {
                s.exprs_mut().into_iter().for_each(&mut *f);
            }
            b.term.exprs_mut().into_iter().for_each(&mut *f);
        }
    }

    /// Gives back the memory that only the work on the function needed: it is
    /// kept with all the others from now on. The variables without any use go,
    /// so the others get another number, in the same order. Gives the new
    /// number of each.
    pub fn pack(&mut self, params: &[Option<VarId>]) -> Vec<Option<VarId>> {
        let mut kept = vec![false; self.vars.len()];
        params.iter().flatten().chain(self.passed.values()).for_each(|v| kept[*v] = true);
        for b in &self.blocks {
            b.phis.iter().for_each(|p| kept[p.var] = true);
            for s in &b.stmts {
                if let Stmt::Assign(v, ..) = s {
                    kept[*v] = true;
                }
            }
        }
        for (v, count) in self.use_counts().into_iter().enumerate() {
            kept[v] |= count > 0;
        }
        let mut next = 0..;
        let numbers: Vec<Option<VarId>> = kept.iter().map(|k| if *k { next.next() } else { None }).collect();
        let number = |v: &mut VarId| *v = numbers[*v].expect("a variable with a use is kept");

        let mut kept = kept.iter();
        self.vars.retain(|_| *kept.next().unwrap());
        self.vars.shrink_to_fit();
        self.passed.values_mut().for_each(number);
        self.widths.clear();
        self.inputs.clear();
        self.for_each_expr_mut(&mut |e| {
            e.visit_mut(&mut |e| {
                if let Expr::Var(v) = e {
                    number(v);
                }
            })
        });
        for b in &mut self.blocks {
            b.phis.iter_mut().for_each(|p| number(&mut p.var));
            b.phis.shrink_to_fit();
            for s in &mut b.stmts {
                match s {
                    Stmt::Assign(v, _, from) => {
                        number(v);
                        from.0.shrink_to_fit();
                    }
                    Stmt::Store { from, .. } | Stmt::Eval(_, from) => from.0.shrink_to_fit(),
                    Stmt::Asm(..) => {}
                }
            }
            b.stmts.shrink_to_fit();
        }
        self.blocks.shrink_to_fit();
        numbers
    }

    /// Number of times each variable is read.
    pub fn use_counts(&self) -> Vec<usize> {
        let mut counts = vec![0; self.vars.len()];
        self.for_each_expr(&mut |e| {
            e.visit(&mut |e| {
                if let Expr::Var(v) = e {
                    counts[*v] += 1;
                }
            })
        });
        counts
    }
}
