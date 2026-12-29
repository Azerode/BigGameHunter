//! Text of expressions.

use super::body::Writer;
use super::coerce::Typer;
use super::lines::Lines;
use super::patterns::IS;
use super::tuples::{self, PARTS};
use super::names::{bare, valid, Names, Scope};
use crate::dotnet::attributes::Value;
use crate::dotnet::signature::{Type, TypeId, DYNAMIC};
use super::library;
use super::hidden::Hidden;
use super::infer::{deducible, extends};
use crate::dotnet::made::CLONE;
use crate::dotnet::simplify::same;
use crate::dotnet::tables;
use crate::dotnet::tree::*;
use crate::dotnet::{Assembly, FieldRef, Member, MethodRef};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};

/// How tightly the parts of an expression hold together.
pub mod level {
    pub const ASSIGN: u8 = 0;
    pub const CHOICE: u8 = 1;
    pub const OR_ELSE: u8 = 2;
    pub const EITHER: u8 = 3;
    pub const BOTH: u8 = 4;
    pub const BIT_OR: u8 = 5;
    pub const BIT_XOR: u8 = 6;
    pub const BIT_AND: u8 = 7;
    pub const EQUAL: u8 = 8;
    pub const ORDER: u8 = 9;
    pub const SHIFT: u8 = 10;
    pub const ADD: u8 = 11;
    pub const MUL: u8 = 12;
    pub const UNARY: u8 = 13;
    pub const WITH: u8 = 12;
    pub const PRIMARY: u8 = 14;
}
use level::*;

/// A call that the code makes: its place, the method, and what is given:
/// numbers, and the places of texts.
pub type Made = (u64, MethodRef, Vec<Option<u64>>);

pub struct Printer<'a> {
    pub a: &'a Assembly<'a>,
    pub names: &'a Names<'a>,
    pub scope: Scope,
    pub vars: &'a [Var],
    pub var_names: Vec<String>,
    /// The same names, to notice those that hide a field.
    pub taken: HashSet<String>,
    /// The text uses pointers.
    pub is_unsafe: Cell<bool>,
    /// Variables that a `for` declares.
    pub in_for: Option<&'a BTreeSet<VarId>>,
    /// Names of the functions inside the method.
    pub local_names: Option<&'a HashMap<usize, String>>,
    /// The calls of what has been written so far.
    pub calls: RefCell<Vec<Made>>,
}

/// Functions of .NET that exist for many types under the same name.
const OVERLOADED: &[&str] = &["Write", "WriteLine", "Append", "Insert", "Concat", "Abs", "Max", "Min", "Round", "GetBytes", "ToString", "Format", "ToInt32", "ToInt64", "Equals", "Add", "Create"];

fn operator(name: &str) -> Option<(&'static str, u8)> {
    Some(match name {
        "op_Addition" => ("+", ADD),
        "op_Subtraction" => ("-", ADD),
        "op_Multiply" => ("*", MUL),
        "op_Division" => ("/", MUL),
        "op_Modulus" => ("%", MUL),
        "op_BitwiseAnd" => ("&", BIT_AND),
        "op_BitwiseOr" => ("|", BIT_OR),
        "op_ExclusiveOr" => ("^", BIT_XOR),
        "op_LeftShift" => ("<<", SHIFT),
        "op_RightShift" => (">>", SHIFT),
        "op_Equality" => ("==", EQUAL),
        "op_Inequality" => ("!=", EQUAL),
        "op_LessThan" => ("<", ORDER),
        "op_GreaterThan" => (">", ORDER),
        "op_LessThanOrEqual" => ("<=", ORDER),
        "op_GreaterThanOrEqual" => (">=", ORDER),
        _ => return None,
    })
}

/// The symbol of an operator that a class defines, for its declaration.
pub fn declared_operator(name: &str) -> Option<&'static str> {
    if let Some((sign, _)) = operator(name) {
        return Some(sign);
    }
    Some(match name {
        "op_UnaryNegation" => "-",
        "op_UnaryPlus" => "+",
        "op_LogicalNot" => "!",
        "op_OnesComplement" => "~",
        "op_Increment" => "++",
        "op_Decrement" => "--",
        "op_True" => "true",
        "op_False" => "false",
        "op_UnsignedRightShift" => ">>>",
        _ => return None,
    })
}

pub fn sign(op: Op) -> (&'static str, u8) {
    match op {
        Op::Add => ("+", ADD),
        Op::Sub => ("-", ADD),
        Op::Mul => ("*", MUL),
        Op::Div => ("/", MUL),
        Op::Rem => ("%", MUL),
        Op::And => ("&", BIT_AND),
        Op::Or => ("|", BIT_OR),
        Op::Xor => ("^", BIT_XOR),
        Op::Shl => ("<<", SHIFT),
        Op::Shr => (">>", SHIFT),
    }
}

fn escaped(c: u16, quote: char, out: &mut String) {
    match char::from_u32(u32::from(c)) {
        Some('\n') => out.push_str("\\n"),
        Some('\r') => out.push_str("\\r"),
        Some('\t') => out.push_str("\\t"),
        Some('\0') => out.push_str("\\0"),
        Some('\\') => out.push_str("\\\\"),
        Some(c) if c == quote => out.extend(['\\', c]),
        // Characters that cannot be seen, or that change the direction of the text.
        Some(c) if c.is_control() || matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{e000}'..='\u{f8ff}' | '\u{fff0}'..) => out.push_str(&format!("\\u{:04x}", c as u32)),
        Some(c) => out.push(c),
        None => out.push_str(&format!("\\u{c:04x}")),
    }
}

/// A text between quotes. Pairs of UTF-16 numbers that make one character stay
/// together.
pub fn quoted(text: &[u16]) -> String {
    let mut out = String::from("\"");
    for c in char::decode_utf16(text.iter().copied()) {
        match c {
            Ok(c) if c as u32 > 0xffff => out.push(c),
            Ok(c) => escaped(c as u16, '"', &mut out),
            Err(e) => escaped(e.unpaired_surrogate(), '"', &mut out),
        }
    }
    out.push('"');
    out
}

pub fn character(c: u16) -> String {
    let mut out = String::from("'");
    escaped(c, '\'', &mut out);
    out.push('\'');
    out
}

pub fn float(n: f64, ty: &Type) -> String {
    let single = *ty == Type::R4;
    let kind = if single { "float" } else { "double" };
    match n {
        n if n.is_nan() => format!("{kind}.NaN"),
        n if n.is_infinite() => format!("{kind}.{}Infinity", if n > 0.0 { "Positive" } else { "Negative" }),
        n if single => {
            let text = format!("{:?}", n as f32);
            format!("{}f", text.strip_suffix(".0").unwrap_or(&text))
        }
        n => format!("{n:?}"),
    }
}

/// The names of an enumeration, how many bits it has, and whether its values
/// can be combined.
type Constants = (Vec<(i64, String)>, u32, bool);

