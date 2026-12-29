//! The operators of `dynamic` values, as they were written. The compiler splits
//! `a.b += c`, `a && b` and `a || b` into steps with variables of its own.

use crate::dotnet::signature::{Type, DYNAMIC};
use crate::dotnet::simplify::same;
use crate::dotnet::tree::*;
use crate::dotnet::Member;
use std::collections::{BTreeSet, HashMap};

pub fn restore(code: &mut Vec<Stmt>, vars: &mut [Var]) {
    let mut any = false;
    each_expr(code, &mut |e| any |= e.ty.is_dynamic() || matches!(&e.kind, Kind::Convert { from, .. } if from.ty == Type::Object));
    if !any {
        return;
    }
    name(code, vars);
    find_owners(code);
    let mut uses = HashMap::new();
    each_expr(code, &mut |e| {
        if let Kind::Var(v) = e.kind {
            *uses.entry(v).or_insert(0) += 1;
        }
    });
    let own = |v: VarId| matches!(vars[v].origin, Origin::Local(_) | Origin::Slot) && !vars[v].shared && !vars[v].captured;
    let count = |v: VarId| if own(v) { uses.get(&v).copied().unwrap_or(0) } else { usize::MAX };
    each_block(code, &mut |b| {
        join_logic(b, &count);
        join_nested(b, &count);
        join_changes(b, &count);
    });
}

/// Calls `f` for all the expressions, also inside other methods, the innermost
/// first.
pub fn each_expr(code: &mut [Stmt], f: &mut dyn FnMut(&mut Expr)) {
    fn go(e: &mut Expr, f: &mut dyn FnMut(&mut Expr)) {
        if let Kind::Lambda(l) = &mut e.kind {
            each_expr(&mut l.body, f);
        }
        if let Kind::Assign(place, _) | Kind::Compound { target: place, .. } | Kind::Step { target: place, .. } = &mut e.kind {
            f(place);
        }
        e.parts_mut().into_iter().for_each(|p| go(p, f));
        f(e);
    }
    for s in code {
        s.exprs_mut().into_iter().for_each(|e| go(e, f));
        if let Stmt::Local(l) = s {
            each_expr(&mut l.body, f);
        }
        s.blocks_mut().into_iter().for_each(|b| each_expr(b, f));
    }
}

/// Calls `f` for all the lists of statements, the innermost first.
pub fn each_block(code: &mut Vec<Stmt>, f: &mut dyn FnMut(&mut Vec<Stmt>)) {
    fn inside(e: &mut Expr, f: &mut dyn FnMut(&mut Vec<Stmt>)) {
        if let Kind::Lambda(l) = &mut e.kind {
            each_block(&mut l.body, f);
        }
        e.parts_mut().into_iter().for_each(|p| inside(p, f));
    }
    for s in code.iter_mut() {
        s.exprs_mut().into_iter().for_each(|e| inside(e, f));
        if let Stmt::Local(l) = s {
            each_block(&mut l.body, f);
        }
        s.blocks_mut().into_iter().for_each(|b| each_block(b, f));
    }
    f(code);
}

/// Declares as `dynamic` the variables that are used so: the program only says
/// it for its members. The conversions to it can then go.
fn name(code: &mut [Stmt], vars: &mut [Var]) {
    let mut found = BTreeSet::new();
    each_expr(code, &mut |e| {
        let inner = match &e.kind {
            Kind::Cast(inner) if e.ty.is_dynamic() => inner,
            Kind::Convert { from, .. } if from.ty == Type::Object => from,
            _ => return,
        };
        if let Kind::Var(v) = inner.kind {
            found.insert(v);
        }
    });
    for v in found {
        if vars[v].ty == Type::Object && matches!(vars[v].origin, Origin::Local(_) | Origin::Slot) {
            vars[v].ty = Type::Dynamic;
        }
    }
    each_expr(code, &mut |e| match &mut e.kind {
        Kind::Var(v) if vars[*v].ty.is_dynamic() => e.ty = Type::Dynamic,
        Kind::Cast(inner) if e.ty.is_dynamic() && (inner.ty.is_dynamic() || matches!(inner.kind, Kind::Null | Kind::Choose(_))) => {
            *e = take(inner);
            if let Kind::Choose(_) = e.kind {
                e.ty = Type::Dynamic;
            }
        }
        Kind::Convert { from, .. } if from.ty == Type::Object && !from.ty.is_dynamic() => {
            let inner = take(from);
            **from = match inner.kind {
                Kind::Choose(_) => Expr { ty: Type::Dynamic, ..inner },
                _ => Expr::new(Kind::Cast(inner.clone().boxed()), Type::Dynamic, inner.at),
            };
        }
        _ => {}
    });
}

