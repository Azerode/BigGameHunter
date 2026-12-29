//! `if (shape is Circle circle)`: a test that also gives a name to what it
//! found. The compiler makes a conversion, then a test on its result.

use super::late::{each_block, each_expr};
use crate::dotnet::simplify::same;
use crate::dotnet::tree::*;
use crate::dotnet::Assembly;
use std::collections::HashMap;

/// `value is Type name`, with the value and the variable.
pub const IS: &str = "is";

pub fn restore(a: &Assembly, code: &mut Vec<Stmt>, vars: &[Var]) {
    let mut any = false;
    // Variables are declared first when some code jumps.
    let mut jumps = false;
    code.iter().for_each(|s| s.walk(&mut |s| jumps |= matches!(s, Stmt::Label(_))));
    lambdas(code, &mut |l| l.body.iter().for_each(|s| s.walk(&mut |s| jumps |= matches!(s, Stmt::Label(_)))));
    each_expr(code, &mut |e| any |= matches!(e.kind, Kind::As(_) | Kind::Is(..)));
    if !any || jumps {
        return;
    }
    // How many times each variable is named, and how many times it is filled.
    let (mut uses, mut sets): (HashMap<VarId, usize>, HashMap<VarId, usize>) = Default::default();
    each_expr(code, &mut |e| match &e.kind {
        Kind::Var(v) => *uses.entry(*v).or_insert(0) += 1,
        Kind::Assign(place, _) | Kind::Compound { target: place, .. } | Kind::Step { target: place, .. } | Kind::Address(place) | Kind::Given(place) => {
            if let Kind::Var(v) = place.kind {
                *sets.entry(v).or_insert(0) += 1;
            }
        }
        _ => {}
    });
    let once = |v: VarId| sets.get(&v) == Some(&1) && matches!(vars[v].origin, Origin::Local(_) | Origin::Slot) && !vars[v].captured;
    each_block(code, &mut |b| {
        let mut i = 0;
        while i < b.len() {
            if !converted(a, b, i, &once, &uses, vars) {
                unboxed(b, i, &once);
                i += 1;
            }
        }
    });
}

fn filled(s: &Stmt) -> Option<(VarId, &Expr)> {
    match s {
        Stmt::Do(Expr { kind: Kind::Assign(place, value), .. }) => if let Kind::Var(v) = place.kind { Some((v, value)) } else { None },
        _ => None,
    }
}

fn named_by(e: &Expr, v: VarId) -> usize {
    let mut n = 0;
    e.walk(&mut |e| match &e.kind {
        Kind::Var(w) if *w == v => n += 1,
        Kind::Lambda(l) => n += named(&l.body, v),
        _ => {}
    });
    n
}

fn named(code: &[Stmt], v: VarId) -> usize {
    let mut n = 0;
    code.iter().for_each(|s| {
        s.walk(&mut |s| {
            n += s.exprs().into_iter().map(|e| named_by(e, v)).sum::<usize>();
            if let Stmt::Local(l) = s {
                n += named(&l.body, v);
            }
        })
    });
    n
}

/// The first test of a condition, and the answer to it that the others need:
/// `a` and yes in `a && b`, `a` and no in `!a || b`.
fn first(e: &mut Expr) -> (&mut Expr, bool) {
    match &mut e.kind {
        Kind::Both(..) => {
            let Kind::Both(a, _) = &mut e.kind else { unreachable!() };
            first(a)
        }
        Kind::Either(..) => {
            let Kind::Either(a, _) = &mut e.kind else { unreachable!() };
            first(a)
        }
        Kind::Not(_) => {
            let Kind::Not(a) = &mut e.kind else { unreachable!() };
            let (e, yes) = first(a);
            (e, !yes)
        }
        _ => (e, true),
    }
}

/// Whether the answers to the first test go together with those of the whole
/// condition: with `true`, a true condition says that the test was `yes`.
fn agrees(e: &Expr, yes: bool) -> bool {
    match &e.kind {
        Kind::Both(a, _) => yes && agrees(a, true),
        Kind::Either(a, _) => !yes && agrees(a, false),
        Kind::Not(a) => agrees(a, !yes),
        _ => true,
    }
}

/// Whether a test says that a variable has a value, or that it has none.
fn tested(e: &Expr, v: VarId) -> Option<bool> {
    let is = |e: &Expr| e.kind == Kind::Var(v);
    match &e.kind {
        Kind::Truth(e) if is(e) => Some(true),
        Kind::Compare { test: Test::Ne, left, right, .. } if is(left) && right.kind == Kind::Null => Some(true),
        Kind::Compare { test: Test::Eq, left, right, .. } if is(left) && right.kind == Kind::Null => Some(false),
        _ => None,
    }
}