impl Printer<'_> {
    pub fn ty(&self, t: &Type) -> String {
        t.walk(&mut |t| {
            if matches!(t, Type::Pointer(_) | Type::Function(_)) {
                self.is_unsafe.set(true);
            }
        });
        self.names.show(t, self.scope)
    }

    /// An expression, between brackets if it does not hold tightly enough.
    pub fn at(&self, e: &Expr, wanted: u8) -> String {
        let (text, level) = self.expr(e);
        if level < wanted { format!("({text})") } else { text }
    }

    pub fn text(&self, e: &Expr) -> String {
        self.expr(e).0
    }

    /// An integer, as its type is written.
    pub fn number(&self, n: i64, ty: &Type) -> (String, u8) {
        let level = if n < 0 && !ty.is_unsigned() { UNARY } else { PRIMARY };
        let text = match ty {
            Type::Bool => if n != 0 { "true" } else { "false" }.to_string(),
            Type::Char => character(n as u16),
            Type::U4 if n as u32 == u32::MAX => "uint.MaxValue".into(),
            Type::U8 if n == -1 => "ulong.MaxValue".into(),
            Type::I8 if n == i64::MAX => "long.MaxValue".into(),
            Type::I8 if n == i64::MIN => return ("long.MinValue".into(), PRIMARY),
            Type::U4 => format!("{}u", n as u32),
            Type::I8 => format!("{n}L"),
            Type::U8 => format!("{}uL", n as u64),
            Type::I4 if n == i64::from(i32::MAX) => "int.MaxValue".into(),
            Type::I4 if n == i64::from(i32::MIN) => return ("int.MinValue".into(), PRIMARY),
            Type::Named(TypeId::Own(i), _) if self.a.is_enum(*i) => return self.enumerated(n, ty, false),
            Type::Named(..) => return self.enumerated(n, ty, false),
            Type::I | Type::U if i32::try_from(n).is_err() => return (format!("unchecked(({}){n})", self.ty(ty)), PRIMARY),
            _ => n.to_string(),
        };
        (text, level)
    }

    fn constants(&self, ty: &Type) -> Option<Constants> {
        let Type::Named(TypeId::Own(index), _) = ty else {
            let (all, flags) = library::constants(self.a, ty)?;
            return Some((all.into_iter().map(|(n, name)| (n, valid(name))).collect(), 32, flags));
        };
        let known = self.a.types[*index].fields.clone().filter_map(|f| match self.a.constant_value(tables::FIELD, f as u32 + 1)? {
            Value::Int(v, _) => Some((v, self.names.fields[f].clone())),
            _ => None,
        });
        let size = self.a.underlying(*index).size().unwrap_or(4) * 8;
        Some((known.collect(), size, self.a.has_attribute(tables::TYPE_DEF, *index as u32 + 1, "System", "FlagsAttribute")))
    }

    /// The value of an enumeration, by name or as a combination of names.
    fn enumerated(&self, n: i64, ty: &Type, again: bool) -> (String, u8) {
        let known = self.constants(ty);
        let unknown = |n: i64| (cast(&self.ty(ty), n.to_string(), n < 0), UNARY);
        let Some((mut known, size, flags)) = known else { return unknown(n) };
        let name = |f: &str| format!("{}.{f}", self.ty(ty));
        let same = |a: i64, b: i64| (a ^ b) << (64 - size) == 0;
        if let Some((_, f)) = known.iter().find(|k| same(k.0, n)) {
            return (name(f), PRIMARY);
        }
        let of_program = matches!(ty, Type::Named(TypeId::Own(i), _) if self.a.underlying(*i).is_unsigned());
        let mask = if size == 64 { -1 } else { (1i64 << size) - 1 };
        // `~(A | B)`
        if flags && !again && (n < 0 || of_program && n & (1 << (size - 1)) != 0) {
            let (text, level) = self.enumerated(!n & mask, ty, true);
            if level != UNARY {
                return (if level == BIT_OR { format!("~({text})") } else { format!("~{text}") }, UNARY);
            }
        }
        let n = if of_program { n & mask } else { n };
        if flags && n > 0 {
            let mut left = n;
            let mut parts = Vec::new();
            known.retain(|k| k.0 > 0);
            known.sort_by_key(|k| std::cmp::Reverse(k.0));
            for (v, f) in &known {
                if left & v == *v {
                    left &= !v;
                    parts.push(name(f));
                }
            }
            if left == 0 {
                parts.reverse();
                return (parts.join(" | "), BIT_OR);
            }
        }
        unknown(n)
    }

    pub fn default(&self, ty: &Type) -> (String, u8) {
        match ty {
            Type::Bool | Type::Char => self.number(0, ty),
            t if t.is_primitive() => ("0".into(), PRIMARY),
            t if self.a.is_value(t) == Some(false) => ("null".into(), PRIMARY),
            Type::Pointer(_) | Type::Function(_) => ("null".into(), PRIMARY),
            t => (format!("default({})", self.ty(t)), PRIMARY),
        }
    }

    pub fn expr(&self, e: &Expr) -> (String, u8) {
        if matches!(e.ty, Type::Pointer(_) | Type::Function(_)) {
            self.is_unsafe.set(true);
        }
        match &e.kind {
            Kind::Null => ("null".into(), PRIMARY),
            Kind::Int(n) => self.number(*n, &e.ty),
            Kind::Float(n) => (float(*n, &e.ty), if *n < 0.0 { UNARY } else { PRIMARY }),
            Kind::Text(t) => (quoted(t), PRIMARY),
            Kind::Var(v) => (self.var_names[*v].clone(), PRIMARY),
            Kind::Field(Some(object), f) if self.part_name(object, f).is_some() => (format!("{}.{}", self.at(object, PRIMARY), self.part_name(object, f).unwrap_or_default()), PRIMARY),
            Kind::Field(object, f) => {
                let name = f.own.map_or_else(|| valid(&f.name), |i| self.names.fields[i].clone());
                (self.member(object.as_deref(), &f.owner, false, &name, ""), PRIMARY)
            }
            Kind::Property(p) => (self.property(p), PRIMARY),
            Kind::Element(a, index) => (format!("{}[{}]", self.at(a, PRIMARY), self.list(index)), PRIMARY),
            Kind::Deref(a) => match &a.ty {
                Type::Pointer(_) => {
                    self.is_unsafe.set(true);
                    // `*(p + i)` is `p[i]`.
                    match &a.kind {
                        Kind::Binary { op: Op::Add, checked: false, left, right, .. } if matches!(left.ty, Type::Pointer(_)) && left.ty == a.ty => {
                            (format!("{}[{}]", self.at(left, PRIMARY), self.at(right, ASSIGN)), PRIMARY)
                        }
                        _ => (format!("*{}", self.at(a, UNARY)), UNARY),
                    }
                }
                _ => self.expr(a),
            },
            Kind::Given(place) => self.expr(place),
            Kind::Address(place) => match &e.ty {
                Type::Pointer(_) => {
                    self.is_unsafe.set(true);
                    (format!("&{}", self.at(place, UNARY)), UNARY)
                }
                _ => self.expr(place),
            },
            Kind::Neg(a) => (format!("-{}", self.prefixed(a)), UNARY),
            Kind::BitNot(a) => (format!("~{}", self.at(a, UNARY)), UNARY),
            Kind::Not(a) => (format!("!{}", self.at(a, UNARY)), UNARY),
            Kind::Binary { op, checked, left, right, .. } => self.binary(*op, *checked, left, right),
            Kind::Compare { test, left, right, .. } => self.compare(*test, left, right),
            Kind::Both(a, b) => (format!("{} && {}", self.at(a, BOTH), self.at(b, BOTH)), BOTH),
            Kind::Either(a, b) => (format!("{} || {}", self.at(a, EITHER), self.at(b, EITHER)), EITHER),
            Kind::OrElse(a, b) => (format!("{} ?? {}", self.at(a, OR_ELSE + 1), self.at(b, OR_ELSE)), OR_ELSE),
            Kind::Choose(three) => self.choose(three, &e.ty),
            Kind::Call(c) => self.call(c),
            Kind::CallPointer(f, _, args) => {
                self.is_unsafe.set(true);
                let args: Vec<String> = args.iter().map(|a| self.passed(a, "ref ")).collect();
                (format!("{}({})", self.at(f, PRIMARY), args.join(", ")), PRIMARY)
            }
            Kind::New(m, args) => {
                let text = self.named_parts(m, args, &e.ty).unwrap_or_else(|| self.new_object(m, args));
                let level = if text.starts_with(['(', '-']) { UNARY } else { PRIMARY };
                (text, level)
            }
            Kind::Unless(object, access) => match self.unless(object, access) {
                Ok(text) => (text, PRIMARY),
                Err((test, text)) => (format!("{test} ? {text} : null"), CHOICE),
            },
            Kind::Helper(IS, all) => match &all[1].kind {
                Kind::Given(place) if !matches!(place.kind, Kind::Fresh(_)) => (format!("({} = {} as {}) != null", self.text(place), self.at(&all[0], ORDER), self.ty(&all[1].ty)), EQUAL),
                Kind::Given(place) if place.kind == Kind::Fresh(None) => (format!("{} is {}", self.settled(&all[0], ORDER), self.ty(&all[1].ty)), ORDER),
                _ => (format!("{} is {}", self.settled(&all[0], ORDER), self.text(&all[1])), ORDER),
            },
            Kind::Helper(PARTS, all) => (format!("({})", all.iter().map(|p| self.part(p)).collect::<Vec<_>>().join(", ")), PRIMARY),
            Kind::Filled(base, items) => self.filled(base, items),
            Kind::Fresh(v) => (format!("{} {}", self.var_ty(&e.ty), v.map_or("_", |v| &self.var_names[v])), PRIMARY),
            Kind::Itself => (ITSELF.into(), PRIMARY),
            Kind::Interpolated(pieces) => (self.interpolated(pieces), PRIMARY),
            Kind::NewArray(element, sizes) => {
                let (base, ranks) = self.element_type(element);
                (format!("new {base}[{}]{ranks}", self.list(sizes)), PRIMARY)
            }
            Kind::ArrayOf(element, items) => {
                let rank = if let Type::Array(_, rank) = e.ty { rank } else { 1 };
                let (base, ranks) = self.element_type(element);
                if items.is_empty() && rank == 1 {
                    return (format!("new {base}[0]{ranks}"), PRIMARY);
                }
                (format!("new {base}[{}]{ranks} {}", ",".repeat(rank as usize - 1), self.items(items)), PRIMARY)
            }
            Kind::Convert { checked, from, .. } => {
                let (inner, level) = self.expr(from);
                let inner = if level < UNARY { format!("({inner})") } else { inner };
                let text = cast(&self.ty(&e.ty), inner, level == UNARY);
                if *checked { (format!("checked({text})"), PRIMARY) } else { (text, UNARY) }
            }
            // Generic code converts twice.
            // Without its type, a value whose members are looked for later would
            // change what the operations around it do.
            Kind::Cast(a) if e.ty.is_dynamic() && !a.ty.is_dynamic() => (cast("dynamic", self.at(a, UNARY), self.at(a, UNARY).starts_with('-')), UNARY),
            Kind::Cast(a) if a.ty.is_dynamic() && !e.ty.is_dynamic() => (cast(&self.ty(&e.ty), self.settled(a, UNARY), false), UNARY),
            Kind::Truth(a) => self.expr(a),
            Kind::Named(name, a) => (format!("{}: {}", valid(name), self.at(a, ASSIGN)), ASSIGN),
            Kind::Cast(a) if a.ty == e.ty => match &a.kind {
                Kind::As(inner) if !self.can_be_null(&e.ty) => {
                    let inner = if let Kind::Boxed(i) = &inner.kind { i } else { inner };
                    if inner.ty == e.ty {
                        return self.expr(inner);
                    }
                    (cast(&self.ty(&e.ty), cast("object", self.at(inner, UNARY), false), false), UNARY)
                }
                _ => self.expr(a),
            },
            Kind::Cast(a) if self.is_far(&a.ty, &e.ty) => {
                (cast(&self.ty(&e.ty), cast("object", self.at(a, UNARY), false), false), UNARY)
            }
            Kind::Cast(a) => (cast(&self.ty(&e.ty), self.at(a, UNARY), self.at(a, UNARY).starts_with('-')), UNARY),
            Kind::Boxed(a) => (cast("object", self.at(a, UNARY), self.at(a, UNARY).starts_with('-')), UNARY),
            Kind::As(a) => {
                let nullable = if self.a.is_value(&e.ty) == Some(true) && !self.a.is(&e.ty, "System", "Nullable`1") { "?" } else { "" };
                let a = match &a.kind {
                    Kind::Boxed(inner) if matches!(inner.ty, Type::Var(_) | Type::MethodVar(_)) => inner,
                    _ => a,
                };
                (format!("{} as {}{nullable}", self.settled(a, ORDER), self.ty(&e.ty)), ORDER)
            }
            Kind::Is(a, t) => (format!("{} is {}", self.settled(a, ORDER), self.ty(t)), ORDER),
            Kind::SizeOf(t) => {
                self.is_unsafe.set(true);
                (format!("sizeof({})", self.ty(t)), PRIMARY)
            }
            Kind::Token(m) => match m {
                Member::Type(t) => (format!("{}.TypeHandle", self.type_of(t)), PRIMARY),
                Member::Method(m) => (format!("/* handle of the method {} */ default", valid(&m.name)), UNARY),
                Member::Field(f) => (format!("/* handle of the field {} */ default", valid(&f.name)), UNARY),
            },
            Kind::Default => self.default(&e.ty),
            Kind::Function(object, m) => (format!("&{}", self.method_name(object.as_deref(), m, false)), UNARY),
            Kind::Lambda(l) => (self.lambda(l), ASSIGN),
            Kind::Await(e) => (format!("await {}", self.at(e, UNARY)), UNARY),
            Kind::Yield(Some(e)) => (format!("yield return {}", self.text(e)), ASSIGN),
            Kind::Yield(None) => ("yield break".into(), ASSIGN),
            Kind::Opens(_) => ("/* start */".into(), PRIMARY),
            Kind::Length(a) => (format!("{}.Length", self.at(a, PRIMARY)), PRIMARY),
            Kind::Assign(place, value) => {
                if let Some(added) = self.appended(place, value) {
                    return (format!("{} += {added}", self.at(place, UNARY)), ASSIGN);
                }
                let by_ref = matches!(place.ty, Type::Ref(_)) && matches!(place.kind, Kind::Var(_));
                (format!("{} = {}{}", self.at(place, UNARY), if by_ref { "ref " } else { "" }, self.at(value, ASSIGN)), ASSIGN)
            }
            Kind::Compound { op, target, value, .. } => (format!("{} {}= {}", self.at(target, UNARY), sign(*op).0, self.at(value, ASSIGN)), ASSIGN),
            Kind::Step { up, after, target } => {
                let sign = if *up { "++" } else { "--" };
                if *after { (format!("{}{sign}", self.at(target, PRIMARY)), PRIMARY) } else { (format!("{sign}{}", self.at(target, UNARY)), UNARY) }
            }
            Kind::StackAlloc(count) => {
                self.is_unsafe.set(true);
                let element = e.ty.target().map_or("byte".into(), |t| self.ty(t));
                (format!("stackalloc {element}[{}]", self.at(&self.typer().to((**count).clone(), &Type::I4), ASSIGN)), CHOICE)
            }
            Kind::Helper(name, args) => self.helper(name, args, &e.ty),
            Kind::Lost(why) => two_comment(why),
        }
    }

    /// The name of a value inside another one, when its type tells it.
    fn part_name(&self, object: &Expr, f: &FieldRef) -> Option<String> {
        let Type::Named(_, args) = object.ty.target().unwrap_or(&object.ty) else { return None };
        let n = f.name.strip_prefix("Item").filter(|_| args.is_named() && is_tuple(self.a, &f.owner))?;
        args.name(n.parse::<usize>().ok()?.checked_sub(1)?).map(valid)
    }

    /// `(name: value, other: value)`, where the names are not those of the values.
    fn named_parts(&self, m: &MethodRef, args: &[Expr], ty: &Type) -> Option<String> {
        let Type::Named(_, names) = ty else { return None };
        if !names.is_named() || !is_tuple(self.a, &m.owner) || args.len() != names.len() || args.iter().any(|e| self.is_null(e)) {
            return None;
        }
        let one = |(i, e): (usize, &Expr)| {
            let text = self.argument(e, m, i, args.len());
            match names.name(i).map(valid) {
                Some(n) if text != n && !text.ends_with(&format!(".{n}")) => format!("{n}: {text}"),
                _ => text,
            }
        };
        Some(format!("({})", args.iter().enumerate().map(one).collect::<Vec<_>>().join(", ")))
    }

    /// One of several places that receive the parts of a value.
    pub fn part(&self, e: &Expr) -> String {
        match &e.kind {
            Kind::Fresh(None) => "_".into(),
            Kind::Given(p) => self.at(p, ASSIGN),
            _ => self.at(e, ASSIGN),
        }
    }

    /// `(a, b) = value`.
    pub fn parts(&self, e: &Expr) -> Option<String> {
        let (value, places) = tuples::apart(e)?;
        let places: Vec<String> = places.iter().map(|p| self.part(p)).collect();
        Some(format!("({}) = {}", places.join(", "), self.at(value, ASSIGN)))
    }

    fn lambda(&self, l: &Lambda) -> String {
        let m = &self.a.methods[l.method];
        let own = MethodRef { owner: Type::Unknown, name: String::new(), signature: m.signature.clone(), args: Vec::new(), own: Some(l.method) };
        // Types are only needed for what comes by address, and for what the type
        // of the function does not call `dynamic`.
        let typed = l.params.iter().any(|v| matches!(self.vars[*v].ty, Type::Ref(_) | Type::Dynamic));
        let params: Vec<String> = l
            .params
            .iter()
            .enumerate()
            .map(|(i, v)| match &self.vars[*v].ty {
                _ if !typed => self.var_names[*v].clone(),
                Type::Ref(t) => format!("{}{} {}", self.mode(&own, i), self.ty(t), self.var_names[*v]),
                t => format!("{} {}", self.ty(t), self.var_names[*v]),
            })
            .collect();
        let params = if let ([one], false) = (&params[..], typed) { one.clone() } else { format!("({})", params.join(", ")) };
        let params = if l.is_async { format!("async {params}") } else { params };
        let mut inside = Lines::default();
        let mut w = Writer::new(self, l.addr);
        match &l.body[..] {
            [Stmt::Return(Some(e), _)] if !matches!(e.ty, Type::Ref(_)) => {
                w.places([e]);
                return format!("{params} => {}", self.at(e, ASSIGN));
            }
            [Stmt::Do(e)] if e.ty == Type::Void || matches!(e.kind, Kind::Assign(..) | Kind::Compound { .. } | Kind::Step { .. }) && !matches!(e.kind, Kind::Yield(_)) => {
                w.places([e]);
                return format!("{params} => {}", self.text(e));
            }
            [] => return format!("{params} => {{ }}"),
            _ => w.code(&l.body, &mut inside),
        }
        format!("{params} =>\n{{\n{}}}", inside.marked("    "))
    }

    pub fn typer(&self) -> Typer<'_> {
        Typer { a: self.a, vars: self.vars }
    }

    fn helper(&self, name: &str, args: &[Expr], ty: &Type) -> (String, u8) {
        let unsafe_class = || {
            self.names.spaces.borrow_mut().insert("System.Runtime.CompilerServices".into());
            "Unsafe"
        };
        let given: Vec<String> = args.iter().map(|a| self.passed(a, "ref ")).collect();
        match name {
            "CheckFinite" => self.expr(&args[0]),
            "(Exception)" => {
                self.names.spaces.borrow_mut().insert("System".into());
                (cast("Exception", self.at(&args[0], UNARY), false), UNARY)
            }
            "__refvalue" => (format!("__refvalue({}, {})", given.join(", "), self.ty(ty.target().unwrap_or(ty))), PRIMARY),
            "NullRef" => (format!("{}.NullRef<{}>()", unsafe_class(), self.ty(ty.target().unwrap_or(ty))), PRIMARY),
            n if n.starts_with("__") => (if args.is_empty() { n.to_string() } else { format!("{n}({})", given.join(", ")) }, PRIMARY),
            n => (format!("{}.{n}({})", unsafe_class(), given.join(", ")), PRIMARY),
        }
    }

    /// What follows a sign, so that two of them never make another operator.
    fn prefixed(&self, e: &Expr) -> String {
        let text = self.at(e, UNARY);
        if text.starts_with(['-', '+']) { format!("({text})") } else { text }
    }

    fn list(&self, items: &[Expr]) -> String {
        items.iter().map(|i| self.at(i, ASSIGN)).collect::<Vec<_>>().join(", ")
    }

    /// The type of the elements, and the brackets that come after those with
    /// the size.
    fn element_type(&self, element: &Type) -> (String, String) {
        let text = self.ty(element);
        if !matches!(element, Type::Array(..)) {
            return (text, String::new());
        }
        let cut = text.len() - text.chars().rev().take_while(|c| matches!(c, '[' | ']' | ',')).count();
        (text[..cut].to_string(), text[cut..].to_string())
    }

    /// The content of an array. Long ones take several lines.
    fn items(&self, items: &[Expr]) -> String {
        const PER_LINE: usize = 16;
        let texts: Vec<String> = items.iter().map(|i| if let (Kind::ArrayOf(_, inner), Type::Unknown) = (&i.kind, &i.ty) { self.items(inner) } else { self.at(i, ASSIGN) }).collect();
        if texts.len() <= PER_LINE && texts.iter().map(String::len).sum::<usize>() < 160 {
            return format!("{{ {} }}", texts.join(", "));
        }
        let longest = texts.iter().map(String::len).max().unwrap_or(0);
        let per_line = if longest > 60 { 1 } else if longest > 12 { 4 } else { PER_LINE };
        let lines: Vec<String> = texts.chunks(per_line).map(|c| format!("    {}", c.join(", "))).collect();
        format!("{{\n{}\n}}", lines.join(",\n"))
    }

    fn binary(&self, op: Op, checked: bool, left: &Expr, right: &Expr) -> (String, u8) {
        let (sign, level) = sign(op);
        // Bits are easier to see in base 16.
        let bits = |e: &Expr| match e.kind {
            Kind::Int(n) if matches!(op, Op::And | Op::Or | Op::Xor) && n > 9 && e.ty.is_integer() => {
                let suffix = match e.ty {
                    Type::U4 => "u",
                    Type::I8 => "L",
                    Type::U8 => "uL",
                    _ => "",
                };
                Some(format!("0x{n:x}{suffix}"))
            }
            _ => None,
        };
        let left_text = bits(left).unwrap_or_else(|| self.at(left, level));
        let right_text = bits(right).unwrap_or_else(|| {
            let text = self.at(right, level + 1);
            if text.starts_with(sign) { format!("({text})") } else { text }
        });
        let text = format!("{left_text} {sign} {right_text}");
        match () {
            _ if checked => (format!("checked({text})"), PRIMARY),
            _ if left.is_constant() && right.is_constant() => (format!("unchecked({text})"), PRIMARY),
            _ => (text, level),
        }
    }

    fn compare(&self, test: Test, left: &Expr, right: &Expr) -> (String, u8) {
        let (sign, level) = match test {
            Test::Eq => ("==", EQUAL),
            Test::Ne => ("!=", EQUAL),
            Test::Lt => ("<", ORDER),
            Test::Le => ("<=", ORDER),
            Test::Gt => (">", ORDER),
            Test::Ge => (">=", ORDER),
        };
        // Zero needs no type.
        let bits = matches!(left.kind, Kind::Binary { op: Op::And, .. });
        let zero = matches!(right.kind, Kind::Int(0)) && match right.ty {
            Type::U4 | Type::I8 | Type::U8 => true,
            Type::Named(..) => bits || self.constants(&right.ty).is_none(),
            _ => false,
        };
        let right_text = if zero { "0".to_string() } else { self.at(right, level + 1) };
        // Some classes give another meaning to `==`, and the code does not use it.
        let left_text = if self.redefines_equality(&left.ty) && !self.is_null(right) && level == EQUAL { format!("(object){}", self.at(left, UNARY)) } else { self.unboxed(left, right, level) };
        (format!("{left_text} {sign} {right_text}"), level)
    }

    /// A value as the object that it is, for the operations that do not look for
    /// its members later.
    fn settled(&self, e: &Expr, level: u8) -> String {
        if e.ty.is_dynamic() { cast("object", self.at(e, UNARY), false) } else { self.at(e, level) }
    }

    fn is_null(&self, e: &Expr) -> bool {
        e.kind == Kind::Null || e.kind == Kind::Default && self.a.is_value(&e.ty) == Some(false)
    }

    /// A value of a generic type can be compared with `null` directly.
    fn unboxed(&self, e: &Expr, other: &Expr, level: u8) -> String {
        match &e.kind {
            Kind::Boxed(inner) if self.is_null(other) && self.a.is_value(&inner.ty).is_none() => self.at(inner, level),
            _ => self.at(e, level),
        }
    }

    fn redefines_equality(&self, t: &Type) -> bool {
        match t {
            Type::Text => true,
            Type::Named(TypeId::Own(i), _) => !self.a.is_enum(*i) && self.a.types[*i].methods.clone().any(|m| self.a.methods[m].name == "op_Equality"),
            _ => self.a.is(t, "System", "Type") || self.a.is(t, "System", "Delegate"),
        }
    }

    fn choose(&self, three: &[Expr; 3], ty: &Type) -> (String, u8) {
        let [c, a, b] = three;
        let by_ref = if matches!(ty, Type::Ref(_)) { "ref " } else { "" };
        let mut first = self.at(a, CHOICE + 1);
        // Without a type of its own, the first value takes that of the result.
        if by_ref.is_empty() && a.ty != b.ty && a.ty != *ty && b.ty != *ty && !ty.is_primitive() && *ty != Type::Unknown {
            first = cast(&self.ty(ty), self.at(a, UNARY), self.at(a, UNARY).starts_with('-'));
        }
        (format!("{} ? {by_ref}{first} : {by_ref}{}", self.at(c, CHOICE + 1), self.at(b, CHOICE)), CHOICE)
    }

    /// `x?.f()`, or the condition and the access when a cast comes first and
    /// the object has to be written twice.
    pub fn unless(&self, object: &Expr, access: &Expr) -> Result<String, (String, String)> {
        let whole = self.text(access);
        let object = self.at(object, PRIMARY);
        match whole.strip_prefix(ITSELF).filter(|r| r.starts_with(['.', '['])) {
            Some(rest) => Ok(format!("{object}?{rest}")),
            None => Err((format!("{object} != null"), whole.replace(ITSELF, &object))),
        }
    }

    /// What comes before the name of a member.
    fn member(&self, object: Option<&Expr>, owner: &Type, base: bool, name: &str, real: &str) -> String {
        match object {
            _ if base => format!("base.{name}"),
            Some(Expr { kind: Kind::Token(Member::Type(t)), .. }) => format!("{}.{name}", self.ty(t)),
            Some(o) if self.is_this(o) && self.hides(&o.ty, owner) && !self.answers(&o.ty, real) => format!("(({})this).{name}", self.ty(owner)),
            Some(o) if self.is_this(o) => if self.taken.contains(name) { format!("this.{name}") } else { name.to_string() },
            Some(Expr { kind: Kind::Deref(p), .. }) if matches!(p.ty, Type::Pointer(_)) => {
                self.is_unsafe.set(true);
                format!("{}->{name}", self.at(p, PRIMARY))
            }
            Some(Expr { kind: Kind::Boxed(inner), .. }) if matches!(inner.ty, Type::Var(_) | Type::MethodVar(_)) || !self.is_interface(owner) => format!("{}.{name}", self.at(inner, PRIMARY)),
            Some(o) if o.ty.is_dynamic() && !owner.is_dynamic() => format!("({}).{name}", self.settled(o, UNARY)),
            Some(o) if self.hides(&o.ty, owner) && !self.answers(&o.ty, real) => format!("(({}){}).{name}", self.ty(owner), self.at(o, UNARY)),
            // The span of an array has other methods than the array.
            Some(o @ Expr { kind: Kind::ArrayOf(..), .. }) if !matches!(o.ty, Type::Array(..)) => format!("{}.{name}", cast_first(&self.ty(&o.ty), &self.at(o, UNARY))),
            Some(o) => format!("{}.{name}", self.at(o, PRIMARY)),
            None if *owner == Type::Unknown => name.to_string(),
            None if self.is_inside(owner) && !self.taken.contains(name) => name.to_string(),
            None => format!("{}.{name}", self.whole(owner)),
        }
    }

    /// Whether a type accepts `null`, so that `as` can give it.
    fn can_be_null(&self, t: &Type) -> bool {
        const CLASS: u32 = 4;
        let generic = match t {
            Type::Var(n) => self.scope.ty.and_then(|t| self.a.types[t].generics.get(*n as usize)),
            Type::MethodVar(n) => self.names.of_method(*n, self.scope),
            t => return self.a.is_value(t) == Some(false),
        };
        generic.is_some_and(|g| g.flags & CLASS != 0 || g.constraints.iter().any(|c| self.a.is_value(c) == Some(false) && !self.is_interface(c)))
    }

    /// Whether C# only converts between these types through `object`.
    fn is_far(&self, from: &Type, to: &Type) -> bool {
        let generic = |t: &Type| matches!(t, Type::Var(_) | Type::MethodVar(_));
        match (from, to) {
            (Type::Object | Type::Dynamic, _) => false,
            (_, to) if generic(to) => !self.is_interface(from),
            (Type::Array(a, _), Type::Array(b, _)) => a != b && (generic(a) || self.is_far(a, b)),
            (Type::Named(a, one), Type::Named(b, two)) => a == b && one != two && !self.is_interface(from),
            _ => false,
        }
    }

    fn is_interface(&self, t: &Type) -> bool {
        match t {
            Type::Named(TypeId::Own(i), _) => self.a.is_interface(*i),
            Type::Named(id, _) => library::kind(self.a, t).map_or_else(
                || {
                    let mut name = self.a.names_of(*id).1.chars();
                    name.next() == Some('I') && name.next().is_some_and(char::is_uppercase)
                },
                |k| k == "interface",
            ),
            _ => false,
        }
    }

    /// Whether a type may answer to an interface only for those who ask through
    /// the interface.
    fn hides(&self, ty: &Type, interface: &Type) -> bool {
        let ty = if let Type::Ref(t) = ty { t } else { ty };
        if ty == interface || !self.is_interface(interface) || matches!(ty, Type::Unknown | Type::Var(_) | Type::MethodVar(_)) || self.is_interface(ty) {
            return false;
        }
        // A copy of a structure would lose what the method changes.
        !(matches!(ty, Type::Named(TypeId::Library(_), _)) && self.a.is_value(ty) == Some(true))
    }

    /// Whether a structure of the program has a method under its own name.
    fn answers(&self, ty: &Type, name: &str) -> bool {
        self.a.own(ty).is_some_and(|t| self.a.is_value(ty) == Some(true) && t.methods.clone().any(|m| self.a.methods[m].name == name && self.a.methods[m].flags & 7 == 6))
    }

    /// The name of a type in front of a member, where a tuple has no short form.
    fn whole(&self, t: &Type) -> String {
        match t {
            Type::Named(id, args) if !self.a.is(t, "System", "Decimal") => self.names.long(*id, args, self.scope),
            Type::I | Type::U => {
                self.names.spaces.borrow_mut().insert("System".into());
                if *t == Type::I { "IntPtr" } else { "UIntPtr" }.to_string()
            }
            t => self.ty(t),
        }
    }

    pub fn is_this(&self, e: &Expr) -> bool {
        match &e.kind {
            Kind::Var(v) => self.vars[*v].origin == Origin::This,
            Kind::Deref(a) => self.is_this(a),
            _ => false,
        }
    }

    /// Whether the text is in this very type.
    fn is_inside(&self, owner: &Type) -> bool {
        self.scope.ty.is_some_and(|t| self.a.itself(t) == *owner)
    }

    /// Whether a call goes to the version of the base class.
    fn is_base(&self, object: Option<&Expr>, method: &MethodRef, direct: bool) -> bool {
        // The same method answers with or without `base`.
        let can_change = method.own.is_none_or(|m| self.a.methods[m].flags & 0x40 != 0);
        can_change && direct && object.is_some_and(|o| self.is_this(o)) && !self.is_inside(&method.owner) && self.scope.ty.is_some_and(|t| !self.a.is_struct(t))
    }

    fn property(&self, p: &Access) -> String {
        let base = self.is_base(p.object.as_ref(), &p.method, p.direct);
        let own = self.a.own(&p.method.owner).zip(p.method.own).and_then(|(def, m)| {
            let Type::Named(TypeId::Own(i), _) = p.method.owner else { return None };
            let property = def.properties.iter().position(|q| q.getter == Some(m) || q.setter == Some(m));
            let event = def.events.iter().position(|e| e.add == Some(m) || e.remove == Some(m));
            property.map(|n| self.names.properties[i][n].clone()).or(event.map(|n| self.names.events[i][n].clone()))
        });
        let name = own.clone().unwrap_or_else(|| valid(&p.name));
        let count = p.method.signature.params.len();
        if p.args.is_empty() {
            return self.member(p.object.as_ref(), &p.method.owner, base, &name, &p.method.name);
        }
        let args: Vec<String> = p.args.iter().enumerate().map(|(i, a)| self.argument(a, &p.method, i, count)).collect();
        let indexer = own.is_some() || matches!(p.name.as_str(), "Item" | "Chars") || p.method.owner.is_dynamic();
        if !indexer {
            let name = valid(&p.method.name);
            return format!("{}({})", self.member(p.object.as_ref(), &p.method.owner, base, &name, &p.method.name), args.join(", "));
        }
        let object = match &p.object {
            _ if base => "base".to_string(),
            Some(Expr { kind: Kind::Boxed(inner), .. }) if matches!(inner.ty, Type::Var(_) | Type::MethodVar(_)) => self.at(inner, PRIMARY),
            Some(o) if self.hides(&o.ty, &p.method.owner) && !self.answers(&o.ty, &p.method.name) => format!("(({}){})", self.ty(&p.method.owner), self.at(o, UNARY)),
            Some(o) => self.at(o, PRIMARY),
            None => self.ty(&p.method.owner),
        };
        format!("{object}[{}]", args.join(", "))
    }

    /// The name of a method with what comes before it.
    pub fn method_name(&self, object: Option<&Expr>, m: &MethodRef, direct: bool) -> String {
        self.bare_name(object, m, direct) + &self.given(m)
    }

    /// How many generic types a function inside a method takes from it, before
    /// its own.
    fn inherited(&self, m: &MethodRef) -> usize {
        let local = m.own.filter(|i| self.local_names.is_some_and(|l| l.contains_key(i)));
        local.zip(self.scope.method).map_or(0, |(m, root)| Hidden::first_generic(self.a, root, m))
    }

    /// The types that a generic method receives.
    fn given(&self, m: &MethodRef) -> String {
        let args = &m.args[self.inherited(m).min(m.args.len())..];
        // The compiler finds by itself the types that have no name.
        if args.is_empty() || m.args.iter().any(|a| self.names.is_nameless(a)) {
            return String::new();
        }
        format!("<{}>", args.iter().map(|a| self.ty(a)).collect::<Vec<_>>().join(", "))
    }

    /// The name of a method without the types that it receives.
    fn bare_name(&self, object: Option<&Expr>, m: &MethodRef, direct: bool) -> String {
        if let Some(name) = m.own.and_then(|i| self.local_names?.get(&i)) {
            return name.clone();
        }
        let name = m.own.map_or_else(|| valid(&m.name), |i| self.names.methods[i].clone());
        // The class has it only for those who ask through an interface.
        let above = m.own.filter(|_| m.name.contains('.')).and_then(|i| self.a.types[self.a.methods[i].owner].overrides.iter().find(|o| o.0 == i));
        if let (Some((_, asked)), Some(o)) = (above, object) {
            return format!("(({}){}).{name}", self.ty(&asked.owner.with(m.owner.generic_args(), &[])), self.at(o, UNARY));
        }
        self.member(object, &m.owner, self.is_base(object, m, direct), &name, &m.name)
    }

    /// An argument that a method receives.
    fn argument(&self, a: &Expr, method: &MethodRef, index: usize, count: usize) -> String {
        let wanted = method.used().params.get(index).cloned().unwrap_or(Type::Unknown);
        let is_dynamic = method.signature.convention == DYNAMIC;
        if matches!(wanted, Type::Ref(_)) {
            let mode = if is_dynamic && matches!(a.kind, Kind::Given(_)) { "out " } else { self.mode(method, index) };
            return self.passed(a, mode);
        }
        if a.ty.is_dynamic() && !is_dynamic {
            return self.settled(a, ASSIGN);
        }
        let small = matches!(a.kind, Kind::Int(_)) && matches!(a.ty, Type::I1 | Type::U1 | Type::I2 | Type::U2 | Type::I | Type::U);
        let differs = a.ty != wanted || small || a.kind == Kind::Null;
        if differs && self.is_overloaded(method, count, &wanted, a) {
            let object = Type::Object;
            let shown = if matches!(wanted, Type::Unknown) { &object } else { &wanted };
            return cast(&self.ty(shown), self.at(a, UNARY), self.at(a, UNARY).starts_with('-'));
        }
        self.at(a, ASSIGN)
    }

    /// Whether another method of the same name could take the argument.
    fn is_overloaded(&self, method: &MethodRef, count: usize, wanted: &Type, a: &Expr) -> bool {
        let several = |t: &crate::dotnet::TypeDef| t.methods.clone().filter(|m| self.a.methods[*m].name == method.name && self.a.methods[*m].signature.params.len() == count).count() > 1;
        match self.a.own(&method.owner) {
            Some(def) => several(def),
            // Several values at once, or one that is an array?
            None if *wanted == Type::Object && matches!(a.ty, Type::Array(..) | Type::Null) => true,
            None => OVERLOADED.contains(&method.name.as_str()) || method.name == ".ctor" && a.kind == Kind::Null,
        }
    }

    /// An address given to a method.
    fn passed(&self, a: &Expr, mode: &str) -> String {
        match &a.ty {
            Type::Ref(_) => format!("{mode}{}", self.at(a, PRIMARY)),
            _ => self.at(a, ASSIGN),
        }
    }

    pub fn mode(&self, method: &MethodRef, index: usize) -> &'static str {
        mode(self.a, method, index)
    }

    fn call(&self, c: &Call) -> (String, u8) {
        let m = &c.method;
        let count = c.args.len();
        if c.object.as_ref().is_none_or(|o| matches!(o.kind, Kind::Token(_))) {
            if let Some(done) = self.special(c) {
                return done;
            }
        }
        if m.name == CLONE {
            if let Some(o) = &c.object {
                return (format!("{} with {{ }}", self.at(o, UNARY)), WITH);
            }
        }
        let mut args: Vec<String> = c.args.iter().enumerate().map(|(i, a)| self.argument(a, m, i, count)).collect();
        if m.name == ".ctor" {
            // A structure that is filled where it is.
            if let Some(o) = &c.object {
                return (format!("{} = new {}({})", self.at(o, UNARY), self.whole(&m.owner), args.join(", ")), ASSIGN);
            }
        }
        // `f(x)` is the way to call what a variable contains.
        if let Some(o) = c.object.as_ref().filter(|_| m.name.is_empty() || m.name == "Invoke" && self.is_delegate(&m.owner)) {
            return (format!("{}({})", self.at(o, PRIMARY), args.join(", ")), PRIMARY);
        }
        let given = if deducible(self.a, m, &c.args, self.inherited(m)) { String::new() } else { self.given(m) };
        let is_local = m.own.is_some_and(|i| self.local_names.is_some_and(|l| l.contains_key(&i)));
        if !is_local && extends(self.a, m, &c.args, &self.names.extensions) {
            if let Type::Named(id, _) = &m.owner {
                let space = self.a.names_of(*id).0;
                if !space.is_empty() {
                    self.names.spaces.borrow_mut().insert(space.to_string());
                }
            }
            let name = m.own.map_or_else(|| valid(&m.name), |i| self.names.methods[i].clone());
            args.remove(0);
            return (format!("{}.{name}{given}({})", self.at(&c.args[0], PRIMARY), args.join(", ")), PRIMARY);
        }
        (format!("{}{}({})", self.bare_name(c.object.as_ref(), m, c.direct), given, args.join(", ")), PRIMARY)
    }

    fn is_delegate(&self, t: &Type) -> bool {
        let Type::Named(id, _) = t else { return false };
        match id {
            TypeId::Own(i) => self.a.is_delegate(*i),
            TypeId::Library(_) => {
                if let Some(kind) = library::kind(self.a, t) {
                    return kind == "delegate";
                }
                let name = bare(self.a.names_of(*id).1).0;
                matches!(name, "Action" | "Func" | "Predicate" | "Comparison" | "Converter") || ["Handler", "Callback", "Delegate"].iter().any(|e| name.ends_with(e))
            }
        }
    }

    /// Functions that C# writes in another way.
    fn special(&self, c: &Call) -> Option<(String, u8)> {
        let m = &c.method;
        let name = m.name.as_str();
        match (&c.args[..], name) {
            ([Expr { kind: Kind::Token(Member::Type(t)), .. }], "GetTypeFromHandle") => return Some((self.type_of(t), PRIMARY)),
            ([a, b], _) => {
                if let Some((sign, _)) = name.strip_prefix("op_Checked").and_then(|n| operator(&format!("op_{n}"))) {
                    return Some((format!("checked({} {sign} {})", self.at(a, UNARY), self.at(b, UNARY)), PRIMARY));
                }
                if let Some((sign, level)) = operator(name) {
                    return Some((format!("{} {sign} {}", self.at(a, level), self.at(b, level + 1)), level));
                }
            }
            ([a], "op_Implicit" | "op_Explicit") => return Some((cast(&self.ty(&m.used().returns), self.at(a, UNARY), self.at(a, UNARY).starts_with('-')), UNARY)),
            ([a], "op_True") => return Some((format!("{} ? true : false", self.at(a, CHOICE + 1)), CHOICE)),
            ([a], "op_False") => return Some((format!("{} ? false : true", self.at(a, CHOICE + 1)), CHOICE)),
            ([a], "op_Increment" | "op_Decrement") => {
                let sign = if name == "op_Increment" { "+" } else { "-" };
                return Some((format!("{} {sign} 1", self.at(a, ADD)), ADD));
            }
            ([a], n) if n.starts_with("op_") => return Some((format!("{}{}", declared_operator(n)?, self.prefixed(a)), UNARY)),
            _ => {}
        }
        self.joined(c).map(|parts| (parts.join(" + "), ADD))
    }

    /// Texts put one after the other.
    fn joined(&self, c: &Call) -> Option<Vec<String>> {
        let is_join = |c: &Call| c.method.owner == Type::Text && c.method.name == "Concat" && c.method.args.is_empty();
        // C# makes the text of a number by itself.
        let given = match &c.args[..] {
            [Expr { kind: Kind::ArrayOf(Type::Text, items), .. }] if items.len() > 1 => items,
            all if all.len() > 4 => return None,
            all => all,
        };
        let args: Vec<&Expr> = given
            .iter()
            .map(|a| match &a.kind {
                Kind::Call(inner) if inner.method.name == "ToString" && inner.args.is_empty() => inner.object.as_ref().filter(|o| self.a.is_value(&o.ty) == Some(true)).unwrap_or(a),
                Kind::Boxed(inner) => inner,
                // Nothing adds nothing.
                Kind::Unless(object, access) if matches!(&access.kind, Kind::Call(c) if c.method.name == "ToString" && c.args.is_empty() && matches!(c.object, Some(Expr { kind: Kind::Itself, .. }))) => object,
                _ => a,
            })
            .collect();
        // One of the first two must be a text, or `+` would add numbers.
        let is_text = |a: &Expr| a.ty == Type::Text && a.kind != Kind::Null;
        let args = if args.iter().take(2).any(|a| is_text(a)) { args } else { given.iter().collect() };
        if !is_join(c) || args.len() < 2 || !args.iter().take(2).any(|a| is_text(a)) {
            return None;
        }
        let inner = |e: &Expr| matches!(&e.kind, Kind::Call(c) if is_join(c));
        Some(args.iter().enumerate().map(|(i, a)| self.at(a, if i == 0 && inner(a) { ADD } else { MUL })).collect())
    }

    /// What `place = place + ...` adds to a text.
    fn appended(&self, place: &Expr, value: &Expr) -> Option<String> {
        let Kind::Call(c) = &value.kind else { return None };
        let args = match &c.args[..] {
            [Expr { kind: Kind::ArrayOf(_, items), .. }] => items,
            all => all,
        };
        let first = args.first().filter(|f| place.ty == Type::Text && same(f, place))?;
        let simple = first.parts().iter().all(|p| matches!(p.kind, Kind::Var(_)));
        // The rest is added first, so it must be made of texts too.
        let rest = &args[1..];
        (simple && (rest.len() == 1 || rest.first().is_some_and(|a| a.ty == Type::Text))).then(|| self.joined(c).map(|p| p[1..].join(" + ")))?
    }

    /// `typeof`, also for a generic type without its parameters.
    pub fn type_of(&self, t: &Type) -> String {
        if let Type::Named(id, args) = t {
            if args.is_empty() {
                return format!("typeof({})", self.names.open(*id, self.scope));
            }
        }
        format!("typeof({})", self.ty(t))
    }

    /// The type of a variable where it is declared with its first value.
    pub fn var_ty(&self, t: &Type) -> String {
        if self.names.is_nameless(t) { "var".into() } else { self.ty(t) }
    }

    /// `new { A = 1 }`
    fn nameless(&self, ty: &Type, args: &[Expr]) -> String {
        let Type::Named(TypeId::Own(i), _) = ty else { return String::new() };
        let all: Vec<String> = args.iter().zip(&self.names.properties[*i]).map(|(a, name)| format!("{name} = {}", self.at(a, ASSIGN))).collect();
        format!("new {}", braces(&all))
    }

    /// An object and what is between its braces.
    fn filled(&self, base: &Expr, items: &[Expr]) -> (String, u8) {
        let all = self.between(&items.iter().map(|i| self.in_braces(i)).collect::<Vec<_>>());
        let body = braces(&all);
        match &base.kind {
            Kind::Call(c) if c.method.name == CLONE => {
                let object = c.object.as_ref().map(|o| self.at(o, UNARY)).unwrap_or_default();
                (format!("{object} with {body}"), WITH)
            }
            Kind::New(..) => {
                let text = self.text(base);
                let text = text.strip_suffix("()").unwrap_or(&text);
                (if body.starts_with('\n') { format!("{text}{body}") } else { format!("{text} {body}") }, PRIMARY)
            }
            Kind::Default => (format!("new {} {body}", self.whole(&base.ty)), PRIMARY),
            _ => (format!("{} with {body}", self.at(base, UNARY)), WITH),
        }
    }

    /// What one step fills, from the outside, and its value.
    fn in_braces(&self, item: &Expr) -> (Vec<String>, String) {
        let (place, value) = match &item.kind {
            Kind::Assign(place, value) => (Some(&**place), format!(" = {}", self.at(value, ASSIGN))),
            Kind::Call(c) => {
                let count = c.args.len();
                let args: Vec<String> = c.args.iter().enumerate().map(|(i, a)| self.argument(a, &c.method, i, count)).collect();
                (c.object.as_ref(), if count == 1 { args[0].clone() } else { format!("{{ {} }}", args.join(", ")) })
            }
            _ => (None, self.text(item)),
        };
        let mut path = Vec::new();
        let mut place = place;
        while let Some(e) = place.filter(|e| e.kind != Kind::Itself) {
            let inner = match &e.kind {
                Kind::Field(Some(o), _) => &**o,
                Kind::Property(p) if p.object.is_some() => p.object.as_ref().unwrap(),
                Kind::Address(e) => {
                    place = Some(e);
                    continue;
                }
                _ => break,
            };
            let (all, before) = (self.at(e, PRIMARY), self.at(inner, PRIMARY));
            path.push(all.strip_prefix(&before).unwrap_or(&all).trim_start_matches('.').to_string());
            place = Some(inner);
        }
        path.reverse();
        (path, value)
    }

    /// Steps that fill the same member go together.
    fn between(&self, items: &[(Vec<String>, String)]) -> Vec<String> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < items.len() {
            let (path, value) = &items[i];
            let is_set = value.starts_with(" = ");
            let deep = path.len() > usize::from(is_set);
            if !deep {
                out.push(format!("{}{value}", path.concat()));
                i += 1;
                continue;
            }
            let same = items[i..].iter().take_while(|(p, v)| p.len() > usize::from(v.starts_with(" = ")) && p[0] == path[0]).count();
            let inner: Vec<(Vec<String>, String)> = items[i..i + same].iter().map(|(p, v)| (p[1..].to_vec(), v.clone())).collect();
            out.push(format!("{} = {}", path[0], braces(&self.between(&inner))));
            i += same;
        }
        out
    }

    /// `$"text {value}"`
    fn interpolated(&self, pieces: &[Piece]) -> String {
        let inside = |t: &[u16]| {
            let text = quoted(t);
            text[1..text.len() - 1].replace('{', "{{").replace('}', "}}")
        };
        let mut out = String::from("$\"");
        for p in pieces {
            match p {
                Piece::Text(t) => out.push_str(&inside(t)),
                Piece::Value { value, width, format, .. } => {
                    let text = self.at(value, EITHER);
                    // A colon would start the format.
                    let text = if text.contains("::") || text.starts_with('{') { format!("({text})") } else { text };
                    let width = if *width == 0 { String::new() } else { format!(",{width}") };
                    let format = format.as_ref().map(|f| format!(":{}", inside(f))).unwrap_or_default();
                    out.push_str(&format!("{{{text}{width}{format}}}"));
                }
            }
        }
        out.push('"');
        out
    }

    fn new_object(&self, m: &MethodRef, args: &[Expr]) -> String {
        if let [Expr { kind: Kind::Lambda(l), .. }] = args {
            return format!("new {}({})", self.whole(&m.owner), self.lambda(l));
        }
        if self.names.is_nameless(&m.owner) {
            return self.nameless(&m.owner, args);
        }
        if let [object, Expr { kind: Kind::Function(_, target), .. }] = args {
            let object = Some(object).filter(|o| !self.is_null(o));
            // The method of an object, even when the code does not look for a derived one.
            return format!("new {}({})", self.whole(&m.owner), self.method_name(object, target, false));
        }
        if let ([value], true) = (args, self.a.is(&m.owner, "System", "Nullable`1")) {
            return cast(&self.ty(&m.owner), self.at(value, UNARY), self.at(value, UNARY).starts_with('-'));
        }
        if let Some(text) = self.a.is(&m.owner, "System", "Decimal").then(|| decimal(args)).flatten() {
            return text;
        }
        let given: Vec<String> = args.iter().enumerate().map(|(i, a)| self.argument(a, m, i, args.len())).collect();
        if is_tuple(self.a, &m.owner) && given.len() == m.owner.generic_args().len() {
            let typed = args.iter().zip(&given).zip(m.owner.generic_args()).map(|((e, text), t)| if self.is_null(e) { cast(&self.ty(t), text.clone(), false) } else { text.clone() });
            return format!("({})", typed.collect::<Vec<_>>().join(", "));
        }
        format!("new {}({})", self.whole(&m.owner), given.join(", "))
    }
}

