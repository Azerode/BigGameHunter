//! Puts the calls that can throw in `try`, once the variables are final.
//!
//! Before this step, each call has its own ways out, so that the values which a
//! `catch` reads are the right ones. After it, a `try` is a block with two kinds
//! of ways: the code that it protects, and each `catch`.

use super::graph::{remove_unreachable, Dominators};
use super::ir::*;
use super::Context;
use crate::classes::Kind;
use crate::exceptions::Step;
use std::collections::HashMap;
use std::collections::{BTreeMap, BTreeSet};

/// The `catch` that go together, and the calls that they protect.
struct Group {
    catches: Vec<BlockId>,
    calls: BTreeSet<BlockId>,
}

pub fn find(cx: &Context, func: &mut Func) {
    if func.caught.is_empty() {
        return;
    }
    leave_directly(func);
    let mut groups = groups(func);
    // Those outside come first.
    groups.sort_by_key(|g| std::cmp::Reverse(g.calls.len()));
    for i in 0..groups.len() {
        let after = place(cx, func, &groups[i]);
        // The code of a block that was cut is now in another one.
        if let Some((old, new)) = after {
            for g in &mut groups[i + 1..] {
                if g.calls.remove(&old) {
                    g.calls.insert(new);
                }
            }
        }
    }
    for b in &mut func.blocks {
        if let Term::Try(next, _) = b.term {
            b.term = Term::Jump(next);
        }
    }
    remove_unreachable(func);
}

/// For the statement at the start of a `catch`: its number, and the variable
/// that has what was caught.
pub fn received(s: &Stmt) -> Option<(usize, Option<VarId>)> {
    let (var, e) = match s {
        Stmt::Assign(v, e, _) => (Some(*v), e),
        Stmt::Eval(e, _) => (None, e),
        _ => return None,
    };
    match e {
        Expr::Call(c) => if let Callee::Caught(n) = c.callee { Some((n, var)) } else { None },
        _ => None,
    }
}

fn starts_catch(block: &Block) -> bool {
    block.stmts.iter().any(|s| received(s).is_some())
}

/// The last statement that calls something, which is the one that can throw.
fn throwing(block: &Block) -> usize {
    block.stmts.iter().rposition(|s| s.exprs().iter().any(|e| e.has_call())).unwrap_or(block.stmts.len())
}

