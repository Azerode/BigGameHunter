//! Types of .NET programs, and the compact form in which their tables keep them.

use super::tables::{self, compressed, Row};
use std::collections::BTreeSet;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

/// A class, structure, interface or enumeration: its place in the program, or
/// in the list of those that it takes from libraries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TypeId {
    Own(usize),
    Library(usize),
}

/// What a generic type receives. Several values together can also have a name
/// each, that the intermediate code does not know: only declarations tell them.
/// So types with other names are still equal.
#[derive(Debug, Clone, Default)]
pub struct Args {
    types: Vec<Type>,
    names: Option<Arc<Vec<Option<String>>>>,
}

impl Args {
    /// The same names for other types.
    fn with(&self, types: Vec<Type>) -> Args {
        Args { types, names: self.names.clone() }
    }

    /// The name of one of the values.
    pub fn name(&self, n: usize) -> Option<&str> {
        self.names.as_ref()?.get(n)?.as_deref()
    }

    pub fn is_named(&self) -> bool {
        self.names.is_some()
    }

    pub fn set_names(&mut self, names: Vec<Option<String>>) {
        self.names = names.iter().any(Option::is_some).then(|| Arc::new(names));
    }
}

impl Deref for Args {
    type Target = Vec<Type>;

    fn deref(&self) -> &Vec<Type> {
        &self.types
    }
}

impl DerefMut for Args {
    fn deref_mut(&mut self) -> &mut Vec<Type> {
        &mut self.types
    }
}

impl From<Vec<Type>> for Args {
    fn from(types: Vec<Type>) -> Args {
        Args { types, names: None }
    }
}

impl FromIterator<Type> for Args {
    fn from_iter<I: IntoIterator<Item = Type>>(all: I) -> Args {
        Args::from(all.into_iter().collect::<Vec<Type>>())
    }
}

impl PartialEq for Args {
    fn eq(&self, other: &Args) -> bool {
        self.types == other.types
    }
}

impl std::hash::Hash for Args {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.types.hash(state);
    }
}

#[derive(Debug, Clone)]
pub enum Type {
    Void,
    Bool,
    Char,
    I1,
    U1,
    I2,
    U2,
    I4,
    U4,
    I8,
    U8,
    R4,
    R8,
    /// Integers of the size of an address.
    I,
    U,
    Text,
    Object,
    /// An object whose members are only looked for when the program runs. The
    /// intermediate code does not make a difference, so it is equal to `Object`.
    Dynamic,
    /// What `__makeref` gives.
    Reference,
    Named(TypeId, Args),
    /// A parameter of a generic type, and one of a generic method.
    Var(u32),
    MethodVar(u32),
    /// An array and its number of dimensions.
    Array(Box<Type>, u32),
    /// The address of a variable, that the garbage collector knows.
    Ref(Box<Type>),
    Pointer(Box<Type>),
    Function(Box<Signature>),
    /// The type of `null`.
    Null,
    Unknown,
}