fn take(e: &mut Expr) -> Expr {
    std::mem::replace(e, Expr::int(0, 0))
}

/// The variable that a statement fills, and its value.
fn filled(s: &Stmt) -> Option<(VarId, &Expr)> {
    let Stmt::Do(Expr { kind: Kind::Assign(place, value), .. }) = s else { return None };
    if let Kind::Var(v) = place.kind { Some((v, value)) } else { None }
}

fn is_var(e: &Expr, v: VarId) -> bool {
    e.kind == Kind::Var(v)
}

/// The type that `typeof` gives.
fn type_of(e: &Expr) -> Option<Type> {
    let Kind::Call(c) = &e.kind else { return None };
    match &c.args.first()?.kind {
        Kind::Token(Member::Type(t)) if c.method.name == "GetTypeFromHandle" => Some(t.clone()),
        _ => None,
    }
}

/// Static methods and constructors receive their type as a first value, which
/// may be computed long before the call.
fn find_owners(code: &mut Vec<Stmt>) {
    let is_late = |e: &Expr| match &e.kind {
        Kind::Call(c) => c.method.signature.convention == DYNAMIC && c.object.as_ref().is_some_and(|o| !o.ty.is_dynamic()),
        Kind::New(m, args) => m.signature.convention == DYNAMIC && m.owner.is_dynamic() && !args.is_empty(),
        _ => false,
    };
    let (mut known, mut wanted) = (HashMap::new(), BTreeSet::new());
    each_expr(code, &mut |e| {
        if let Kind::Assign(place, value) = &e.kind {
            if let (Kind::Var(v), Some(ty)) = (&place.kind, type_of(value)) {
                known.insert(*v, ty);
            }
        }
        if is_late(e) {
            let first = match &e.kind {
                Kind::Call(c) => c.object.as_ref(),
                Kind::New(_, args) => args.first(),
                _ => None,
            };
            if let Some(Kind::Var(v)) = first.map(|e| &e.kind) {
                wanted.insert(*v);
            }
        }
    });
    let owner = |e: &Expr| type_of(e).or_else(|| if let Kind::Var(v) = e.kind { known.get(&v).cloned() } else { None });
    each_expr(code, &mut |e| {
        let late = is_late(e);
        match &mut e.kind {
            Kind::Call(c) if late => {
                if let Some(ty) = c.object.as_ref().and_then(owner) {
                    c.object = None;
                    c.method.owner = ty;
                    c.method.signature.instance = false;
                }
            }
            Kind::New(m, args) if late => {
                if let Some(ty) = owner(&args[0]) {
                    args.remove(0);
                    m.signature.params.remove(0);
                    m.owner = ty.clone();
                    e.ty = ty;
                }
            }
            _ => {}
        }
    });
    // The compiler made these variables only for this.
    each_block(code, &mut |b| b.retain(|s| !filled(s).is_some_and(|(v, value)| wanted.contains(&v) && type_of(value).is_some())));
}

/// `t = a; … t ? t : t | b …` is `… a || b …`, and the same for `&&`.
fn join_logic(code: &mut Vec<Stmt>, count: &dyn Fn(VarId) -> usize) {
    let mut n = 0;
    while n + 1 < code.len() {
        let found = filled(&code[n]).map(|f| f.0).filter(|v| matches!(count(*v), 3 | 4));
        let joined = found.is_some_and(|v| {
            let (before, after) = code.split_at_mut(n + 1);
            let Some((_, first)) = filled(&before[n]) else { return false };
            // Only what runs right after the first value.
            let next = match &mut after[0] {
                Stmt::While(..) | Stmt::DoWhile(..) | Stmt::For(..) => return false,
                s => s.exprs_mut().into_iter().next(),
            };
            next.is_some_and(|e| join(e, v, first, count(v) - 1))
        });
        if joined {
            code.remove(n);
            // What is before may now be next to its place.
            n = n.saturating_sub(1);
        } else {
            n += 1;
        }
    }
}