/// Makes each way out lead directly to its `catch`. What changed on the way is
/// said before the call.
fn leave_directly(func: &mut Func) {
    let live = super::graph::live_in(func);
    let calls: Vec<BlockId> = (0..func.blocks.len()).filter(|b| matches!(func.blocks[*b].term, Term::Try(..))).collect();
    // What follows a call only happens when it returns.
    for &b in &calls {
        let at = throwing(&func.blocks[b]) + 1;
        if at < func.blocks[b].stmts.len() {
            let stmts = func.blocks[b].stmts.split_off(at);
            let new = func.blocks.len();
            let addr = func.blocks[b].addr;
            let Term::Try(next, _) = &mut func.blocks[b].term else { continue };
            let next = std::mem::replace(next, new);
            func.blocks.push(Block { addr, phis: Vec::new(), stmts, term: Term::Jump(next), from: Origins::default() });
        }
    }
    // For each `catch`, the calls that lead to it with what they change.
    let mut ways: BTreeMap<BlockId, Vec<(BlockId, usize, BTreeMap<VarId, (Expr, Origins)>)>> = BTreeMap::new();
    for &b in &calls {
        let Term::Try(_, exits) = func.blocks[b].term.clone() else { continue };
        for (i, mut at) in exits.into_iter().enumerate() {
            let mut changes: BTreeMap<VarId, (Expr, Origins)> = BTreeMap::new();
            for _ in 0..func.blocks.len() {
                if starts_catch(&func.blocks[at]) {
                    break;
                }
                for s in &func.blocks[at].stmts {
                    let Stmt::Assign(v, e, from) = s else { continue };
                    let mut e = e.clone();
                    e.visit_mut(&mut |e| {
                        if let Expr::Var(v) = e {
                            if let Some((known, _)) = changes.get(v) {
                                *e = known.clone();
                            }
                        }
                    });
                    changes.insert(*v, (e, from.clone()));
                }
                let Term::Jump(next) = func.blocks[at].term else { break };
                at = next;
            }
            ways.entry(at).or_default().push((b, i, changes));
        }
    }
    let mut before: BTreeMap<BlockId, Vec<Stmt>> = BTreeMap::new();
    for (catch, list) in ways {
        let changed: BTreeSet<VarId> = list.iter().flat_map(|w| w.2.keys().copied()).collect();
        for v in changed {
            let clashes = |b: BlockId| {
                let Term::Try(next, _) = func.blocks[b].term else { return true };
                let uses = |e: &Expr| e.any(&mut |e| *e == Expr::Var(v));
                let last = func.blocks[b].stmts.last();
                live.get(next).is_none_or(|l| l.get(v)) || last.is_some_and(|s| s.exprs().into_iter().any(uses) || matches!(s, Stmt::Assign(w, ..) if *w == v)) || func.blocks[b].term.targets().len() > 2
            };
            let mut name = v;
            if list.iter().any(|w| clashes(w.0)) {
                name = func.new_var(func.vars[v].size, Origin::Temp);
                func.vars[name].float = func.vars[v].float;
                let at = func.blocks[catch].stmts.iter().position(|s| received(s).is_some()).map_or(0, |i| i + 1);
                func.blocks[catch].stmts.insert(at, Stmt::Assign(v, Expr::Var(name), Origins::default()));
            }
            for (b, _, changes) in &list {
                let (value, from) = changes.get(&v).cloned().unwrap_or((Expr::Var(v), Origins::default()));
                if value != Expr::Var(name) && !matches!(value, Expr::Unknown(..)) {
                    before.entry(*b).or_default().push(Stmt::Assign(name, value, from));
                }
            }
        }
        for (b, i, _) in list {
            if let Term::Try(_, exits) = &mut func.blocks[b].term {
                exits[i] = catch;
            }
        }
    }
    for (b, stmts) in before {
        let at = throwing(&func.blocks[b]);
        // Each one is read before any of them changes.
        func.blocks[b].stmts.splice(at..at, stmts);
    }
    remove_unreachable(func);
}

/// The `catch` that always come together belong to the same `try`.
fn groups(func: &Func) -> Vec<Group> {
    let mut calls: BTreeMap<BlockId, BTreeSet<BlockId>> = BTreeMap::new();
    // How far each one is in the lists: those of the inner `try` come first.
    let mut rank: BTreeMap<BlockId, usize> = BTreeMap::new();
    for (b, block) in func.blocks.iter().enumerate() {
        let Term::Try(_, exits) = &block.term else { continue };
        for (i, e) in exits.iter().enumerate() {
            calls.entry(*e).or_default().insert(b);
            let r = rank.entry(*e).or_default();
            *r = (*r).max(i);
        }
    }
    let mut out: Vec<Group> = Vec::new();
    let mut order: Vec<BlockId> = calls.keys().copied().collect();
    order.sort_by_key(|c| (rank[c], *c));
    for c in order {
        let own = &calls[&c];
        match out.iter_mut().find(|g| g.calls == *own) {
            Some(g) => g.catches.push(c),
            None => out.push(Group { catches: vec![c], calls: own.clone() }),
        }
    }
    out
}

/// Blocks that some blocks lead to, without going through others.
fn reached(func: &Func, from: &[BlockId], stop: &BTreeSet<BlockId>) -> BTreeSet<BlockId> {
    let mut out = BTreeSet::new();
    let mut queue: Vec<BlockId> = from.to_vec();
    while let Some(b) = queue.pop() {
        if !stop.contains(&b) && out.insert(b) {
            queue.extend(func.blocks[b].term.targets());
        }
    }
    out
}