impl PartialEq for Type {
    fn eq(&self, other: &Type) -> bool {
        use Type::*;
        match (self, other) {
            (Object | Dynamic, Object | Dynamic) => true,
            (Named(a, x), Named(b, y)) => a == b && x == y,
            (Var(a), Var(b)) | (MethodVar(a), MethodVar(b)) => a == b,
            (Array(a, m), Array(b, n)) => m == n && a == b,
            (Ref(a), Ref(b)) | (Pointer(a), Pointer(b)) => a == b,
            (Function(a), Function(b)) => a == b,
            // The others have nothing inside.
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }
}

impl Eq for Type {}

impl std::hash::Hash for Type {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        use Type::*;
        let kind = if let Dynamic = self { &Object } else { self };
        std::mem::discriminant(kind).hash(state);
        match self {
            Named(id, args) => (id, args).hash(state),
            Var(n) | MethodVar(n) => n.hash(state),
            Array(t, n) => (t, n).hash(state),
            Ref(t) | Pointer(t) => t.hash(state),
            Function(s) => s.hash(state),
            _ => {}
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Signature {
    /// Called on an object.
    pub instance: bool,
    /// How native code calls it, for pointers to functions.
    pub convention: u8,
    /// Number of generic parameters.
    pub generics: u32,
    pub returns: Type,
    pub params: Vec<Type>,
    /// Number of declared parameters, when a call passes others after them.
    pub fixed: usize,
    /// Qualifiers of the result, such as the one of `init` properties.
    pub marks: Vec<TypeId>,
}

/// The way to call what is only known when the program runs. .NET has no such
/// number.
pub const DYNAMIC: u8 = 0xf0;

impl Type {
    pub fn is_dynamic(&self) -> bool {
        matches!(self, Type::Dynamic)
    }

    pub fn is_integer(&self) -> bool {
        use Type::*;
        matches!(self, I1 | U1 | I2 | U2 | I4 | U4 | I8 | U8 | I | U)
    }

    pub fn is_unsigned(&self) -> bool {
        matches!(self, Type::U1 | Type::U2 | Type::U4 | Type::U8 | Type::U | Type::Char | Type::Bool)
    }

    pub fn is_float(&self) -> bool {
        matches!(self, Type::R4 | Type::R8)
    }

    /// Numbers, characters and booleans.
    pub fn is_primitive(&self) -> bool {
        self.is_integer() || self.is_float() || matches!(self, Type::Bool | Type::Char)
    }

    /// Bytes of an integer, when they do not depend on the processor.
    pub fn size(&self) -> Option<u32> {
        use Type::*;
        Some(match self {
            I1 | U1 | Bool => 1,
            I2 | U2 | Char => 2,
            I4 | U4 | R4 => 4,
            I8 | U8 | R8 => 8,
            _ => return None,
        })
    }

    /// What an address leads to.
    pub fn target(&self) -> Option<&Type> {
        match self {
            Type::Ref(t) | Type::Pointer(t) => Some(t),
            _ => None,
        }
    }

    pub fn generic_args(&self) -> &[Type] {
        match self {
            Type::Named(_, args) => args,
            _ => &[],
        }
    }

    /// Replaces generic parameters by what a use of the type or method gives.
    pub fn with(&self, of_type: &[Type], of_method: &[Type]) -> Type {
        let again = |t: &Type| Box::new(t.with(of_type, of_method));
        match self {
            Type::Var(n) => of_type.get(*n as usize).unwrap_or(self).clone(),
            Type::MethodVar(n) => of_method.get(*n as usize).unwrap_or(self).clone(),
            Type::Named(id, args) => Type::Named(*id, args.with(args.iter().map(|a| a.with(of_type, of_method)).collect())),
            Type::Array(t, rank) => Type::Array(again(t), *rank),
            Type::Ref(t) => Type::Ref(again(t)),
            Type::Pointer(t) => Type::Pointer(again(t)),
            Type::Function(s) => Type::Function(Box::new(s.with(of_type, of_method))),
            other => other.clone(),
        }
    }

    /// Whether something in the type has names for its values.
    pub fn is_named(&self) -> bool {
        let mut found = false;
        self.walk(&mut |t| found |= matches!(t, Type::Named(_, args) if args.is_named()));
        found
    }

    /// Takes the names of the same type elsewhere, where this one has none.
    /// Whether something changed.
    pub fn learn(&mut self, other: &Type) -> bool {
        match (self, other) {
            (Type::Named(a, x), Type::Named(b, y)) if a == b && x.len() == y.len() => {
                let mut changed = false;
                if x.names.is_none() && y.names.is_some() {
                    x.names = y.names.clone();
                    changed = true;
                }
                x.iter_mut().zip(y.iter()).fold(changed, |c, (x, y)| x.learn(y) | c)
            }
            (Type::Array(a, m), Type::Array(b, n)) if m == n => a.learn(b),
            (Type::Ref(a), Type::Ref(b)) | (Type::Pointer(a), Type::Pointer(b)) => a.learn(b),
            _ => false,
        }
    }

    /// Calls `f` for the type and all those inside.
    pub fn walk(&self, f: &mut dyn FnMut(&Type)) {
        f(self);
        match self {
            Type::Named(_, args) => args.iter().for_each(|a| a.walk(f)),
            Type::Array(t, _) | Type::Ref(t) | Type::Pointer(t) => t.walk(f),
            Type::Function(s) => s.params.iter().chain([&s.returns]).for_each(|t| t.walk(f)),
            _ => {}
        }
    }
}

impl Signature {
    pub fn with(&self, of_type: &[Type], of_method: &[Type]) -> Signature {
        let params = self.params.iter().map(|p| p.with(of_type, of_method)).collect();
        Signature { returns: self.returns.with(of_type, of_method), params, ..self.clone() }
    }
}

/// Types that sources and the code know under a short name.
pub fn primitive(space: &str, name: &str) -> Option<Type> {
    if space != "System" {
        return None;
    }
    Some(match name {
        "Void" => Type::Void,
        "Boolean" => Type::Bool,
        "Char" => Type::Char,
        "SByte" => Type::I1,
        "Byte" => Type::U1,
        "Int16" => Type::I2,
        "UInt16" => Type::U2,
        "Int32" => Type::I4,
        "UInt32" => Type::U4,
        "Int64" => Type::I8,
        "UInt64" => Type::U8,
        "Single" => Type::R4,
        "Double" => Type::R8,
        "IntPtr" => Type::I,
        "UIntPtr" => Type::U,
        "String" => Type::Text,
        "Object" => Type::Object,
        "TypedReference" => Type::Reference,
        _ => return None,
    })
}

/// What reading a signature needs to know about the program.
pub trait Names {
    /// The type of a row of `TypeDef` or `TypeRef`.
    fn named(&self, row: Row) -> Type;
    fn spec(&self, row: u32) -> &[u8];
}

pub struct Reader<'a> {
    pub bytes: &'a [u8],
    names: &'a dyn Names,
    depth: u32,
    /// Qualifiers met since the last type.
    marks: Vec<TypeId>,
    /// Types that are used by value.
    pub values: BTreeSet<TypeId>,
    pub classes: BTreeSet<TypeId>,
}

/// Deeper types only exist in damaged files.
const DEEPEST: u32 = 60;

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8], names: &'a dyn Names) -> Reader<'a> {
        Reader { bytes, names, depth: 0, marks: Vec::new(), values: BTreeSet::new(), classes: BTreeSet::new() }
    }

