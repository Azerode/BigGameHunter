//! Expressions and statements rebuilt from the intermediate code. They follow
//! the rules of .NET, not yet those of a language.

use super::names::LocalName;
use super::signature::{Signature, Type};
use super::{FieldRef, Member, MethodRef};
use std::collections::BTreeSet;

pub type VarId = usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// The object that a method works on.
    This,
    Param(usize),
    Local(usize),
    /// A value that the code only kept on its stack.
    Slot,
}

#[derive(Debug, Clone)]
pub struct Var {
    pub origin: Origin,
    pub ty: Type,
    /// The code takes its address, so other code can change it.
    pub shared: bool,
    pub pinned: bool,
    /// Several methods use it: the one that has it, and those inside.
    pub captured: bool,
    /// The compiler added it.
    pub temporary: bool,
    /// The name that something says it had.
    pub name: Option<String>,
    /// The names that symbols give to it, in parts of the method.
    pub names: Vec<LocalName>,
}

/// A method written inside another one. Its variables are in the list of the
/// method around it.
#[derive(Debug, Clone)]
pub struct Lambda {
    pub method: usize,
    /// Address of its first instruction. The places in the body start there.
    pub addr: u64,
    pub params: Vec<VarId>,
    /// The variables that belong to it.
    pub own: BTreeSet<VarId>,
    pub body: Vec<Stmt>,
    /// It waits for results.
    pub is_async: bool,
}