/// Whether a block calls something that can throw, outside of any group.
fn calls_more(cx: &Context, block: &Block) -> bool {
    let pack = cx.program.pack;
    block.stmts.iter().any(|s| {
        s.exprs().into_iter().any(|e| {
            e.any(&mut |e| match e {
                Expr::Call(c) => match &c.callee {
                    Callee::Address(a) => cx.program.functions.get(a).is_none_or(|f| f.forwards.as_ref().is_none_or(|n| pack.system_header(n, &cx.program.image).is_none())),
                    Callee::Import(n) => !n.starts_with("bgh_") && pack.system_header(n, &cx.program.image).is_none(),
                    Callee::Pointer(_) => true,
                    _ => false,
                },
                _ => false,
            })
        })
    })
}

/// Starts a `try` before the first call of a group. When this cuts a block,
/// returns it with the one that has its call now.
fn place(cx: &Context, func: &mut Func, group: &Group) -> Option<(BlockId, BlockId)> {
    let dom = Dominators::new(func);
    // Nothing leads to some calls any more.
    let alive = reached(func, &[0], &BTreeSet::new());
    let calls: Vec<BlockId> = group.calls.intersection(&alive).copied().collect();
    let start = calls.iter().fold(*calls.first()?, |mut a, &b| {
        while !dom.dominates(a, b) {
            a = dom.idom[a];
        }
        a
    });
    let nothing = BTreeSet::new();
    let from_catches = reached(func, &group.catches, &nothing);
    let preds = func.predecessors();
    let mut whole_loop = None;
    // A loop that a `catch` does not go back to is inside the `try`.
    for h in (0..func.blocks.len()).filter(|&h| dom.dominates(h, start)) {
        let latches: Vec<BlockId> = preds[h].iter().copied().filter(|p| dom.dominates(h, *p)).collect();
        if latches.is_empty() || from_catches.contains(&h) {
            continue;
        }
        let mut body = BTreeSet::from([h]);
        let mut queue = latches;
        while let Some(b) = queue.pop() {
            if body.insert(b) {
                queue.extend(&preds[b]);
            }
        }
        let others = body.iter().any(|b| !group.calls.contains(b) && calls_more(cx, &func.blocks[*b]));
        let largest = whole_loop.is_none_or(|w| dom.dominates(h, w));
        if body.contains(&start) && !others && largest {
            whole_loop = Some(h);
        }
    }
    let mut moved = None;
    let (head, addr) = (func.blocks.len(), func.blocks[start].addr);
    func.blocks.push(Block { addr, phis: Vec::new(), stmts: Vec::new(), term: Term::Stop, from: Origins::default() });
    let own = group.calls.contains(&start);
    let body = if let Some(h) = whole_loop {
        for p in preds[h].iter().filter(|p| !dom.dominates(h, **p)) {
            func.blocks[*p].term.targets_mut().into_iter().filter(|t| **t == h).for_each(|t| *t = head);
        }
        h
    } else if let (Term::Try(next, _), false) = (&mut func.blocks[start].term, own) {
        std::mem::replace(next, head)
    } else {
        // The rest of the block goes into a new one.
        let tail = func.blocks.len();
        let block = &mut func.blocks[start];
        let at = if own { throwing(block) } else { block.stmts.len() };
        let stmts = block.stmts.split_off(at);
        let term = std::mem::replace(&mut block.term, Term::Jump(head));
        let from = std::mem::take(&mut block.from);
        func.blocks.push(Block { addr, phis: Vec::new(), stmts, term, from });
        moved = Some((start, tail));
        tail
    };
    let calls: BTreeSet<BlockId> = group.calls.iter().map(|b| moved.filter(|m| m.0 == *b).map_or(*b, |m| m.1)).collect();
    for b in &calls {
        if let Term::Try(_, exits) = &mut func.blocks[*b].term {
            exits.retain(|e| !group.catches.contains(e));
        }
    }
    let after = end(func, body, &calls, &from_catches).filter(|e| !dominates_now(func, *e, head, &group.catches, body));
    func.blocks[head].term = Term::Covered { body, caught: group.catches.clone(), after };
    moved
}