    pub fn byte(&mut self) -> Option<u8> {
        let (b, rest) = self.bytes.split_first()?;
        self.bytes = rest;
        Some(*b)
    }

    pub fn number(&mut self) -> Option<u32> {
        compressed(&mut self.bytes)
    }

    fn row(&mut self) -> Option<Row> {
        tables::decode(self.number()?, &tables::TYPE)
    }

    /// A row of `TypeDef`, `TypeRef` or `TypeSpec`.
    pub fn of_row(&mut self, row: Row) -> Type {
        if row.table != tables::TYPE_SPEC {
            return self.names.named(row);
        }
        if self.depth > DEEPEST {
            return Type::Unknown;
        }
        let names = self.names;
        let mut inner = Reader::new(names.spec(row.row), names);
        inner.depth = self.depth + 1;
        let t = inner.read().unwrap_or(Type::Unknown);
        self.values.append(&mut inner.values);
        self.classes.append(&mut inner.classes);
        t
    }

    /// Reads a type, or `None` when the file is damaged.
    pub fn read(&mut self) -> Option<Type> {
        self.depth += 1;
        let t = if self.depth > DEEPEST { None } else { self.read_type() };
        self.depth -= 1;
        t
    }

    fn boxed(&mut self) -> Option<Box<Type>> {
        self.read().map(Box::new)
    }