/// When the second value needs steps of its own, they are inside an `if`:
/// `t = a; if (!t) { u = b; if (!(t | u)) … }` is `if (!(a || b)) …`.
fn join_nested(code: &mut Vec<Stmt>, count: &dyn Fn(VarId) -> usize) {
    let mut n = 0;
    while n + 1 < code.len() {
        if let Some(new) = nested(&code[n], &code[n + 1], count) {
            code[n] = new;
            code.remove(n + 1);
        }
        if let Some((v, new)) = chosen(&code[n], code.get(n + 1), count) {
            let at = new.at;
            // Often only the next condition uses it.
            match code.get_mut(n + 2) {
                Some(Stmt::If(test, ..)) if count(v) == 3 && is_var(plain(test).0, v) => {
                    put(test, v, &new);
                    code.drain(n..n + 2);
                }
                _ => {
                    let place = Expr::new(Kind::Var(v), Type::Dynamic, at).boxed();
                    code[n] = Stmt::Do(Expr::new(Kind::Assign(place, new.boxed()), Type::Dynamic, at));
                    code.remove(n + 1);
                }
            }
        }
        n += 1;
    }
}

/// The same for a value: `t = a; if (t) { u = b; r = t & u; } else { r = t; }`
/// is `r = a && b`. Gives `r` and its value.
fn chosen(before: &Stmt, after: Option<&Stmt>, count: &dyn Fn(VarId) -> usize) -> Option<(VarId, Expr)> {
    let (t, a) = filled(before).filter(|f| count(f.0) == 4)?;
    let Some(Stmt::If(test, yes, no)) = after else { return None };
    let is_and = sign(test, t)?;
    let (long, short) = if yes.len() == 1 { (no, yes) } else { (yes, no) };
    // The side with the second value is the one that needs it.
    let is_and = is_and == std::ptr::eq(long, yes);
    let ([first, second], [other]) = (&long[..], &short[..]) else { return None };
    let (u, b) = filled(first).filter(|f| count(f.0) == 2)?;
    let (r, value) = filled(second)?;
    let Kind::Binary { op, left, right, .. } = &value.kind else { return None };
    if *op != (if is_and { Op::And } else { Op::Or }) || !is_var(left, t) || !is_var(right, u) || !filled(other).is_some_and(|f| f.0 == r && is_var(f.1, t)) {
        return None;
    }
    let (a, b) = (a.clone().boxed(), b.clone().boxed());
    Some((r, Expr::new(if is_and { Kind::Both(a, b) } else { Kind::Either(a, b) }, Type::Dynamic, value.at)))
}

fn nested(before: &Stmt, after: &Stmt, count: &dyn Fn(VarId) -> usize) -> Option<Stmt> {
    let (t, a) = filled(before).filter(|f| count(f.0) == 3)?;
    let Stmt::If(outer, then, other) = after else { return None };
    let [first, Stmt::If(inner, body, otherwise)] = &then[..] else { return None };
    let (u, b) = filled(first).filter(|f| count(f.0) == 2)?;
    if !other.is_empty() || !otherwise.is_empty() {
        return None;
    }
    let (both, positive) = plain(inner);
    let Kind::Binary { op, left, right, .. } = &both.kind else { return None };
    if !is_var(left, t) || !is_var(right, u) || sign(outer, t)? != positive {
        return None;
    }
    let (a, b) = (a.clone().boxed(), b.clone().boxed());
    let kind = match (op, positive) {
        (Op::Or, false) => Kind::Either(a, b),
        (Op::And, true) => Kind::Both(a, b),
        _ => return None,
    };
    let test = Expr::new(Kind::Truth(Expr::new(kind, Type::Dynamic, inner.at).boxed()), Type::Bool, inner.at);
    let test = if positive { test } else { Expr::new(Kind::Not(test.boxed()), Type::Bool, inner.at) };
    Some(Stmt::If(test, body.clone(), Vec::new()))
}