/// Whether every way to a block goes through another one.
fn dominates_now(func: &mut Func, a: BlockId, b: BlockId, catches: &[BlockId], body: BlockId) -> bool {
    let old = std::mem::replace(&mut func.blocks[b].term, Term::Covered { body, caught: catches.to_vec(), after: None });
    let out = !reached(func, &[0], &BTreeSet::from([a])).contains(&b);
    func.blocks[b].term = old;
    out
}

/// Where the code goes on after the last call.
fn end(func: &Func, body: BlockId, calls: &BTreeSet<BlockId>, from_catches: &BTreeSet<BlockId>) -> Option<BlockId> {
    let inside = reached(func, &[body], &BTreeSet::new());
    let preds = func.predecessors();
    let mut leads: BTreeSet<BlockId> = BTreeSet::new();
    let mut queue: Vec<BlockId> = calls.iter().copied().collect();
    while let Some(b) = queue.pop() {
        if inside.contains(&b) && leads.insert(b) {
            queue.extend(&preds[b]);
        }
    }
    let mut exits: Vec<BlockId> = Vec::new();
    for b in &leads {
        let normal = match &func.blocks[*b].term {
            Term::Try(next, _) => vec![*next],
            t => t.targets(),
        };
        exits.extend(normal.into_iter().filter(|t| !leads.contains(t)));
    }
    exits.sort_unstable();
    exits.dedup();
    exits.retain(|e| !matches!(func.blocks[*e], Block { term: Term::Stop, ref stmts, .. } if stmts.is_empty()));
    match exits[..] {
        [one] => Some(one),
        _ => exits.iter().copied().find(|e| from_catches.contains(e)),
    }
}

/// The name that the program gives to the function of a call.
pub fn called(cx: &Context, e: &Expr) -> Option<String> {
    let Expr::Call(c) = e else { return None };
    match &c.callee {
        Callee::Import(n) => Some(n.clone()),
        Callee::Address(a) => {
            let f = cx.program.functions.get(a)?;
            Some(f.forwards.clone().or_else(|| cx.program.raw_name(*a).map(str::to_string)).unwrap_or_else(|| f.name.clone()))
        }
        _ => None,
    }
}

/// The class whose constructor a call reaches.
pub fn maker(cx: &Context, e: &Expr) -> Option<String> {
    let known = called(cx, e).and_then(|n| cx.program.pack.made_by(&n));
    let Expr::Call(c) = e else { return None };
    let Callee::Address(a) = c.callee else { return known };
    let method = cx.program.classes.methods.get(&a).filter(|m| m.kind == Kind::Constructor);
    known.or_else(|| Some(crate::model::identifier(&cx.program.classes.list[method?.class].short)))
}

fn step(cx: &Context, e: &Expr) -> Option<Step> {
    called(cx, e).and_then(|n| cx.program.pack.step(&n))
}

