//! Conversions. The intermediate code only knows a few kinds of numbers, and
//! does not tell a character or a boolean from an integer. Here every
//! expression gets the type that C# gives it, and a conversion where C# asks
//! for one.

use crate::dotnet::lift::promoted;
use crate::dotnet::signature::{Type, TypeId};
use crate::dotnet::tree::*;
use crate::dotnet::{Assembly, Member};

pub struct Typer<'a> {
    pub a: &'a Assembly<'a>,
    pub vars: &'a [Var],
}

/// Integers of 4 bytes or more with the other sign.
fn with_sign(t: &Type, signed: bool) -> Type {
    match (t, signed) {
        (Type::U4, true) => Type::I4,
        (Type::U8, true) => Type::I8,
        (Type::U, true) => Type::I,
        (Type::I4, false) => Type::U4,
        (Type::I8, false) => Type::U8,
        (Type::I, false) => Type::U,
        _ => t.clone(),
    }
}

/// Whether C# converts a number by itself, without losing anything.
fn widens(from: &Type, to: &Type) -> bool {
    use Type::*;
    match to {
        I2 => matches!(from, I1 | U1),
        U2 => matches!(from, U1 | Char),
        I4 => matches!(from, I1 | U1 | I2 | U2 | Char),
        U4 => matches!(from, U1 | U2 | Char),
        I8 => matches!(from, I1 | U1 | I2 | U2 | Char | I4 | U4 | I),
        U8 => matches!(from, U1 | U2 | Char | U4 | U),
        I => matches!(from, I1 | U1 | I2 | U2 | Char | I4),
        U => matches!(from, U1 | U2 | Char | U4),
        R4 => from.is_integer() || *from == Char,
        R8 => from.is_integer() || matches!(from, Char | R4),
        _ => false,
    }
}

/// A constant cut to the size of its type.
fn cut(n: i64, t: &Type) -> i64 {
    match t {
        Type::I1 => i64::from(n as i8),
        Type::U1 => i64::from(n as u8),
        Type::I2 => i64::from(n as i16),
        Type::U2 | Type::Char => i64::from(n as u16),
        Type::I4 => i64::from(n as i32),
        Type::U4 => i64::from(n as u32),
        _ => n,
    }
}

fn retype(e: Expr, ty: Type) -> Expr {
    Expr { ty, ..e }
}

fn convert(e: Expr, ty: Type) -> Expr {
    if e.ty == ty {
        return e;
    }
    let at = e.at;
    // Two conversions of integers to the same size are one.
    if let Kind::Convert { checked: false, from, .. } = &e.kind {
        let integers = [&e.ty, &ty, &from.ty].iter().all(|t| t.is_integer() || **t == Type::Char);
        if integers && ty.size().is_some() && ty.size() <= e.ty.size() {
            let Kind::Convert { from, .. } = e.kind else { unreachable!() };
            return convert(*from, ty);
        }
    }
    Expr::new(Kind::Convert { unsigned: false, checked: false, from: e.boxed() }, ty, at)
}

fn compare(test: Test, left: Expr, right: Expr) -> Expr {
    let at = left.at;
    Expr::new(Kind::Compare { test, unsigned: false, left: left.boxed(), right: right.boxed() }, Type::Bool, at)
}