/// Looks for the operator in the part of an expression that comes first.
fn join(e: &mut Expr, v: VarId, first: &Expr, uses: usize) -> bool {
    let mut here = 0;
    e.walk(&mut |e| here += usize::from(is_var(e, v)));
    if let Some((is_or, negative, second)) = logic(e, v).filter(|_| here == uses) {
        let (a, b) = (first.clone().boxed(), second.boxed());
        let kind = if is_or { Kind::Either(a, b) } else { Kind::Both(a, b) };
        *e = match (e.ty.is_dynamic() || e.ty == Type::Object, negative) {
            (true, _) => Expr::new(kind, Type::Dynamic, e.at),
            (_, negative) => {
                let whole = Expr::new(Kind::Truth(Expr::new(kind, Type::Dynamic, e.at).boxed()), Type::Bool, e.at);
                if negative { Expr::new(Kind::Not(whole.boxed()), Type::Bool, e.at) } else { whole }
            }
        };
        return true;
    }
    for p in e.parts_mut() {
        if join(p, v, first, uses) {
            return true;
        }
        if !p.is_constant() && !matches!(p.kind, Kind::Var(_)) {
            return false;
        }
    }
    false
}

/// Whether it is `v`, `!v` or neither.
fn sign(e: &Expr, v: VarId) -> Option<bool> {
    match &e.kind {
        Kind::Truth(e) => is_var(e, v).then_some(true),
        Kind::Not(e) => sign(e, v).map(|s| !s),
        _ => None,
    }
}

/// A value without its `!`, and whether there was none.
fn plain(e: &Expr) -> (&Expr, bool) {
    match &e.kind {
        Kind::Truth(e) => (e, true),
        Kind::Not(e) => {
            let (e, s) = plain(e);
            (e, !s)
        }
        _ => (e, true),
    }
}

/// Whether an expression is `v || x` or `v && x`, whether it is the opposite,
/// and `x`.
fn logic(e: &Expr, v: VarId) -> Option<(bool, bool, Expr)> {
    let second = |e: &Expr, wanted: Op| match &e.kind {
        Kind::Binary { op, left, right, .. } if *op == wanted && is_var(left, v) => Some((**right).clone()),
        _ => None,
    };
    match &e.kind {
        Kind::Choose(three) => {
            let [test, yes, no] = &**three;
            let positive = sign(test, v)?;
            let (kept, other) = if positive { (yes, no) } else { (no, yes) };
            // `v ? v : v | x`, or `!v ? v : v & x`.
            if is_var(kept, v) { Some((true, false, second(other, Op::Or)?)) } else { is_var(other, v).then(|| second(kept, Op::And)).flatten().map(|x| (false, false, x)) }
        }
        Kind::Either(a, b) | Kind::Both(a, b) => {
            let is_either = matches!(e.kind, Kind::Either(..));
            let first = sign(a, v)?;
            let (b, positive) = plain(b);
            // `!v && !(v | x)` is `!(v || x)`.
            let is_or = is_either == first;
            (first == positive).then_some((is_or, !first, second(b, if is_or { Op::Or } else { Op::And })?))
        }
        _ => None,
    }
}

/// `t = a; u = t.b; t.b = u + c` is `a.b += c`.
fn join_changes(code: &mut Vec<Stmt>, count: &dyn Fn(VarId) -> usize) {
    let mut n = 0;
    while n < code.len() {
        n = change(code, n, count).unwrap_or(n) + 1;
    }
}