/// Virtual calls on a caught object of the library, whose tables are not in the
/// program. Runs in SSA form.
pub fn known_methods(cx: &Context, func: &mut Func) {
    if func.caught.is_empty() {
        return;
    }
    let mut values: HashMap<VarId, Expr> = HashMap::new();
    for s in func.blocks.iter().flat_map(|b| &b.stmts) {
        if let Stmt::Assign(v, e, _) = s {
            values.insert(*v, e.clone());
        }
    }
    let value = |e: &Expr| {
        let mut e = e.clone();
        while let Expr::Var(v) = e {
            let Some(next) = values.get(&v) else { break };
            e = next.clone();
        }
        e
    };
    // The type of the object, and the position in its table.
    let caught = |pointer: &Expr| {
        let Expr::Load { addr, .. } = value(pointer) else { return None };
        let (table, at) = match value(&addr) {
            Expr::Bin(Bin::Add, _, table, at) => (value(&table), at.as_const()?),
            table => (table, 0),
        };
        let Expr::Load { addr: object, .. } = table else { return None };
        let Expr::Call(c) = value(&object) else { return None };
        let Callee::Caught(n) = c.callee else { return None };
        Some((func.caught.get(n)?.clone()?, at / u64::from(func.word)))
    };
    let mut found = HashMap::new();
    for e in func.blocks.iter().flat_map(|b| &b.stmts).flat_map(|s| s.exprs()) {
        e.visit(&mut |e| {
            let Expr::Call(c) = e else { return };
            let Callee::Pointer(p) = &c.callee else { return };
            if let Some(name) = caught(p).and_then(|(what, position)| cx.program.pack.method_of(&what, position, &cx.program.image)) {
                found.insert(c.site, name);
            }
        });
    }
    func.for_each_expr_mut(&mut |e| {
        e.visit_mut(&mut |e| {
            let Expr::Call(c) = e else { return };
            if let Some(name) = found.get(&c.site).filter(|_| matches!(c.callee, Callee::Pointer(_))) {
                let known = cx.library(name);
                c.callee = Callee::Import(name.clone());
                c.args.truncate(known.map_or(1, |s| s.params.len()));
            }
        })
    });
}

/// Compilers write one call for several `throw`. Each one gets its own again.
/// Runs in SSA form.
pub fn separate_throws(cx: &Context, func: &mut Func) {
    for b in 0..func.blocks.len() {
        let block = &func.blocks[b];
        let [stmt @ Stmt::Eval(e, _)] = &block.stmts[..] else { continue };
        if step(cx, e) != Some(Step::Throw) || !block.term.targets().is_empty() || block.phis.is_empty() {
            continue;
        }
        let (stmt, phis, term) = (stmt.clone(), block.phis.clone(), block.term.clone());
        let preds = func.predecessors()[b].clone();
        if !preds.iter().all(|p| matches!(func.blocks[*p].term, Term::Jump(_))) {
            continue;
        }
        for p in preds {
            let mut own = stmt.clone();
            for e in own.exprs_mut() {
                e.visit_mut(&mut |e| {
                    let Expr::Var(v) = e else { return };
                    let value = phis.iter().find(|phi| phi.var == *v).and_then(|phi| phi.args.iter().find(|a| a.0 == p));
                    if let Some((_, value)) = value {
                        *e = value.clone();
                    }
                });
            }
            func.blocks[p].stmts.push(own);
            func.blocks[p].term = term.clone();
        }
        func.blocks[b].stmts.clear();
        func.blocks[b].phis.clear();
    }
    super::graph::remove_unreachable(func);
}