/// Stands for the object that braces complete.
const ITSELF: &str = "\u{2}";

/// What goes between braces, on several lines when it is long.
fn braces(items: &[String]) -> String {
    let size: usize = items.iter().map(String::len).sum();
    if size < 100 && !items.iter().any(|i| i.contains('\n')) {
        return if items.is_empty() { "{ }".into() } else { format!("{{ {} }}", items.join(", ")) };
    }
    let lines: Vec<String> = items.iter().map(|i| format!("    {}", i.replace('\n', "\n    "))).collect();
    format!("\n{{\n{}\n}}", lines.join(",\n"))
}

/// Several values together, which the language writes between brackets.
pub fn is_tuple(a: &crate::dotnet::Assembly, ty: &Type) -> bool {
    let count = ty.generic_args().len();
    (2..=7).contains(&count) && a.is(ty, "System", &format!("ValueTuple`{count}"))
}

/// `((type)value)`, before the name of a member.
fn cast_first(ty: &str, value: &str) -> String {
    format!("(({ty}){value})")
}

/// `(type)value`. A sign after the brackets would look like a subtraction.
fn cast(ty: &str, value: String, signed: bool) -> String {
    // `(name)&value` could be an operation on a variable called `name`.
    if signed && value.starts_with('-') || value.starts_with(['&', '*']) && !ty.ends_with('*') { format!("({ty})({value})") } else { format!("({ty}){value}") }
}