/// The same for the statement at `last`. Gives its new place.
fn change(code: &mut Vec<Stmt>, last: usize, count: &dyn Fn(VarId) -> usize) -> Option<usize> {
    if simple_change(code, last, count) {
        return Some(last - 1);
    }
    let Stmt::Do(Expr { kind: Kind::Assign(place, value), .. }) = &code[last] else { return None };
    let Kind::Property(access) = &place.kind else { return None };
    let Kind::Binary { left, .. } = &value.kind else { return None };
    let Kind::Var(old) = left.kind else { return None };
    if !access.method.owner.is_dynamic() || count(old) != 2 {
        return None;
    }
    // At most one value is computed between both.
    let read = (1..=2).filter_map(|d| last.checked_sub(d)).find(|p| filled(&code[*p]).is_some_and(|f| f.0 == old))?;
    let Kind::Property(before) = &filled(&code[read])?.1.kind else { return None };
    let mut parts = before.object.iter().chain(&before.args).zip(access.object.iter().chain(&access.args));
    if before.name != access.name || before.args.len() != access.args.len() || !parts.all(|(a, b)| same(a, b)) {
        return None;
    }
    let middle = if last - read == 2 { Some(filled(&code[last - 1])?.0) } else { None };
    if middle.is_some_and(|m| count(m) != 2) {
        return None;
    }
    // The object and the indices that the compiler kept, the last one first.
    let parts: Vec<VarId> = access.object.iter().chain(&access.args).filter_map(|e| if let Kind::Var(v) = e.kind { Some(v) } else { None }).collect();
    let mut first = read;
    let mut left_parts = &parts[..];
    while let Some((v, _)) = first.checked_sub(1).and_then(|p| filled(&code[p])) {
        let Some(at) = left_parts.iter().rposition(|p| *p == v).filter(|_| count(v) == 3) else { break };
        left_parts = &left_parts[..at];
        first -= 1;
    }
    let mut taken: Vec<Stmt> = code.drain(first..=last).collect();
    let Some(Stmt::Do(Expr { kind: Kind::Assign(mut place, value), ty, at })) = taken.pop() else { return None };
    let Kind::Binary { op, checked, right: mut added, .. } = value.kind else { return None };
    let inline = |s: Stmt, e: &mut Expr| {
        if let Some((v, value)) = filled(&s) {
            put(e, v, value);
        }
    };
    if middle.is_some() {
        inline(taken.pop()?, &mut added);
    }
    taken.pop();
    for s in taken {
        inline(s, &mut place);
    }
    code.insert(first, Stmt::Do(Expr::new(Kind::Compound { op, checked, target: place, value: added }, ty, at)));
    Some(first)
}

/// `t = a; a = t + b` is `a += b`, and `t = a.b + c; a.b = t` computes the value
/// first. Whether the statement before the one at `last` disappeared.
fn simple_change(code: &mut Vec<Stmt>, last: usize, count: &dyn Fn(VarId) -> usize) -> bool {
    let Some((v, before)) = last.checked_sub(1).and_then(|p| filled(&code[p])).filter(|f| count(f.0) == 2) else { return false };
    let Stmt::Do(Expr { kind: Kind::Assign(place, value), .. }) = &code[last] else { return false };
    let is_place = |e: &Expr| matches!(place.kind, Kind::Var(_)) && same(e, place);
    let new = match &value.kind {
        Kind::Binary { op, checked, left, right, .. } if is_var(left, v) && is_place(before) => Kind::Compound { op: *op, checked: *checked, target: place.clone(), value: right.clone() },
        Kind::Var(x) if *x == v => match (&place.kind, &before.kind) {
            (Kind::Property(p), Kind::Binary { op, checked, left, right, .. }) if p.method.owner.is_dynamic() && same(left, place) => {
                Kind::Compound { op: *op, checked: *checked, target: place.clone(), value: right.clone() }
            }
            _ => return false,
        },
        _ => return false,
    };
    let Stmt::Do(e) = &mut code[last] else { return false };
    e.kind = new;
    code.remove(last - 1);
    true
}

fn put(e: &mut Expr, v: VarId, value: &Expr) {
    if is_var(e, v) {
        // Its members are looked for later, whatever the value is.
        *e = if e.ty.is_dynamic() && !value.ty.is_dynamic() { Expr::new(Kind::Cast(value.clone().boxed()), Type::Dynamic, value.at) } else { value.clone() };
        return;
    }
    e.parts_mut().into_iter().for_each(|p| put(p, v, value));
}