/// Writes what is thrown in place of the calls that prepare it.
pub fn throws(cx: &Context, func: &mut Func) {
    let (pack, image) = (cx.program.pack, &cx.program.image);
    let step = |e: &Expr| step(cx, e);
    let is_table = |a: u64| cx.program.classes.list.iter().any(|c| c.tables.iter().any(|t| t.address == a));
    // The name of the constructor is the one of the structure.
    let class = |what: &str| Some(cx.caught(what)?.declare("").strip_prefix("struct ")?.strip_suffix('*')?.trim().to_string());
    let counts = func.use_counts();
    let mut definitions = vec![0; func.vars.len()];
    let mut constants = HashMap::new();
    for s in func.blocks.iter().flat_map(|b| &b.stmts) {
        let Stmt::Assign(v, e, _) = s else { continue };
        definitions[*v] += 1;
        if matches!(e, Expr::Addr(_)) || matches!(e, Expr::Load { addr, .. } if matches!(**addr, Expr::Addr(_))) {
            constants.insert(*v, e.clone());
        }
    }
    for b in &mut func.blocks {
        let Some(at) = b.stmts.iter().position(|s| s.exprs().into_iter().any(|e| matches!(step(e), Some(Step::Throw | Step::Again)))) else { continue };
        let (Stmt::Eval(Expr::Call(call), from) | Stmt::Assign(_, Expr::Call(call), from)) = b.stmts[at].clone() else { continue };
        let throw = |what, maker, args, from: Origins| {
            let callee = Callee::Throw { what, maker };
            Stmt::Eval(Expr::Call(Box::new(Call { site: call.site, callee, args, types: Vec::new(), guessed_from: 0, size: 4, float: false, result: None })), from)
        };
        // Some compilers throw nothing to throw again.
        let nothing = |e: &Expr| e.as_const() == Some(0);
        if step(&Expr::Call(call.clone())) == Some(Step::Again) || call.args.len() == 2 && call.args.iter().all(nothing) {
            b.stmts[at] = throw(None, None, Vec::new(), from);
            continue;
        }
        let description = match call.args.get(1) {
            // Read long before.
            Some(Expr::Var(v)) => constants.get(v).filter(|_| definitions[*v] == 1),
            description => description,
        };
        let what = match description {
            Some(Expr::Addr(a)) => pack.thrown(image, a & !crate::model::IMPORTED),
            Some(Expr::Load { addr, .. }) => match **addr {
                Expr::Addr(a) => pack.thrown(image, a).or_else(|| pack.thrown(image, image.read_uint(a, func.word.into())?)),
                _ => None,
            },
            _ => None,
        };
        let Some(what) = what else { continue };
        let object = call.args[0].clone();
        // What fills the object, just before.
        let made = at.checked_sub(1).filter(|i| match &b.stmts[*i] {
            Stmt::Eval(e @ Expr::Call(c), _) | Stmt::Assign(_, e @ Expr::Call(c), _) => {
                c.args.first() == Some(&object) && maker(cx, e).is_some()
            }
            Stmt::Store { addr, value, .. } => *addr == object && !value.has_call(),
            _ => false,
        });
        let memory = |i: usize, uses| i.checked_sub(1).filter(|i| matches!((&b.stmts[*i], &object), (Stmt::Assign(v, e, _), Expr::Var(o)) if v == o && step(e) == Some(Step::Prepare) && counts[*v] == uses));
        let (prepared, unused) = (|i| memory(i, 2), |i| memory(i, 1));
        let alone = |i: usize| matches!(object, Expr::Stack(_)).then_some(i);
        if let Some((i, first)) = made.and_then(|i| Some((i, prepared(i).or_else(|| alone(i))?))) {
            let from = b.stmts[first..at].iter().fold(from, |o, s| o.with(&s.origins()));
            let new = match &b.stmts[i] {
                // Nothing but its table.
                Stmt::Store { value: Expr::Addr(a), .. } if is_table(*a) => throw(Some(what.clone()), class(&what), Vec::new(), from),
                Stmt::Store { value, .. } => throw(Some(what), None, vec![value.clone()], from),
                Stmt::Eval(e @ Expr::Call(c), _) | Stmt::Assign(_, e @ Expr::Call(c), _) => throw(Some(what), maker(cx, e), c.args[1..].to_vec(), from),
                _ => continue,
            };
            b.stmts.splice(first..=at, [new]);
            continue;
        }
        // An object without any content.
        if let (Some(i), Some(name)) = (unused(at), class(&what)) {
            let from = b.stmts[i].origins().clone();
            b.stmts.splice(i..=at, [throw(Some(what), Some(name), Vec::new(), from)]);
            continue;
        }
        b.stmts[at] = throw(Some(what), Some(String::new()), vec![object], from);
    }
}