impl PartialEq for Lambda {
    fn eq(&self, other: &Lambda) -> bool {
        self.method == other.method && self.params == other.params
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    And,
    Or,
    Xor,
    Shl,
    Shr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Test {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl Test {
    pub fn opposite(self) -> Test {
        match self {
            Test::Eq => Test::Ne,
            Test::Ne => Test::Eq,
            Test::Lt => Test::Ge,
            Test::Ge => Test::Lt,
            Test::Gt => Test::Le,
            Test::Le => Test::Gt,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub kind: Kind,
    pub ty: Type,
    /// Place of the instruction that made it.
    pub at: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub method: MethodRef,
    pub object: Option<Expr>,
    pub args: Vec<Expr>,
    /// Calls this very method, not the one that a derived class puts instead.
    pub direct: bool,
}

/// A property or an event, as a place to read or to write.
#[derive(Debug, Clone, PartialEq)]
pub struct Access {
    pub name: String,
    /// The method that the code calls for it.
    pub method: MethodRef,
    pub object: Option<Expr>,
    /// What is between brackets.
    pub args: Vec<Expr>,
    pub direct: bool,
}

/// A part of a text with values inside.
#[derive(Debug, Clone, PartialEq)]
pub enum Piece {
    Text(Vec<u16>),
    /// A value with the type that the method takes, its width and its format.
    Value { value: Expr, ty: Type, width: i64, format: Option<Vec<u16>> },
}

impl Piece {
    fn value(&self) -> Option<&Expr> {
        if let Piece::Value { value, .. } = self { Some(value) } else { None }
    }

    fn value_mut(&mut self) -> Option<&mut Expr> {
        if let Piece::Value { value, .. } = self { Some(value) } else { None }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Null,
    /// Its type tells what it is: a number, a character, a boolean or the
    /// value of an enumeration.
    Int(i64),
    Float(f64),
    Text(Vec<u16>),
    Var(VarId),
    Field(Option<Box<Expr>>, FieldRef),
    Property(Box<Access>),
    Element(Box<Expr>, Vec<Expr>),
    /// What an address leads to.
    Deref(Box<Expr>),
    Address(Box<Expr>),
    /// The same, for a method that only writes there.
    Given(Box<Expr>),
    Neg(Box<Expr>),
    BitNot(Box<Expr>),
    Not(Box<Expr>),
    /// Different from zero, false or null.
    Truth(Box<Expr>),
    /// An argument given by its name.
    Named(String, Box<Expr>),
    /// `unsigned` and `checked` for the numbers that the instruction expects.
    Binary { op: Op, unsigned: bool, checked: bool, left: Box<Expr>, right: Box<Expr> },
    /// For numbers with a decimal point, `unsigned` also accepts those that
    /// cannot be compared.
    Compare { test: Test, unsigned: bool, left: Box<Expr>, right: Box<Expr> },
    Both(Box<Expr>, Box<Expr>),
    Either(Box<Expr>, Box<Expr>),
    /// The first one, or the second when it is null.
    OrElse(Box<Expr>, Box<Expr>),
    Choose(Box<[Expr; 3]>),
    Call(Box<Call>),
    CallPointer(Box<Expr>, Box<Signature>, Vec<Expr>),
    New(Box<MethodRef>, Vec<Expr>),
    NewArray(Type, Vec<Expr>),
    /// An array and its content.
    ArrayOf(Type, Vec<Expr>),
    /// A number of another type. `unsigned` tells how to read the first one.
    Convert { unsigned: bool, checked: bool, from: Box<Expr> },
    /// To the type of the expression, or an exception.
    Cast(Box<Expr>),
    /// To the type of the expression, or null.
    As(Box<Expr>),
    /// Whether it has this type.
    Is(Box<Expr>, Type),
    /// A value put in an object.
    Boxed(Box<Expr>),
    SizeOf(Type),
    /// What `typeof` and similar operators start from.
    Token(Member),
    Default,
    /// A method as a value, with its object when it can be replaced.
    Function(Option<Box<Expr>>, Box<MethodRef>),
    Lambda(Box<Lambda>),
    /// Waits for a result.
    Await(Box<Expr>),
    /// Gives a value before going on, or stops.
    Yield(Option<Box<Expr>>),
    /// An object and what the code puts in it at once.
    Filled(Box<Expr>, Vec<Expr>),
    /// `object?.access`: the access starts from `Itself`.
    Unless(Box<Expr>, Box<Expr>),
    /// The object that braces complete, or that `?.` found.
    Itself,
    Interpolated(Vec<Piece>),
    /// A variable declared where a method fills it. `None` when nothing reads
    /// it later.
    Fresh(Option<VarId>),
    /// These variables start to exist here, each time the code comes by.
    Opens(Vec<VarId>),
    Length(Box<Expr>),
    Assign(Box<Expr>, Box<Expr>),
    Compound { op: Op, checked: bool, target: Box<Expr>, value: Box<Expr> },
    /// Adds or removes one. The value is the old one when it comes `after`.
    Step { up: bool, after: bool, target: Box<Expr> },
    /// Memory that lasts as long as the method, in bytes.
    StackAlloc(Box<Expr>),
    /// An operation that the language only has as a function.
    Helper(&'static str, Vec<Expr>),
    /// Something that was not recovered, and why.
    Lost(String),
}

#[derive(Debug, Clone)]
pub struct Catch {
    /// `None` when it was not recovered.
    pub ty: Option<Type>,
    /// The variable that receives the exception.
    pub var: Option<VarId>,
    pub when: Option<Expr>,
    pub body: Vec<Stmt>,
}

#[derive(Debug, Clone)]
pub struct Section {
    /// Values, and whether it is also for all the others.
    pub values: Vec<i64>,
    pub default: bool,
    pub body: Vec<Stmt>,
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Do(Expr),
    If(Expr, Vec<Stmt>, Vec<Stmt>),
    /// Forever, until something leaves it.
    Loop(Vec<Stmt>),
    While(Expr, Vec<Stmt>),
    DoWhile(Vec<Stmt>, Expr),
    /// Start, condition, step and body.
    For(Vec<Expr>, Option<Expr>, Vec<Expr>, Vec<Stmt>),
    Switch(Expr, Vec<Section>),
    /// Body, answers to exceptions, what always runs, and what runs after an
    /// exception that is not answered.
    Try { body: Vec<Stmt>, catches: Vec<Catch>, finally: Option<Vec<Stmt>>, fault: Option<Vec<Stmt>> },
    /// The first use of a variable, with its first value.
    Declare(VarId, Option<Expr>),
    /// An address that must not move while the body runs.
    Fixed(VarId, Expr, Vec<Stmt>),
    /// For each value of a list.
    Foreach(VarId, Expr, Vec<Stmt>),
    /// Frees a value once the body has run.
    Using(Option<VarId>, Expr, Vec<Stmt>),
    /// Only one thread at a time runs the body.
    Lock(Expr, Vec<Stmt>),
    Return(Option<Expr>, u32),
    /// Without a value, the exception continues.
    Throw(Option<Expr>, u32),
    Break,
    Continue,
    Goto(u32),
    /// The place of a block, for the jumps to it.
    Label(u32),
    /// A function that only this method can call.
    Local(Box<Lambda>),
}

impl Expr {
    pub fn new(kind: Kind, ty: Type, at: u32) -> Expr {
        Expr { kind, ty, at }
    }

    pub fn int(n: i64, at: u32) -> Expr {
        Expr::new(Kind::Int(n), Type::I4, at)
    }

    pub fn boxed(self) -> Box<Expr> {
        Box::new(self)
    }

    /// Parts in the order in which they are computed. The place that an
    /// assignment changes is not a part, but what leads to it is.
    pub fn parts(&self) -> Vec<&Expr> {
        use Kind::*;
        match &self.kind {
            Null | Int(_) | Float(_) | Text(_) | Var(_) | Lambda(_) | Opens(_) | SizeOf(_) | Token(_) | Default | Lost(_) | Itself | Fresh(_) | Yield(None) | Field(None, _) | Function(None, _) => Vec::new(),
            Field(Some(e), _) | Await(e) | Yield(Some(e)) | Deref(e) | Address(e) | Given(e) | Neg(e) | BitNot(e) | Not(e) | Truth(e) | Named(_, e) | Cast(e) | As(e) | Is(e, _) | Boxed(e) | Function(Some(e), _) | Length(e) | StackAlloc(e) => vec![e],
            Convert { from, .. } => vec![from],
            Property(a) => a.object.iter().chain(&a.args).collect(),
            Filled(a, i) => std::iter::once(&**a).chain(i).collect(),
            Interpolated(p) => p.iter().filter_map(Piece::value).collect(),
            Element(a, i) => std::iter::once(&**a).chain(i).collect(),
            Binary { left, right, .. } | Compare { left, right, .. } | Both(left, right) | Either(left, right) | OrElse(left, right) | Unless(left, right) => vec![left, right],
            Choose(three) => three.iter().collect(),
            Call(c) => c.object.iter().chain(&c.args).collect(),
            CallPointer(f, _, args) => args.iter().chain([&**f]).collect(),
            New(_, args) | NewArray(_, args) | ArrayOf(_, args) | Helper(_, args) => args.iter().collect(),
            Assign(place, value) | Compound { target: place, value, .. } => {
                let mut out = place.parts();
                out.push(value);
                out
            }
            Step { target, .. } => target.parts(),
        }
    }

    pub fn parts_mut(&mut self) -> Vec<&mut Expr> {
        use Kind::*;
        match &mut self.kind {
            Null | Int(_) | Float(_) | Text(_) | Var(_) | Lambda(_) | Opens(_) | SizeOf(_) | Token(_) | Default | Lost(_) | Itself | Fresh(_) | Yield(None) | Field(None, _) | Function(None, _) => Vec::new(),
            Field(Some(e), _) | Await(e) | Yield(Some(e)) | Deref(e) | Address(e) | Given(e) | Neg(e) | BitNot(e) | Not(e) | Truth(e) | Named(_, e) | Cast(e) | As(e) | Is(e, _) | Boxed(e) | Function(Some(e), _) | Length(e) | StackAlloc(e) => vec![e],
            Convert { from, .. } => vec![from],
            Property(a) => a.object.iter_mut().chain(&mut a.args).collect(),
            Filled(a, i) => std::iter::once(&mut **a).chain(i).collect(),
            Interpolated(p) => p.iter_mut().filter_map(Piece::value_mut).collect(),
            Element(a, i) => std::iter::once(&mut **a).chain(i).collect(),
            Binary { left, right, .. } | Compare { left, right, .. } | Both(left, right) | Either(left, right) | OrElse(left, right) | Unless(left, right) => vec![left, right],
            Choose(three) => three.iter_mut().collect(),
            Call(c) => c.object.iter_mut().chain(&mut c.args).collect(),
            CallPointer(f, _, args) => args.iter_mut().chain([&mut **f]).collect(),
            New(_, args) | NewArray(_, args) | ArrayOf(_, args) | Helper(_, args) => args.iter_mut().collect(),
            Assign(place, value) | Compound { target: place, value, .. } => {
                let mut out = place.parts_mut();
                out.push(value);
                out
            }
            Step { target, .. } => target.parts_mut(),
        }
    }

    /// Calls `f` for the expression and everything inside, places included.
    pub fn walk<'a>(&'a self, f: &mut dyn FnMut(&'a Expr)) {
        f(self);
        if let Kind::Assign(place, _) | Kind::Compound { target: place, .. } | Kind::Step { target: place, .. } = &self.kind {
            f(place);
        }
        self.parts().into_iter().for_each(|p| p.walk(f));
    }

    pub fn is_constant(&self) -> bool {
        matches!(self.kind, Kind::Null | Kind::Int(_) | Kind::Float(_) | Kind::Text(_) | Kind::SizeOf(_) | Kind::Token(_) | Kind::Default)
    }
}

/// The opposite of a condition.
pub fn not(e: Expr) -> Expr {
    let at = e.at;
    let kind = match e.kind {
        Kind::Not(inner) if inner.ty == Type::Bool => return *inner,
        // The other comparisons depend on the type, which is not certain yet.
        Kind::Compare { test: test @ (Test::Eq | Test::Ne), unsigned, left, right } => Kind::Compare { test: test.opposite(), unsigned, left, right },
        kind => Kind::Not(Expr { kind, ..e }.boxed()),
    };
    Expr::new(kind, Type::Bool, at)
}

/// Calls `f` for the methods written directly inside some statements.
pub fn lambdas<'a>(code: &'a [Stmt], f: &mut dyn FnMut(&'a Lambda)) {
    for s in code {
        s.walk(&mut |s| {
            if let Stmt::Local(l) = s {
                f(l);
            }
            for e in s.exprs() {
                e.walk(&mut |e| {
                    if let Kind::Lambda(l) = &e.kind {
                        f(l);
                    }
                });
            }
        });
    }
}

pub fn lambdas_mut(code: &mut [Stmt], f: &mut dyn FnMut(&mut Lambda)) {
    fn inside(e: &mut Expr, f: &mut dyn FnMut(&mut Lambda)) {
        if let Kind::Lambda(l) = &mut e.kind {
            f(l);
        }
        e.parts_mut().into_iter().for_each(|p| inside(p, f));
    }
    for s in code {
        if let Stmt::Local(l) = s {
            f(l);
        }
        s.exprs_mut().into_iter().for_each(|e| inside(e, f));
        s.blocks_mut().into_iter().for_each(|b| lambdas_mut(b, f));
    }
}

impl Stmt {
    /// Whether the statement that follows can be reached from here. A jump out
    /// of a loop is found by the caller.
    pub fn ends(&self) -> bool {
        match self {
            Stmt::Return(..) | Stmt::Throw(..) | Stmt::Break | Stmt::Continue | Stmt::Goto(_) | Stmt::Do(Expr { kind: Kind::Yield(None), .. }) => true,
            Stmt::If(_, then, other) => ends(then) && ends(other),
            Stmt::Loop(body) => !breaks(body),
            Stmt::Fixed(_, _, body) | Stmt::Using(_, _, body) | Stmt::Lock(_, body) => ends(body),
            Stmt::Try { body, catches, finally, .. } => ends(body) && catches.iter().all(|c| ends(&c.body)) || finally.as_ref().is_some_and(|f| ends(f)),
            Stmt::Switch(_, sections) => sections.iter().any(|s| s.default) && sections.iter().all(|s| ends(&s.body) && !breaks(&s.body)),
            _ => false,
        }
    }

    /// The lists of statements inside.
    pub fn blocks(&self) -> Vec<&Vec<Stmt>> {
        match self {
            Stmt::If(_, a, b) => vec![a, b],
            Stmt::Loop(b) | Stmt::While(_, b) | Stmt::DoWhile(b, _) | Stmt::For(_, _, _, b) | Stmt::Fixed(_, _, b) | Stmt::Foreach(_, _, b) | Stmt::Using(_, _, b) | Stmt::Lock(_, b) => vec![b],
            Stmt::Switch(_, s) => s.iter().map(|s| &s.body).collect(),
            Stmt::Try { body, catches, finally, fault } => std::iter::once(body).chain(catches.iter().map(|c| &c.body)).chain(finally).chain(fault).collect(),
            _ => Vec::new(),
        }
    }

    pub fn blocks_mut(&mut self) -> Vec<&mut Vec<Stmt>> {
        match self {
            Stmt::If(_, a, b) => vec![a, b],
            Stmt::Loop(b) | Stmt::While(_, b) | Stmt::DoWhile(b, _) | Stmt::For(_, _, _, b) | Stmt::Fixed(_, _, b) | Stmt::Foreach(_, _, b) | Stmt::Using(_, _, b) | Stmt::Lock(_, b) => vec![b],
            Stmt::Switch(_, s) => s.iter_mut().map(|s| &mut s.body).collect(),
            Stmt::Try { body, catches, finally, fault } => std::iter::once(body).chain(catches.iter_mut().map(|c| &mut c.body)).chain(finally).chain(fault).collect(),
            _ => Vec::new(),
        }
    }

    /// The expressions of the statement itself, in order.
    pub fn exprs(&self) -> Vec<&Expr> {
        match self {
            Stmt::Do(e) | Stmt::If(e, ..) | Stmt::While(e, _) | Stmt::DoWhile(_, e) | Stmt::Switch(e, _) | Stmt::Declare(_, Some(e)) | Stmt::Fixed(_, e, _) | Stmt::Foreach(_, e, _) | Stmt::Using(_, e, _) | Stmt::Lock(e, _) | Stmt::Return(Some(e), _) | Stmt::Throw(Some(e), _) => vec![e],
            Stmt::For(a, c, s, _) => a.iter().chain(c).chain(s).collect(),
            Stmt::Try { catches, .. } => catches.iter().filter_map(|c| c.when.as_ref()).collect(),
            _ => Vec::new(),
        }
    }

    pub fn exprs_mut(&mut self) -> Vec<&mut Expr> {
        match self {
            Stmt::Do(e) | Stmt::If(e, ..) | Stmt::While(e, _) | Stmt::DoWhile(_, e) | Stmt::Switch(e, _) | Stmt::Declare(_, Some(e)) | Stmt::Fixed(_, e, _) | Stmt::Foreach(_, e, _) | Stmt::Using(_, e, _) | Stmt::Lock(e, _) | Stmt::Return(Some(e), _) | Stmt::Throw(Some(e), _) => vec![e],
            Stmt::For(a, c, s, _) => a.iter_mut().chain(c).chain(s).collect(),
            Stmt::Try { catches, .. } => catches.iter_mut().filter_map(|c| c.when.as_mut()).collect(),
            _ => Vec::new(),
        }
    }

    /// Calls `f` for the statement and all those inside.
    pub fn walk<'a>(&'a self, f: &mut dyn FnMut(&'a Stmt)) {
        f(self);
        self.blocks().into_iter().flatten().for_each(|s| s.walk(f));
    }
}

/// Whether nothing runs after these statements.
pub fn ends(stmts: &[Stmt]) -> bool {
    let after_label = stmts.iter().rposition(|s| matches!(s, Stmt::Label(_))).unwrap_or(0);
    stmts[after_label..].iter().any(Stmt::ends)
}

/// Whether a `break` leaves the loop or `switch` that has this body.
pub fn breaks(body: &[Stmt]) -> bool {
    body.iter().any(|s| match s {
        Stmt::Break => true,
        Stmt::If(..) | Stmt::Try { .. } | Stmt::Fixed(..) | Stmt::Using(..) | Stmt::Lock(..) => s.blocks().into_iter().any(|b| breaks(b)),
        _ => false,
    })
}
