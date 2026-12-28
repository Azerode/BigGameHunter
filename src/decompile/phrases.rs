//! Statements of the source that the compiler wrote as calls to its runtime:
//! loops on the elements of a list, loops with a counter that can hold any
//! value, and what to do when an error happens.

use super::ir::*;
use super::structure::{Catch, Node};
use super::Context;
use crate::packs::Phrase;
use std::collections::HashSet;

/// The number of a `catch` that receives any error.
pub const ERRORS: usize = usize::MAX;

/// Puts the statements back in the tree of a function.
pub fn find(cx: &Context, func: &Func, nodes: &mut Vec<Node>) {
    // Most languages have none.
    let mut has = false;
    func.for_each_expr(&mut |e| has |= e.any(&mut |e| phrase(cx, e).is_some()));
    if has {
        rewrite(&Tree { cx, zeros: zeros(func) }, nodes);
    }
}

struct Tree<'a> {
    cx: &'a Context<'a>,
    /// Variables that are always zero: a register can hold it for a comparison.
    zeros: HashSet<VarId>,
}

fn zeros(func: &Func) -> HashSet<VarId> {
    let assigned = || func.blocks.iter().flat_map(|b| &b.stmts).filter_map(|s| if let Stmt::Assign(v, e, _) = s { Some((*v, e.is_const(0))) } else { None });
    let others: HashSet<VarId> = assigned().filter(|a| !a.1).map(|a| a.0).collect();
    assigned().map(|a| a.0).filter(|v| !others.contains(v) && func.vars[*v].param.is_none()).collect()
}

fn phrase(cx: &Context, e: &Expr) -> Option<Phrase> {
    let Expr::Call(c) = e else { return None };
    let Callee::Import(name) = &c.callee else { return None };
    cx.program.pack.phrase(name)
}

/// The call that a condition looks at, and whether it wants it to be true.
fn tested(e: &Expr) -> Option<(&Expr, bool)> {
    match e {
        Expr::Call(_) => Some((e, true)),
        Expr::Bin(op @ (Bin::Eq | Bin::Ne), _, x, z) if z.is_const(0) => tested(x).map(|(call, wanted)| (call, wanted == (*op == Bin::Ne))),
        Expr::Un(Un::Not, 1, x) => tested(x).map(|(call, wanted)| (call, !wanted)),
        Expr::Cast(_, _, _, x) => tested(x),
        _ => None,
    }
}

fn starts(cx: &Context, e: &Expr) -> Option<Call> {
    let Expr::Call(c) = e else { return None };
    matches!(phrase(cx, e), Some(Phrase::Each { .. } | Phrase::Count { .. })).then(|| (**c).clone())
}

fn goes_on(cx: &Context, e: &Expr) -> bool {
    phrase(cx, e) == Some(Phrase::Next)
}

fn rewrite(tree: &Tree, nodes: &mut Vec<Node>) {
    let cx = tree.cx;
    for n in nodes.iter_mut() {
        match n {
            Node::If(_, a, b, _) => {
                rewrite(tree, a);
                rewrite(tree, b);
            }
            Node::While(_, a, _) | Node::DoWhile(a, ..) | Node::For(_, _, _, a, _) | Node::Loop(a) | Node::Repeat(_, a, _) => rewrite(tree, a),
            Node::Switch(_, cases, _) => cases.iter_mut().for_each(|c| rewrite(tree, &mut c.body)),
            Node::Try(a, list) => {
                rewrite(tree, a);
                list.iter_mut().for_each(|c| rewrite(tree, &mut c.body));
            }
            _ => {}
        }
        if let Some(new) = tested_loop(cx, n).or_else(|| protected(cx, n)) {
            *n = new;
        }
    }
    let mut at = 0;
    while at < nodes.len() {
        if let Some((first, new)) = kept_loop(tree, &nodes[..=at]) {
            nodes[at] = new;
            nodes.remove(first);
            continue;
        }
        at += 1;
    }
    // The code of the label comes first, and leaves.
    let handler = nodes.iter().position(|n| match n {
        Node::If(c, a, b, _) => b.is_empty() && leaves(cx, a) && errors(cx, c) == Some(true),
        _ => false,
    });
    if let Some(at) = handler {
        let rest = nodes.split_off(at + 1);
        if let Some(Node::If(_, handler, ..)) = nodes.pop() {
            nodes.push(attempt(rest, handler));
        }
    }
}