/// A decimal number, from the parts that compilers give.
fn decimal(args: &[Expr]) -> Option<String> {
    let known: Option<Vec<i64>> = args.iter().map(|a| if let Kind::Int(n) = a.kind { Some(n) } else { None }).collect();
    let (digits, negative, scale) = match known?[..] {
        [low, middle, high, sign, scale] => {
            let part = |n: i64| u128::from(n as u32);
            (part(high) << 64 | part(middle) << 32 | part(low), sign != 0, usize::try_from(scale).ok().filter(|s| *s <= 28)?)
        }
        [n] => {
            let unsigned = args[0].ty.is_unsigned() && n < 0;
            let value = if args[0].ty == Type::U4 { u128::from(n as u32) } else if unsigned { u128::from(n as u64) } else { u128::from(n.unsigned_abs()) };
            (value, n < 0 && !unsigned && args[0].ty != Type::U4, 0)
        }
        _ => return None,
    };
    let mut text = format!("{digits:0>width$}", width = scale + 1);
    if scale > 0 {
        text.insert(text.len() - scale, '.');
    }
    Some(format!("{}{text}m", if negative { "-" } else { "" }))
}

fn two_comment(why: &str) -> (String, u8) {
    (format!("/* {why} */ default"), UNARY)
}

/// How a method receives the address of a variable.
pub fn mode(a: &Assembly, method: &MethodRef, index: usize) -> &'static str {
    const IN: u32 = 1;
    const OUT: u32 = 2;
    let Some(m) = method.own else {
        // Libraries only say it in their own files.
        let last = index + 1 == method.signature.params.len();
        let usual = if library::kind(a, &method.owner).is_none() && method.name.starts_with("Try") && last { "out " } else { "ref " };
        return library::mode(a, method, index).unwrap_or(usual);
    };
    let Some(p) = a.methods[m].params.get(index) else { return "ref " };
    match p.flags & 3 {
        OUT => "out ",
        IN if a.has_attribute(tables::PARAM, p.row, "System.Runtime.CompilerServices", "IsReadOnlyAttribute") => "in ",
        _ => "ref ",
    }
}

/// Marks the places that methods fill without looking at them.
pub fn mark_given(a: &Assembly, e: &mut Expr) {
    e.parts_mut().into_iter().for_each(|p| mark_given(a, p));
    let (method, args) = match &mut e.kind {
        Kind::Call(c) => (&c.method, &mut c.args),
        Kind::New(m, args) => (&**m, args),
        _ => return,
    };
    for (i, arg) in args.iter_mut().enumerate() {
        if matches!(arg.kind, Kind::Address(_)) && mode(a, method, i) == "out " {
            let Kind::Address(place) = std::mem::replace(&mut arg.kind, Kind::Null) else { unreachable!() };
            arg.kind = Kind::Given(place);
        }
    }
}