impl Typer<'_> {
    fn is_enum(&self, t: &Type) -> bool {
        match t {
            Type::Named(TypeId::Own(i), _) => self.a.is_enum(*i),
            // Among the structures of libraries, only enumerations are numbers.
            Type::Named(..) => self.a.is_value(t) == Some(true),
            _ => false,
        }
    }

    /// Gives an expression and all its parts their type in C#.
    pub fn fix(&self, e: &mut Expr) {
        // What is changed keeps its own type.
        if let Kind::Assign(place, _) | Kind::Compound { target: place, .. } | Kind::Step { target: place, .. } = &mut e.kind {
            for p in place.parts_mut() {
                self.fix(p);
            }
            self.fix_own(place);
            match &mut e.kind {
                Kind::Assign(place, value) => {
                    self.fix(value);
                    let ty = place.ty.clone();
                    self.settle(value, &ty);
                    e.ty = ty;
                    self.moved(e);
                }
                Kind::Compound { op, target, value, .. } => {
                    self.fix(value);
                    let ty = match op {
                        Op::Shl | Op::Shr => Type::I4,
                        Op::Add | Op::Sub if self.is_enum(&target.ty) => Type::I4,
                        _ if target.ty.size().is_some_and(|s| s < 4) && widens(&value.ty, &target.ty) => value.ty.clone(),
                        _ => target.ty.clone(),
                    };
                    self.settle(value, &ty);
                    e.ty = target.ty.clone();
                }
                Kind::Step { target, .. } => e.ty = target.ty.clone(),
                _ => unreachable!(),
            }
            return;
        }
        // Only `dynamic` values convert an object, with what it is by then.
        if matches!(&e.kind, Kind::Convert { from, .. } if from.ty == Type::Object) {
            return;
        }
        for p in e.parts_mut() {
            self.fix(p);
        }
        self.fix_own(e);
    }

    /// `p = p + 1` is `p++`, for pointers too.
    fn moved(&self, e: &mut Expr) {
        let Kind::Assign(place, value) = &e.kind else { return };
        let Kind::Binary { op, checked: false, left, right, .. } = &value.kind else { return };
        if !matches!(place.ty, Type::Pointer(_)) || !matches!(place.kind, Kind::Var(_)) || left.kind != place.kind {
            return;
        }
        let target = place.clone();
        e.kind = match right.kind {
            Kind::Int(1) => Kind::Step { up: *op == Op::Add, after: true, target },
            _ => Kind::Compound { op: *op, checked: false, target, value: right.clone() },
        };
    }

    /// Converts in place.
    pub fn settle(&self, e: &mut Expr, ty: &Type) {
        let old = std::mem::replace(e, Expr::int(0, 0));
        *e = self.to(old, ty);
    }

    fn fix_own(&self, e: &mut Expr) {
        // These only know what to do when the program runs.
        if e.ty.is_dynamic() && matches!(e.kind, Kind::Binary { .. } | Kind::Compare { .. } | Kind::Neg(_) | Kind::BitNot(_) | Kind::Not(_)) {
            return;
        }
        let taken = |e: &mut Expr| std::mem::replace(e, Expr::int(0, 0));
        match &mut e.kind {
            Kind::Var(v) => e.ty = self.vars[*v].ty.clone(),
            Kind::Truth(inner) => *e = self.truth(taken(inner)),
            Kind::Not(inner) => *e = self.opposite(taken(inner)),
            Kind::Both(a, b) | Kind::Either(a, b) => {
                self.settle(a, &Type::Bool);
                self.settle(b, &Type::Bool);
            }
            Kind::Choose(three) => {
                let [c, a, b] = &mut **three;
                self.settle(c, &Type::Bool);
                let ty = self.common(a, b, &e.ty);
                for side in [a, b] {
                    if !matches!(side.kind, Kind::Boxed(_) | Kind::New(..) | Kind::Default) {
                        *side = self.beside(std::mem::replace(side, Expr::int(0, 0)), &ty);
                    }
                }
                e.ty = ty;
            }
            Kind::OrElse(a, b) => {
                let ty = if b.ty == Type::Null || b.ty == a.ty { a.ty.clone() } else { e.ty.clone() };
                self.settle(b, &ty);
                e.ty = ty;
            }
            Kind::Compare { .. } => self.fix_compare(e),
            Kind::Binary { .. } => self.fix_binary(e),
            Kind::Neg(inner) | Kind::BitNot(inner) => {
                if inner.ty == Type::Bool {
                    self.settle(inner, &Type::I4);
                }
                // The opposite of an unsigned number is a signed one, or does not exist.
                if matches!(e.kind, Kind::Neg(_)) {
                    let Kind::Neg(inner) = &mut e.kind else { unreachable!() };
                    let ty = with_sign(&promoted(&inner.ty), true);
                    self.settle(inner, &ty);
                    e.ty = ty;
                } else {
                    let Kind::BitNot(inner) = &e.kind else { unreachable!() };
                    e.ty = promoted(&inner.ty);
                }
            }
            Kind::Convert { .. } => self.fix_convert(e),
            Kind::Element(_, index) => {
                for i in index {
                    // Indexes of the size of an address come from `for` over an array.
                    if !i.ty.is_integer() && i.ty != Type::Char {
                        self.settle(i, &Type::I4);
                    }
                }
            }
            Kind::NewArray(_, sizes) => sizes.iter_mut().filter(|s| !s.ty.is_integer()).for_each(|s| self.settle(s, &Type::I4)),
            Kind::ArrayOf(element, items) => {
                for i in items {
                    if !matches!(i.kind, Kind::ArrayOf(..)) || matches!(element, Type::Array(..)) && i.ty != Type::Unknown {
                        self.settle(i, element);
                    }
                }
            }
            Kind::Call(c) => {
                let wanted = c.method.used().params;
                self.arguments(&mut c.args, &wanted);
            }
            Kind::Property(p) => {
                let wanted = p.method.used().params;
                self.arguments(&mut p.args, &wanted);
            }
            Kind::New(m, args) => {
                let wanted = m.used().params;
                self.arguments(args, &wanted);
            }
            Kind::Interpolated(pieces) => {
                for p in pieces {
                    if let Piece::Value { value, ty, .. } = p {
                        self.settle(value, ty);
                    }
                }
            }
            Kind::CallPointer(_, s, args) => {
                let wanted = s.params.clone();
                self.arguments(args, &wanted);
            }
            Kind::Deref(a) => {
                if let Some(t) = a.ty.target().filter(|t| **t != Type::Void) {
                    e.ty = t.clone();
                }
            }
            Kind::Token(Member::Type(_)) => {}
            _ => {}
        }
    }

    fn arguments(&self, args: &mut [Expr], wanted: &[Type]) {
        for (a, w) in args.iter_mut().zip(wanted) {
            self.settle(a, w);
        }
    }

    /// One of two values between which a condition chooses. A small number
    /// would become a larger one next to a constant.
    fn beside(&self, e: Expr, ty: &Type) -> Expr {
        let small = ty.is_integer() && ty.size().is_some_and(|s| s < 4);
        match e.kind {
            Kind::Int(n) if small => Expr::new(Kind::Convert { unsigned: false, checked: false, from: Expr::int(cut(n, ty), e.at).boxed() }, ty.clone(), e.at),
            _ => self.to(e, ty),
        }
    }

    /// The type of two values between which a condition chooses.
    fn common(&self, a: &Expr, b: &Expr, known: &Type) -> Type {
        let number = |e: &Expr| matches!(e.kind, Kind::Int(_)) && e.ty == Type::I4;
        match (&a.ty, &b.ty) {
            (x, y) if x == y && *known != Type::Bool => x.clone(),
            (Type::Null, t) | (t, Type::Null) => t.clone(),
            (_, t) if number(a) && (t.is_primitive() || self.is_enum(t)) => t.clone(),
            (t, _) if number(b) && (t.is_primitive() || self.is_enum(t)) => t.clone(),
            (x, y) if widens(x, y) => y.clone(),
            (x, y) if widens(y, x) => x.clone(),
            _ if !matches!(known, Type::Unknown | Type::Null) => known.clone(),
            (x, _) => x.clone(),
        }
    }

    /// Whether an expression is different from zero, false or null.
    fn truth(&self, e: Expr) -> Expr {
        let at = e.at;
        let right = match &e.ty {
            Type::Bool => return e,
            Type::Dynamic if matches!(e.kind, Kind::Cast(_)) => return Expr::new(Kind::Truth(e.boxed()), Type::Bool, at),
            Type::R4 | Type::R8 => Expr::new(Kind::Float(0.0), e.ty.clone(), at),
            t if t.is_primitive() => Expr::new(Kind::Int(0), t.clone(), at),
            t if self.is_enum(t) => Expr::new(Kind::Int(0), t.clone(), at),
            _ => Expr::new(Kind::Null, Type::Null, at),
        };
        compare(Test::Ne, e, right)
    }

    /// The opposite of a condition, without `!` when possible.
    fn opposite(&self, e: Expr) -> Expr {
        let e = self.to(e, &Type::Bool);
        let at = e.at;
        let kind = match e.kind {
            Kind::Not(inner) => return *inner,
            Kind::Compare { test, unsigned, left, right } if matches!(test, Test::Eq | Test::Ne) || !left.ty.is_float() && !right.ty.is_float() => Kind::Compare { test: test.opposite(), unsigned, left, right },
            Kind::Both(a, b) => Kind::Either(self.opposite(*a).boxed(), self.opposite(*b).boxed()),
            Kind::Either(a, b) => Kind::Both(self.opposite(*a).boxed(), self.opposite(*b).boxed()),
            Kind::Int(n) => Kind::Int(i64::from(n == 0)),
            kind => Kind::Not(Expr::new(kind, Type::Bool, at).boxed()),
        };
        Expr::new(kind, Type::Bool, at)
    }

    fn fix_compare(&self, e: &mut Expr) {
        let at = e.at;
        let Kind::Compare { test, unsigned, left, right } = std::mem::replace(&mut e.kind, Kind::Null) else { return };
        let (mut left, mut right) = (*left, *right);
        // Without a sign, all numbers but one are above zero.
        let test = if unsigned && test == Test::Gt && right.kind == Kind::Int(0) { Test::Ne } else { test };
        let equality = matches!(test, Test::Eq | Test::Ne);
        if left.is_constant() && !right.is_constant() && !left.ty.is_float() {
            // The constant comes last, as people write it.
            let test = match test {
                Test::Lt => Test::Gt,
                Test::Gt => Test::Lt,
                Test::Le => Test::Ge,
                Test::Ge => Test::Le,
                t => t,
            };
            e.kind = Kind::Compare { test, unsigned, left: right.boxed(), right: left.boxed() };
            return self.fix_compare(e);
        }
        if left.ty.is_float() || right.ty.is_float() {
            // `!(a >= b)` is not `a < b` when one of them is not a number.
            if unsigned && !equality {
                let inner = Expr::new(Kind::Compare { test: test.opposite(), unsigned: false, left: left.boxed(), right: right.boxed() }, Type::Bool, at);
                e.kind = Kind::Not(inner.boxed());
                return;
            }
        } else if right.kind == Kind::Null || left.kind == Kind::Null {
            for side in [&mut left, &mut right] {
                if matches!(side.ty, Type::I | Type::U) && side.kind == Kind::Null {
                    *side = Expr::new(Kind::Int(0), Type::I, at);
                }
            }
        } else if left.ty == Type::Bool || right.ty == Type::Bool {
            if equality {
                (left, right) = (self.to(left, &Type::Bool), self.to(right, &Type::Bool));
            } else {
                (left, right) = (self.to(left, &Type::I4), self.to(right, &Type::I4));
            }
        } else if left.ty == Type::Char && matches!(right.kind, Kind::Int(n) if (0..0x10000).contains(&n)) {
            // A character compared with a constant is compared with a character.
            right = retype(right, Type::Char);
        } else {
            (left, right) = self.together(left, right, if equality { None } else { Some(unsigned) });
        }
        if right.kind == Kind::Int(0) && left.ty.target().is_some() {
            right = Expr::new(Kind::Null, Type::Null, at);
        }
        e.ty = Type::Bool;
        e.kind = Kind::Compare { test, unsigned: false, left: left.boxed(), right: right.boxed() };
    }

    /// Two integers under a type that suits both.
    fn together(&self, left: Expr, right: Expr, unsigned: Option<bool>) -> (Expr, Expr) {
        let number = |t: &Type| t.is_integer() || *t == Type::Char;
        let chosen = |a: &Expr, b: &Expr| (self.is_enum(&a.ty) && a.ty != b.ty && (number(&b.ty) || self.is_enum(&b.ty))).then(|| a.ty.clone());
        if let Some(ty) = chosen(&left, &right).or_else(|| chosen(&right, &left)) {
            return (self.to(left, &ty), self.to(right, &ty));
        }
        if !number(&left.ty) || !number(&right.ty) {
            return (left, right);
        }
        let (l, r) = (promoted(&left.ty), promoted(&right.ty));
        let small = |e: &Expr| e.ty.size().is_some_and(|s| s < 4);
        let wide = if l.size().unwrap_or(8) >= r.size().unwrap_or(8) && !matches!(right.ty, Type::I | Type::U) { &l } else { &r };
        let ty = match unsigned {
            Some(u) => with_sign(wide, !u),
            // Constants and small numbers take the type of the other side.
            None if left.is_constant() || small(&left) => r.clone(),
            None if right.is_constant() || small(&right) => l.clone(),
            None => l.clone(),
        };
        let fit = |e: Expr| {
            // A small number has the same value with or without a sign.
            if small(&e) && !e.is_constant() && (e.ty.is_unsigned() || !ty.is_unsigned()) { e } else { self.to(e, &ty) }
        };
        (fit(left), fit(right))
    }

    fn fix_binary(&self, e: &mut Expr) {
        let Kind::Binary { op, unsigned, checked, left, right } = std::mem::replace(&mut e.kind, Kind::Null) else { return };
        let (mut left, mut right) = (*left, *right);
        let bits = matches!(op, Op::And | Op::Or | Op::Xor);
        if left.ty.target().is_some() || right.ty.target().is_some() {
            return self.fix_pointers(e, op, left, right);
        }
        let ty = if matches!(op, Op::Shl | Op::Shr) {
            let left_ty = promoted(&left.ty);
            let left_ty = if self.is_enum(&left_ty) || left_ty == Type::Bool { Type::I4 } else { left_ty };
            let ty = if op == Op::Shr { with_sign(&left_ty, !unsigned) } else { left_ty };
            left = if promoted(&left.ty) == ty && left.ty != Type::Bool { left } else { self.to(left, &ty) };
            right = if promoted(&right.ty) == Type::I4 && right.ty != Type::Bool { right } else { self.to(right, &Type::I4) };
            ty
        } else if left.ty.is_float() || right.ty.is_float() {
            if left.ty == Type::R4 && right.ty == Type::R4 { Type::R4 } else { Type::R8 }
        } else if bits && (left.ty == Type::Bool || right.ty == Type::Bool) && [&left, &right].iter().all(|s| s.ty == Type::Bool || matches!(s.kind, Kind::Int(0 | 1))) {
            (left, right) = (self.to(left, &Type::Bool), self.to(right, &Type::Bool));
            Type::Bool
        } else if bits && (self.is_enum(&left.ty) || self.is_enum(&right.ty)) {
            (left, right) = self.together(left, right, None);
            left.ty.clone()
        } else {
            for side in [&mut left, &mut right] {
                if self.is_enum(&side.ty) || side.ty == Type::Bool {
                    self.settle(side, &Type::I4);
                }
            }
            // `c - 'a'`, as people write it.
            if op == Op::Sub && left.ty == Type::Char && matches!(right.kind, Kind::Int(n) if (0x20..0x7f).contains(&n)) {
                right = retype(right, Type::Char);
            } else {
                let sign = (matches!(op, Op::Div | Op::Rem) || checked).then_some(unsigned);
                (left, right) = self.together(left, right, sign);
            }
            let (l, r) = (promoted(&left.ty), promoted(&right.ty));
            [Type::U, Type::I, Type::U8, Type::I8, Type::U4].into_iter().find(|t| l == *t || r == *t).unwrap_or(l)
        };
        e.ty = ty;
        if let (Kind::Int(a), Kind::Int(b), true) = (&left.kind, &right.kind, e.ty.is_integer() && !checked) {
            // Bring together what the compiler already knew.
            let known = match op {
                Op::Add => Some(a.wrapping_add(*b)),
                Op::Sub => Some(a.wrapping_sub(*b)),
                Op::Mul => Some(a.wrapping_mul(*b)),
                Op::And => Some(a & b),
                Op::Or => Some(a | b),
                Op::Xor => Some(a ^ b),
                _ => None,
            };
            if let Some(n) = known {
                e.kind = Kind::Int(cut(n, &e.ty));
                return;
            }
        }
        e.kind = Kind::Binary { op, unsigned: false, checked, left: left.boxed(), right: right.boxed() };
    }

    /// The code counts bytes, and C# counts elements.
    fn fix_pointers(&self, e: &mut Expr, op: Op, left: Expr, right: Expr) {
        let at = e.at;
        if left.ty.target().is_some() && right.ty.target().is_some() {
            let bytes = Type::Pointer(Box::new(Type::U1));
            let [left, right] = [left, right].map(|s| convert(s, bytes.clone()));
            e.ty = Type::I8;
            e.kind = Kind::Binary { op, unsigned: false, checked: false, left: left.boxed(), right: right.boxed() };
            return;
        }
        let (pointer, count) = if left.ty.target().is_some() { (left, right) } else { (right, left) };
        let ty = pointer.ty.clone();
        let Type::Pointer(target) = &ty else {
            // Only a function can move the address of a variable.
            let count = if count.ty == Type::I { count } else { convert(count, Type::I) };
            let count = if op == Op::Sub { Expr::new(Kind::Neg(count.boxed()), Type::I, at) } else { count };
            e.kind = Kind::Helper("AddByteOffset", vec![pointer, count]);
            e.ty = ty;
            return;
        };
        if let Some(count) = self.elements(&count, target) {
            e.kind = Kind::Binary { op, unsigned: false, checked: false, left: pointer.boxed(), right: count.boxed() };
            e.ty = ty;
            return;
        }
        let bytes = Type::Pointer(Box::new(Type::U1));
        let count = if count.ty.is_integer() { count } else { self.to(count, &Type::I4) };
        let moved = Expr::new(Kind::Binary { op, unsigned: false, checked: false, left: convert(pointer, bytes.clone()).boxed(), right: count.boxed() }, bytes, at);
        *e = convert(moved, ty);
    }

    /// A number of elements, from a number of bytes.
    pub fn elements(&self, count: &Expr, target: &Type) -> Option<Expr> {
        self.whole_elements(count, target).map(|mut e| {
            // A pointer moves by any integer.
            while let Kind::Convert { checked: false, from, .. } = &e.kind {
                if e.ty != Type::I || from.ty != Type::I4 {
                    break;
                }
                e = (**from).clone();
            }
            e
        })
    }

    fn whole_elements(&self, count: &Expr, target: &Type) -> Option<Expr> {
        let size = target.size().map(i64::from);
        let is_size = |e: &Expr| match &e.kind {
            Kind::Int(n) => Some(*n) == size,
            Kind::SizeOf(t) => t == target,
            Kind::Convert { from, .. } => matches!(from.kind, Kind::Int(n) if Some(n) == size) || matches!(&from.kind, Kind::SizeOf(t) if t == target),
            _ => false,
        };
        if size == Some(1) && count.ty.is_integer() {
            return Some(count.clone());
        }
        match &count.kind {
            Kind::Int(n) => size.filter(|s| n % s == 0).map(|s| Expr { kind: Kind::Int(n / s), ..count.clone() }),
            Kind::SizeOf(t) if t == target => Some(Expr::int(1, count.at)),
            Kind::Binary { op: Op::Mul, left, right, .. } if is_size(right) => Some((**left).clone()),
            Kind::Convert { from, .. } => self.whole_elements(from, target),
            _ => None,
        }
    }

    fn fix_convert(&self, e: &mut Expr) {
        let to = e.ty.clone();
        let Kind::Convert { unsigned, checked, from } = std::mem::replace(&mut e.kind, Kind::Null) else { return };
        let mut from = *from;
        if from.ty == Type::Bool || to == Type::Bool || self.is_enum(&to) && !checked {
            *e = self.to(from, &to);
            return;
        }
        // An address becomes a pointer.
        if matches!(from.ty, Type::Ref(_)) && matches!(to, Type::I | Type::U) {
            let target = from.ty.target().cloned().unwrap_or(Type::Void);
            *e = Expr { ty: Type::Pointer(Box::new(target)), ..from };
            return;
        }
        if from.ty.target().is_some() && matches!(to, Type::I | Type::U) {
            *e = from;
            return;
        }
        if let (Kind::Int(n), true) = (&from.kind, (to.is_integer() || to == Type::Char) && !checked) {
            let n = if unsigned { cut(*n, &with_sign(&promoted(&from.ty), false)) } else { cut(*n, &with_sign(&promoted(&from.ty), true)) };
            *e = Expr::new(Kind::Int(cut(n, &to)), to, from.at);
            return;
        }
        // Whether the number has a sign matters when it becomes larger.
        let grows = to.is_float() || checked || to.size().unwrap_or(8) > from.ty.size().unwrap_or(8);
        let large = from.ty.size().is_none_or(|s| s >= 4) && from.ty.is_integer();
        if grows && large {
            let ty = with_sign(&from.ty, !unsigned);
            from = self.to(from, &ty);
        } else if grows && unsigned && matches!(from.ty, Type::I1 | Type::I2) {
            from = convert(from, Type::U4);
        }
        let inside = Kind::Convert { unsigned: false, checked, from: from.clone().boxed() };
        *e = if checked { Expr::new(inside, to, e.at) } else { convert(from, to) };
    }

    /// The expression as a value of a type, with a conversion if C# needs one.
    pub fn to(&self, mut e: Expr, ty: &Type) -> Expr {
        let at = e.at;
        // C# makes an object, or a value that can be missing, by itself.
        match e.kind {
            Kind::Boxed(inner) if *ty == Type::Object => return *inner,
            Kind::New(m, mut args) if self.a.is(ty, "System", "Nullable`1") && m.owner == *ty && args.len() == 1 => return args.remove(0),
            Kind::Default if self.a.is(ty, "System", "Nullable`1") => return Expr::new(Kind::Null, Type::Null, at),
            Kind::New(m, mut args) if matches!(args[..], [Expr { kind: Kind::Lambda(_), ty: Type::I, .. }]) && m.owner == *ty => return retype(args.remove(0), m.owner),
            Kind::As(inner) if *ty == Type::Bool => return Expr::new(Kind::Is(inner, e.ty), Type::Bool, at),
            kind => e.kind = kind,
        }
        if e.ty == *ty || matches!(ty, Type::Unknown | Type::Void) {
            return e;
        }
        match e.kind {
            Kind::Int(n) if ty.is_integer() || *ty == Type::Char => return Expr::new(Kind::Int(cut(n, ty)), ty.clone(), at),
            Kind::Int(n) if *ty == Type::Bool => return Expr::new(Kind::Int(i64::from(n != 0)), Type::Bool, at),
            Kind::Int(_) if self.is_enum(ty) => return retype(e, ty.clone()),
            Kind::Int(0) if matches!(ty, Type::Pointer(_) | Type::Function(_)) => return Expr::new(Kind::Null, ty.clone(), at),
            Kind::Float(_) if *ty == Type::R4 && e.ty == Type::R8 => return retype(e, Type::R4),
            Kind::Choose(three) if e.ty.is_primitive() && !ty.is_float() || matches!(three[1].kind, Kind::Int(_)) => {
                let [c, a, b] = *three;
                let (a, b) = (self.beside(a, ty), self.beside(b, ty));
                if *ty == Type::Bool {
                    match (&a.kind, &b.kind) {
                        (Kind::Int(1), Kind::Int(0)) => return c,
                        (Kind::Int(0), Kind::Int(1)) => return self.opposite(c),
                        _ => {}
                    }
                }
                return Expr::new(Kind::Choose(Box::new([c, a, b])), ty.clone(), at);
            }
            Kind::StackAlloc(ref count) if matches!(ty, Type::Pointer(_)) => {
                let Type::Pointer(target) = ty else { unreachable!() };
                if let Some(count) = self.elements(count, target) {
                    return Expr::new(Kind::StackAlloc(count.boxed()), ty.clone(), at);
                }
            }
            Kind::Null | Kind::Default => return retype(e, ty.clone()),
            Kind::Boxed(inner) if self.a.is_value(ty) == Some(false) => return *inner,
            _ => {}
        }
        // Two classes that may have nothing else in common.
        if matches!(e.kind, Kind::Choose(_)) && self.a.is_value(ty) == Some(false) && *ty != Type::Object {
            return retype(e, ty.clone());
        }
        if let Kind::OrElse(a, b) = &mut e.kind {
            let known = |t: &Type| matches!(t, Type::Named(..) | Type::Text | Type::Object | Type::Array(..));
            if self.a.is_value(ty) == Some(false) && a.ty != b.ty && a.ty != *ty && b.ty != *ty && known(&a.ty) && known(&b.ty) {
                let inner = std::mem::replace(&mut **a, Expr::int(0, 0));
                **a = Expr::new(Kind::Convert { unsigned: false, checked: false, from: inner.boxed() }, ty.clone(), at);
                e.ty = ty.clone();
            }
            return e;
        }
        if *ty == Type::Bool {
            return self.truth(e);
        }
        if e.ty == Type::Bool && (ty.is_primitive() || self.is_enum(ty)) {
            let [one, zero] = [1, 0].map(|n| self.beside(Expr::int(n, at), ty));
            return Expr::new(Kind::Choose(Box::new([e, one, zero])), ty.clone(), at);
        }
        let number = |t: &Type| t.is_primitive() || self.is_enum(t);
        if number(&e.ty) && number(ty) {
            return if widens(&e.ty, ty) { e } else { convert(e, ty.clone()) };
        }
        // Between pointers, and between them and numbers.
        let address = |t: &Type| matches!(t, Type::Pointer(_) | Type::Function(_));
        if address(ty) && *ty != Type::Pointer(Box::new(Type::Void)) && (address(&e.ty) || e.ty.is_integer()) || address(&e.ty) && ty.is_integer() {
            return convert(e, ty.clone());
        }
        if let (Type::Pointer(_), Type::Ref(from)) = (ty, &e.ty) {
            let own = Type::Pointer(from.clone());
            return self.to(retype(e, own), ty);
        }
        if let (Type::Ref(target), Type::Pointer(from)) = (ty, &e.ty) {
            // `ref *pointer`
            let same = from == target;
            let pointer = if same { e } else { convert(e, Type::Pointer(target.clone())) };
            return Expr::new(Kind::Address(Expr::new(Kind::Deref(pointer.boxed()), (**target).clone(), at).boxed()), ty.clone(), at);
        }
        e
    }
}
