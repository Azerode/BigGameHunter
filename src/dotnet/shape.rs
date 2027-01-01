//! Gives loops and conditions the form in which people write them.

use super::simplify::uses_var;
use super::tree::*;
use std::collections::BTreeSet;

/// Marks the label of the start of a `try`, seen from the inside.
pub const INNER: u32 = 1 << 30;

pub fn shape(code: &mut Vec<Stmt>) {
    code.iter_mut().for_each(inner_labels);
    drop_labels(code);
    list(code);
    super::jumps::remove(code);
    list(code);
    last_return(code);
    drop_labels(code);
}

/// A `return` without value at the end says nothing.
fn last_return(code: &mut Vec<Stmt>) {
    while matches!(code.last(), Some(Stmt::Return(None, _))) {
        code.pop();
    }
    if let Some(Stmt::Try { body, catches, .. }) = code.last_mut() {
        last_return(body);
        catches.iter_mut().for_each(|c| last_return(&mut c.body));
    }
}

/// The start of a `try` is also that of its first block. Jumps from the inside
/// go to the second one.
fn inner_labels(s: &mut Stmt) {
    if let Stmt::Try { body, .. } = s {
        if let Some(Stmt::Label(t)) = body.first() {
            let t = *t;
            body.iter_mut().for_each(|s| relabel(s, t));
        }
    }
    s.blocks_mut().into_iter().flatten().for_each(inner_labels);
}

fn relabel(s: &mut Stmt, t: u32) {
    match s {
        Stmt::Label(l) | Stmt::Goto(l) if *l == t => *l = t | INNER,
        s => s.blocks_mut().into_iter().flatten().for_each(|s| relabel(s, t)),
    }
}

/// Removes the labels that no jump uses.
fn drop_labels(code: &mut Vec<Stmt>) {
    let mut used = BTreeSet::new();
    code.iter().for_each(|s| {
        s.walk(&mut |s| {
            if let Stmt::Goto(t) = s {
                used.insert(*t);
            }
        })
    });
    fn clear(code: &mut Vec<Stmt>, used: &BTreeSet<u32>) {
        code.retain(|s| !matches!(s, Stmt::Label(t) if !used.contains(t)));
        code.iter_mut().flat_map(Stmt::blocks_mut).for_each(|b| clear(b, used));
    }
    clear(code, &used);
}

/// Shapes the statements of a list, from the inside.
fn list(code: &mut Vec<Stmt>) {
    code.iter_mut().flat_map(Stmt::blocks_mut).for_each(list);
    let mut out: Vec<Stmt> = Vec::with_capacity(code.len());
    for s in std::mem::take(code) {
        match s {
            Stmt::If(c, yes, no) => conditional(c, yes, no, &mut out),
            Stmt::Loop(body) => {
                let s = looped(body);
                let s = counted(&mut out, s);
                out.push(s);
            }
            Stmt::Try { body, catches, finally, fault } => out.push(joined(body, catches, finally, fault)),
            s => out.push(s),
        }
    }
    *code = out;
}

/// Without `else` when the first part never continues after the `if`.
fn conditional(c: Expr, yes: Vec<Stmt>, no: Vec<Stmt>, out: &mut Vec<Stmt>) {
    let long = |code: &[Stmt]| code.len() > 1 || code.iter().any(|s| !s.blocks().is_empty());
    match () {
        _ if no.is_empty() => out.push(Stmt::If(c, yes, no)),
        _ if yes.is_empty() => out.push(Stmt::If(not(c), no, yes)),
        // The short part first, when the other one ends too.
        _ if ends(&no) && ends(&yes) && long(&yes) && !long(&no) => {
            out.push(Stmt::If(not(c), no, Vec::new()));
            out.extend(yes);
        }
        _ if ends(&yes) => {
            out.push(Stmt::If(c, yes, Vec::new()));
            out.extend(no);
        }
        _ if ends(&no) && !long(&no) => {
            out.push(Stmt::If(not(c), no, Vec::new()));
            out.extend(yes);
        }
        _ => out.push(Stmt::If(c, yes, no)),
    }
}

/// `try` inside `try` with only a `finally` is one statement.
fn joined(mut body: Vec<Stmt>, mut catches: Vec<Catch>, finally: Option<Vec<Stmt>>, fault: Option<Vec<Stmt>>) -> Stmt {
    if finally.is_some() && catches.is_empty() {
        if let [Stmt::Try { finally: None, fault: None, .. }] = &body[..] {
            let Some(Stmt::Try { body: inner, catches: answers, .. }) = body.pop() else { unreachable!() };
            (body, catches) = (inner, answers);
        }
    }
    Stmt::Try { body, catches, finally, fault }
}