fn pattern(value: Expr, v: VarId, vars: &[Var], at: u32) -> Expr {
    let ty = vars[v].ty.clone();
    let name = Expr::new(Kind::Given(Expr::new(Kind::Var(v), ty.clone(), at).boxed()), ty, at);
    Expr::new(Kind::Helper(IS, vec![value, name]), crate::dotnet::signature::Type::Bool, at)
}

/// `x = value as T; if (x != null) …` is `if (value is T x) …`, when nothing
/// uses `x` where it would be null.
fn converted(a: &Assembly, b: &mut Vec<Stmt>, i: usize, once: &dyn Fn(VarId) -> bool, uses: &HashMap<VarId, usize>, vars: &[Var]) -> bool {
    let Some((v, Expr { kind: Kind::As(value), ty, .. })) = b.get(i).and_then(filled) else { return false };
    if !once(v) || *ty != vars[v].ty || a.is_value(ty) != Some(false) {
        return false;
    }
    let value = (**value).clone();
    let after = b.get(i + 2..).map_or(0, |rest| named(rest, v));
    let Some(next) = b.get_mut(i + 1) else { return false };
    let mut c = match next {
        Stmt::If(c, ..) => c.clone(),
        Stmt::Return(Some(c), _) => c.clone(),
        _ => return false,
    };
    let (test, yes) = first(&mut c);
    let Some(has) = tested(test, v) else { return false };
    // The answer of the whole condition when there is a value.
    let whole = yes == has;
    let at = test.at;
    let new = pattern(value, v, vars, at);
    *test = if has { new } else { not(new) };
    let others = named_by(&c, v) - 1;
    let fits = match next {
        Stmt::If(old, yes, no) => {
            let (with, without) = if whole { (yes, no) } else { (no, yes) };
            let reaches = !ends(without) && after > 0;
            agrees(old, whole) && named(without, v) == 0 && !reaches && others + named(with, v) + after > 0
        }
        // The parts of the condition only run with a value.
        _ => agrees_alone(&c) && others > 0 && whole,
    };
    // Something else, such as another function, uses it too.
    if !fits || uses.get(&v).is_none_or(|n| *n < 2) {
        return false;
    }
    match next {
        Stmt::If(old, ..) | Stmt::Return(Some(old), _) => *old = c,
        _ => unreachable!(),
    }
    b.remove(i);
    true
}

/// `test && others`, where all the others need the test.
fn agrees_alone(e: &Expr) -> bool {
    match &e.kind {
        Kind::Both(a, _) => agrees_alone(a),
        Kind::Helper(IS, _) => true,
        _ => false,
    }
}

/// `if (value is int) { n = (int)value; … }` is `if (value is int n) { … }`.
fn unboxed(b: &mut Vec<Stmt>, i: usize, once: &dyn Fn(VarId) -> bool) {
    fn taken(s: Option<&Stmt>, value: &Expr, ty: &crate::dotnet::signature::Type) -> Option<VarId> {
        let (v, e) = filled(s?)?;
        let inner = match &e.kind {
            Kind::Cast(x) => x,
            Kind::Deref(x) => if let Kind::Cast(x) = &x.kind { x } else { return None },
            _ => return None,
        };
        (e.ty == *ty && same(inner, value)).then_some(v)
    }
    let Some(Stmt::If(c, yes, _)) = b.get(i) else { return };
    let mut c = c.clone();
    let left = ends(yes);
    let (test, answer) = first(&mut c);
    let Kind::Is(value, ty) = &test.kind else { return };
    if !matches!(value.kind, Kind::Var(_)) {
        return;
    }
    // In the part that runs with a value.
    let v = if answer { taken(yes.first(), value, ty) } else if left { taken(b.get(i + 1), value, ty) } else { None };
    let Some(v) = v.filter(|v| once(*v)) else { return };
    let Some(Stmt::If(old, yes, _)) = b.get(i) else { return };
    if !agrees(old, answer) {
        return;
    }
    let (Some((_, e)), at) = (if answer { filled(&yes[0]) } else { filled(&b[i + 1]) }, test.at) else { return };
    // The variable can have a wider type than what was tested.
    let ty = e.ty.clone();
    let name = Expr::new(Kind::Given(Expr::new(Kind::Var(v), ty.clone(), at).boxed()), ty, at);
    *test = Expr::new(Kind::Helper(IS, vec![(**value).clone(), name]), crate::dotnet::signature::Type::Bool, at);
    if !answer {
        b.remove(i + 1);
    }
    let Stmt::If(old, yes, _) = &mut b[i] else { return };
    *old = c;
    if answer {
        yes.remove(0);
    }
}