    fn read_type(&mut self) -> Option<Type> {
        Some(match self.byte()? {
            0x01 => Type::Void,
            0x02 => Type::Bool,
            0x03 => Type::Char,
            0x04 => Type::I1,
            0x05 => Type::U1,
            0x06 => Type::I2,
            0x07 => Type::U2,
            0x08 => Type::I4,
            0x09 => Type::U4,
            0x0a => Type::I8,
            0x0b => Type::U8,
            0x0c => Type::R4,
            0x0d => Type::R8,
            0x0e => Type::Text,
            0x0f => Type::Pointer(self.boxed()?),
            0x10 => Type::Ref(self.boxed()?),
            kind @ (0x11 | 0x12) => {
                let row = self.row()?;
                let t = self.of_row(row);
                if let Type::Named(id, _) = &t {
                    if kind == 0x11 { &mut self.values } else { &mut self.classes }.insert(*id);
                }
                t
            }
            0x13 => Type::Var(self.number()?),
            0x14 => {
                let element = self.boxed()?;
                let rank = self.number()?;
                for _ in 0..2 {
                    for _ in 0..self.number()?.min(64) {
                        self.number()?;
                    }
                }
                // A single dimension that does not start at 0 has no name in sources.
                Type::Array(element, rank.clamp(1, 32))
            }
            0x15 => {
                let base = self.read()?;
                let Type::Named(id, _) = base else { return None };
                let count = self.number()?;
                let args: Option<Vec<Type>> = (0..count.min(256)).map(|_| self.read()).collect();
                Type::Named(id, Args::from(args?))
            }
            0x16 => Type::Reference,
            0x18 => Type::I,
            0x19 => Type::U,
            0x1b => Type::Function(Box::new(self.signature()?)),
            0x1c => Type::Object,
            0x1d => Type::Array(self.boxed()?, 1),
            0x1e => Type::MethodVar(self.number()?),
            0x1f | 0x20 => {
                let row = self.row()?;
                if let Type::Named(id, _) = self.of_row(row) {
                    self.marks.push(id);
                }
                self.read()?
            }
            // A variable that the garbage collector must not move.
            0x45 => self.read()?,
            0x41 => self.read()?,
            _ => return None,
        })
    }

    /// The parameters and the result of a method.
    pub fn signature(&mut self) -> Option<Signature> {
        let kind = self.byte()?;
        let generics = if kind & 0x10 != 0 { self.number()? } else { 0 };
        let count = self.number()?;
        self.marks.clear();
        let returns = self.read()?;
        let marks = std::mem::take(&mut self.marks);
        let mut params = Vec::new();
        let mut fixed = None;
        for _ in 0..count {
            if self.bytes.first() == Some(&0x41) {
                fixed = Some(params.len());
            }
            params.push(self.read()?);
        }
        let fixed = fixed.unwrap_or(params.len());
        Some(Signature { instance: kind & 0x20 != 0, convention: kind & 0x0f, generics, returns, params, fixed, marks })
    }

    /// The type of a field, and its qualifiers.
    pub fn field(&mut self) -> Option<(Type, Vec<TypeId>)> {
        (self.byte()? == 6).then_some(())?;
        let t = self.read()?;
        Some((t, std::mem::take(&mut self.marks)))
    }

    /// Types of local variables, and whether the garbage collector must leave
    /// in place what each one refers to.
    pub fn locals(&mut self) -> Option<Vec<(Type, bool)>> {
        (self.byte()? == 7).then_some(())?;
        let count = self.number()?;
        let mut out = Vec::new();
        for _ in 0..count.min(0xffff) {
            let pinned = self.bytes.first() == Some(&0x45);
            out.push((self.read()?, pinned));
        }
        Some(out)
    }

    /// Types given to a generic method.
    pub fn given(&mut self) -> Option<Vec<Type>> {
        (self.byte()? == 10).then_some(())?;
        let count = self.number()?;
        (0..count.min(256)).map(|_| self.read()).collect()
    }
}