/// Whether a `continue` starts this loop again.
pub(super) fn continues(body: &[Stmt]) -> bool {
    body.iter().any(|s| match s {
        Stmt::Continue => true,
        Stmt::If(..) | Stmt::Try { .. } | Stmt::Switch(..) | Stmt::Fixed(..) => s.blocks().into_iter().any(|b| continues(b)),
        _ => false,
    })
}

fn looped(mut body: Vec<Stmt>) -> Stmt {
    if matches!(body.last(), Some(Stmt::Continue)) {
        body.pop();
    }
    // `while (true) { if (c) break; ... }`
    if let Some(Stmt::If(_, yes, no)) = body.first() {
        if matches!(yes[..], [Stmt::Break]) && no.is_empty() {
            let Stmt::If(c, ..) = body.remove(0) else { unreachable!() };
            return Stmt::While(not(c), body);
        }
    }
    // The same at the end, unless a `continue` would skip the condition.
    match body.last() {
        Some(Stmt::If(_, yes, no)) if matches!(yes[..], [Stmt::Break]) && no.is_empty() && !continues(&body) => {
            let Some(Stmt::If(c, ..)) = body.pop() else { unreachable!() };
            until(body, not(c))
        }
        // `if (c) continue; break;`
        Some(Stmt::Break) if matches!(body.iter().rev().nth(1), Some(Stmt::If(_, yes, no)) if matches!(yes[..], [Stmt::Continue]) && no.is_empty()) => {
            let count = body.len();
            if continues(&body[..count - 2]) {
                return Stmt::Loop(body);
            }
            body.pop();
            let Some(Stmt::If(c, ..)) = body.pop() else { unreachable!() };
            until(body, c)
        }
        _ => Stmt::Loop(body),
    }
}

/// A loop with its condition at the end. Jumps to the condition continue it.
fn until(mut body: Vec<Stmt>, c: Expr) -> Stmt {
    if let Some(Stmt::Label(t)) = body.last() {
        let t = *t;
        replace(&mut body, t);
    }
    Stmt::DoWhile(body, c)
}

/// Jumps to the end of a loop become `continue`.
fn replace(code: &mut [Stmt], t: u32) {
    for s in code {
        match s {
            Stmt::Goto(to) if *to == t => *s = Stmt::Continue,
            Stmt::If(..) | Stmt::Try { .. } | Stmt::Switch(..) | Stmt::Fixed(..) => s.blocks_mut().into_iter().for_each(|b| replace(b, t)),
            _ => {}
        }
    }
}

/// The variable that a statement changes.
fn changed(s: Option<&Stmt>) -> Option<VarId> {
    let Some(Stmt::Do(e)) = s else { return None };
    match &e.kind {
        Kind::Assign(place, _) | Kind::Compound { target: place, .. } | Kind::Step { target: place, .. } => if let Kind::Var(v) = place.kind { Some(v) } else { None },
        _ => None,
    }
}

/// `i = 0; while (i < n) { ...; i++; }` is a `for`.
fn counted(before: &mut Vec<Stmt>, s: Stmt) -> Stmt {
    let Stmt::While(c, mut body) = s else { return s };
    let starts = |v: VarId| matches!(before.last(), Some(Stmt::Do(Expr { kind: Kind::Assign(place, _), .. })) if place.kind == Kind::Var(v));
    let step = changed(body.last()).filter(|v| starts(*v) && uses_var(&c, *v) && body.len() > 1 && !continues(&body));
    // A step that depends on something else than the variable is part of the work.
    let simple = matches!(body.last(), Some(Stmt::Do(Expr { kind: Kind::Step { .. } | Kind::Compound { .. }, .. })));
    if step.is_none() || !simple {
        return Stmt::While(c, body);
    }
    let Some(Stmt::Do(step)) = body.pop() else { unreachable!() };
    let Some(Stmt::Do(start)) = before.pop() else { unreachable!() };
    if let Some(Stmt::Label(t)) = body.last() {
        let t = *t;
        replace(&mut body, t);
    }
    Stmt::For(vec![start], Some(c), vec![step], body)
}