fn leaves(cx: &Context, nodes: &[Node]) -> bool {
    super::structure::ends(nodes) || matches!(nodes.last(), Some(Node::Stmt(Stmt::Eval(e, _))) if phrase(cx, e) == Some(Phrase::Resume))
}

/// `if (Start(…)) { do { … } while (Next(…)); }`
fn tested_loop(cx: &Context, n: &mut Node) -> Option<Node> {
    let Node::If(c, yes, no, from) = n else { return None };
    // Something else can be asked first.
    let (before, c) = match c {
        Expr::Bin(Bin::LogAnd, _, a, b) => (Some((**a).clone()), &**b),
        c => (None, &*c),
    };
    let (start, true) = tested(c)? else { return None };
    let call = starts(cx, start)?;
    let (body, again, at) = match &mut yes[..] {
        [Node::DoWhile(body, again, at)] => (body, again, at),
        [Node::While(again, body, at)] if body.is_empty() => (body, again, at),
        _ => return None,
    };
    if !no.is_empty() {
        return None;
    }
    let (next, true) = tested(again)? else { return None };
    if !goes_on(cx, next) {
        return None;
    }
    let new = Node::Repeat(Box::new(call), std::mem::take(body), from.clone().with(at));
    Some(match before {
        Some(asked) => Node::If(asked, vec![new], Vec::new(), from.clone()),
        None => new,
    })
}

/// `v = Start(…); while (v != 0) { …; v = Next(…); }`. Gives the place of the
/// first statement too. The last node is the loop.
fn kept_loop(tree: &Tree, nodes: &[Node]) -> Option<(usize, Node)> {
    /// What the compiler can put in between.
    const BETWEEN: usize = 4;
    let cx = tree.cx;
    let zero = |e: &Expr| e.is_const(0) || matches!(e, Expr::Var(w) if tree.zeros.contains(w));
    let (last, before) = nodes.split_last()?;
    let (c, body, from) = match last {
        Node::While(c, body, from) => (c, body, from),
        // The loop has its own test at the end.
        Node::If(c, yes, no, from) if no.is_empty() => match &yes[..] {
            [Node::DoWhile(body, again, _)] if tested(again).is_some_and(|(e, wanted)| wanted && goes_on(cx, e)) => (c, body, from),
            _ => return None,
        },
        _ => return None,
    };
    let (c, stay) = match c {
        Expr::Bin(Bin::LogAnd, _, a, b) => (&**a, Some((**b).clone())),
        c => (c, None),
    };
    let Expr::Bin(Bin::Ne, _, x, z) = c else { return None };
    let Expr::Var(v) = **x else { return None };
    let assigned = |n: &Node| match n {
        Node::Stmt(Stmt::Assign(to, e, _)) if *to == v => Some(e.clone()),
        _ => None,
    };
    let near = before.len().saturating_sub(BETWEEN);
    let first = (near..before.len()).rev().find(|i| assigned(&before[*i]).is_some()).filter(|_| zero(z))?;
    let call = starts(cx, &assigned(&before[first])?)?;
    if mentions(&before[first + 1..], v) {
        return None;
    }
    let mut body = body.clone();
    let mut sound = true;
    if matches!(last, Node::While(..)) {
        while matches!(body.last(), Some(Node::Stmt(Stmt::Assign(w, e, _))) if e.is_const(0) && tree.zeros.contains(w)) {
            body.pop();
        }
        drop_next(cx, &mut body, v, true, &mut sound);
        if let Some(stay) = stay {
            let leaves = Expr::Bin(Bin::Eq, 4, Box::new(stay), Box::new(Expr::int(0, 4)));
            body.insert(0, Node::If(leaves, vec![Node::Break], Vec::new(), from.clone()));
        }
    } else if stay.is_some() {
        return None;
    }
    let Node::Stmt(s) = &before[first] else { return None };
    (sound && !mentions(&body, v)).then(|| (first, Node::Repeat(Box::new(call), body, from.clone().with(&s.origins()))))
}

/// Removes `v = Next(…)` from the ends of a loop, where it has to be.
fn drop_next(cx: &Context, nodes: &mut Vec<Node>, v: VarId, last: bool, sound: &mut bool) {
    let next = |n: Option<&Node>| matches!(n, Some(Node::Stmt(Stmt::Assign(to, e, _))) if *to == v && goes_on(cx, e));
    match nodes.last_mut() {
        Some(Node::Continue) => {
            nodes.pop();
            if next(nodes.last()) {
                nodes.pop();
                nodes.push(Node::Continue);
            } else {
                *sound = false;
            }
        }
        Some(Node::If(_, a, b, _)) if last => {
            drop_next(cx, a, v, true, sound);
            drop_next(cx, b, v, true, sound);
        }
        n if last => {
            if next(n.as_deref()) {
                nodes.pop();
            } else if !super::structure::ends(nodes) {
                *sound = false;
            }
        }
        _ => {}
    }
    let done = last || matches!(nodes.last(), Some(Node::Continue));
    let end = nodes.len().saturating_sub(usize::from(done));
    for n in &mut nodes[..end] {
        if let Node::If(_, a, b, _) = n {
            drop_next(cx, a, v, false, sound);
            drop_next(cx, b, v, false, sound);
        } else if super::structure::has_continue(std::slice::from_ref(n)) {
            *sound = false;
        }
    }
}

fn mentions(nodes: &[Node], v: VarId) -> bool {
    let uses = |e: &Expr| e.any(&mut |e| *e == Expr::Var(v));
    let changes = |s: &Stmt| matches!(s, Stmt::Assign(to, ..) if *to == v) || s.exprs().into_iter().any(uses);
    nodes.iter().any(|n| match n {
        Node::Stmt(s) => changes(s),
        Node::If(c, a, b, _) => uses(c) || mentions(a, v) || mentions(b, v),
        Node::While(c, a, _) | Node::DoWhile(a, c, _) => uses(c) || mentions(a, v),
        Node::For(first, c, step, a, _) => first.as_ref().is_some_and(changes) || uses(c) || changes(step) || mentions(a, v),
        Node::Loop(a) => mentions(a, v),
        Node::Repeat(c, a, _) => c.args.iter().any(uses) || mentions(a, v),
        Node::Switch(e, cases, _) => uses(e) || cases.iter().any(|c| mentions(&c.body, v)),
        Node::Try(a, list) => mentions(a, v) || list.iter().any(|c| mentions(&c.body, v)),
        Node::Return(e, _) => e.as_ref().is_some_and(uses),
        Node::Break | Node::Continue | Node::Goto(_) | Node::Label(_) | Node::Stop => false,
    })
}

/// Whether a condition is true after an error, or only without any.
fn errors(cx: &Context, c: &Expr) -> Option<bool> {
    let (call, wanted) = tested(c)?;
    (phrase(cx, call) == Some(Phrase::Errors)).then_some(wanted)
}

fn attempt(body: Vec<Node>, handler: Vec<Node>) -> Node {
    Node::Try(body, vec![Catch { number: ERRORS, var: None, body: handler }])
}

/// The runtime comes back to the call that asks for a label when an error
/// happens, as `setjmp` does.
fn protected(cx: &Context, n: &mut Node) -> Option<Node> {
    let Node::If(c, yes, no, _) = n else { return None };
    let (handler, body) = if errors(cx, c)? { (yes, no) } else { (no, yes) };
    // Without a body, what is protected comes after.
    (!body.is_empty()).then(|| attempt(std::mem::take(body), std::mem::take(handler)))
}
