//! Calls that a function asks for without waiting for them: those that start at
//! the same time as the rest (`go f(x)`), and those that wait until the function
//! returns (`defer f(x)`).

use super::ir::*;
use super::Context;
use crate::packs::Postpone;
use std::collections::{BTreeMap, BTreeSet};

/// A place in memory that does not change: where a variable or the stack leads,
/// and the distance from it.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Var(VarId, i64),
    Stack(i64),
    Data(u64),
}

impl Place {
    fn of(e: &Expr, word: u8) -> Option<Place> {
        match e {
            Expr::Var(v) => Some(Place::Var(*v, 0)),
            Expr::Stack(k) => Some(Place::Stack(*k)),
            Expr::Addr(a) => Some(Place::Data(*a)),
            Expr::Bin(Bin::Add, _, a, b) => Some(Place::of(a, word)?.after(sign_extend(b.as_const()?, word))),
            _ => None,
        }
    }

    fn after(self, by: i64) -> Place {
        match self {
            Place::Var(v, k) => Place::Var(v, k.wrapping_add(by)),
            Place::Stack(k) => Place::Stack(k.wrapping_add(by)),
            Place::Data(a) => Place::Data(a.wrapping_add_signed(by)),
        }
    }
}

/// Some functions keep what they do at the end in their frame, with a mark for
/// each one that they asked for, and call it themselves. Leaves only the place
/// where they ask. Runs while registers still have their places.
pub fn settle(cx: &Context, func: &mut Func) {
    let Some(frame) = cx.program.image.told.postponed.get(&func.addr) else { return };
    let word = i64::from(func.word);
    let slot = |e: &Expr| match e {
        Expr::Load { addr, .. } => match **addr {
            Expr::Stack(k) if k >= frame.first && k < 0 && (k - frame.first) % word == 0 => Some(k),
            _ => None,
        },
        _ => None,
    };
    let outer = cx.program.image.outer();
    let (kept, filled) = values_at(cx, func, frame.first);
    let codes: BTreeSet<u64> = func.blocks.iter().flat_map(|b| &b.stmts).filter_map(|s| code_at(s, &kept)).collect();
    // Those that are called at the end.
    let mut slots = BTreeSet::from([frame.first]);
    while let Some(next) = filled.get(&(slots.last().unwrap_or(&0) + word)) {
        slots.insert(*next);
    }
    for b in &mut func.blocks {
        let mut has: BTreeMap<VarId, Held> = BTreeMap::new();
        let mut calls = BTreeSet::new();
        for s in &b.stmts {
            let held = |e: &Expr| -> Option<Held> {
                match e {
                    Expr::Var(v) => has.get(v).copied(),
                    Expr::Stack(k) => kept.contains(k).then_some(Held::Value(None)),
                    Expr::Load { addr, .. } => match &**addr {
                        Expr::Stack(k) if kept.contains(k) => Some(Held::Code(None)),
                        Expr::Var(v) => if let Some(Held::Value(k)) = has.get(v) { Some(Held::Code(*k)) } else { None },
                        of => slot(of).map(|k| Held::Code(Some(k))),
                    },
                    _ => None,
                }
            };
            let call = s.exprs().into_iter().find_map(|e| if let Expr::Call(c) = e { Some(c) } else { None });
            let reached = call.and_then(|c| match &c.callee {
                Callee::Pointer(p) => held(p).filter(|h| matches!(h, Held::Code(_))),
                Callee::Address(f) if cx.program.image.told.wrappers.contains(f) => Some(Held::Code(None)),
                // The register can still have it when the code calls something else.
                Callee::Address(f) if codes.contains(f) => outer.and_then(|r| has.get(&r)).copied(),
                _ => None,
            });
            if let Some(Held::Value(k) | Held::Code(k)) = reached {
                slots.extend(k);
                calls.extend(call.map(|c| c.site));
            }
            if let Stmt::Assign(v, e, _) = s {
                let new = slot(e).map(|k| Held::Value(Some(k))).or_else(|| held(e));
                has.remove(v);
                has.extend(new.map(|n| (*v, n)));
            }
        }
        // What the function returns is written after them.
        let mut gone: BTreeMap<VarId, u64> = BTreeMap::new();
        b.stmts.retain_mut(|s| match s {
            Stmt::Eval(Expr::Call(c), _) => !calls.contains(&c.site),
            Stmt::Assign(v, Expr::Call(c), _) if calls.contains(&c.site) => {
                gone.insert(*v, c.site);
                false
            }
            Stmt::Assign(v, e, _) => {
                let mut site = None;
                e.visit(&mut |e| if let Expr::Var(x) = e { site = site.or(gone.get(x).copied()) });
                if let Some(site) = site {
                    *e = Expr::Unknown(func.vars[*v].size, site | NO_RESULT);
                }
                gone.remove(v);
                true
            }
            _ => true,
        });
    }
    let last = slots.last().copied().unwrap_or(frame.first);
    let size = func.word;
    for b in &mut func.blocks {
        b.stmts.retain_mut(|s| {
            let Stmt::Store { addr: Expr::Stack(k), size: stored, value, from, .. } = s else { return true };
            if *k == frame.marks && *stored == 1 {
                return false;
            }
            if *k < frame.first || *k > last || *stored != size {
                return true;
            }
            let empty = value.is_const(0) || matches!(value, Expr::Var(v) if cx.program.image.abi.own().is_some_and(|c| c.zeros.contains(v)));
            let site = from.addresses().first().copied().unwrap_or(func.addr);
            *s = Stmt::Eval(asked(Callee::Later, value.clone(), site), from.clone());
            !empty
        });
    }
}

/// What a register has.
#[derive(Clone, Copy)]
enum Held {
    /// The value of a function that waits, and the place where it is kept.
    Value(Option<i64>),
    /// The address of its code.
    Code(Option<i64>),
}

/// What the code keeps from a place of the frame on: the places of the values of
/// functions, when they are in the frame too, and where it keeps each value.
fn values_at(cx: &Context, func: &Func, first: i64) -> (BTreeSet<i64>, BTreeSet<i64>) {
    /// The compiler does not keep more in this way.
    const MOST: i64 = 8;
    let is_value = |a: u64| cx.program.image.read_uint(a, func.word.into()).is_some_and(|f| cx.program.functions.contains_key(&f));
    let (mut kept, mut filled) = (BTreeSet::new(), BTreeSet::new());
    for b in &func.blocks {
        let mut has: BTreeMap<VarId, Place> = BTreeMap::new();
        for s in &b.stmts {
            let place = |e: &Expr| match Place::of(e, func.word)? {
                Place::Var(v, by) => has.get(&v).map(|p| p.after(by)),
                known => Some(known),
            };
            match s {
                Stmt::Store { addr: Expr::Stack(k), value, .. } if (first..first + MOST * i64::from(func.word)).contains(k) => match place(value) {
                    Some(Place::Stack(at)) => {
                        kept.insert(at);
                        filled.insert(*k);
                    }
                    Some(Place::Data(a)) if is_value(a) => _ = filled.insert(*k),
                    _ => {}
                },
                Stmt::Assign(v, e, _) => {
                    let new = place(e);
                    has.remove(v);
                    has.extend(new.map(|k| (*v, k)));
                }
                _ => {}
            }
        }
    }
    (kept, filled)
}

/// The address of the code that a statement writes at one of these places.
fn code_at(s: &Stmt, kept: &BTreeSet<i64>) -> Option<u64> {
    match s {
        Stmt::Store { addr: Expr::Stack(k), value: Expr::Addr(a), .. } if kept.contains(k) => Some(*a),
        _ => None,
    }
}

fn asked(callee: Callee, what: Expr, site: u64) -> Expr {
    Expr::Call(Box::new(Call { site, callee, args: vec![what], types: Vec::new(), guessed_from: usize::MAX, size: 0, float: false, result: None }))
}

/// What a statement asks for, and the value of the function.
fn asks(cx: &Context, s: &Stmt) -> Option<(Postpone, u64)> {
    let Stmt::Eval(Expr::Call(c), _) = s else { return None };
    match &c.callee {
        Callee::Later => Some((Postpone::End, c.site)),
        Callee::Address(a) => Some((cx.program.pack.postpones(cx.program.raw_name(*a)?)?, c.site)),
        _ => None,
    }
}

/// Runs once the variables are final.
pub fn find(cx: &Context, func: &mut Func) {
    let mut done = false;
    for b in 0..func.blocks.len() {
        let mut stmts = std::mem::take(&mut func.blocks[b].stmts);
        let mut at = 0;
        while at < stmts.len() {
            if let Some((kind, site)) = asks(cx, &stmts[at]) {
                done = true;
                let nothing = matches!(&stmts[at], Stmt::Eval(Expr::Call(c), _) if c.callee == Callee::Later && c.args[0].is_const(0));
                if kind == Postpone::Return || nothing {
                    stmts.remove(at);
                    continue;
                }
                let mut useless = write(cx, func, &mut stmts, at, kind, site);
                useless.sort_unstable();
                useless.dedup();
                at -= useless.len();
                useless.into_iter().rev().for_each(|i| _ = stmts.remove(i));
            }
            at += 1;
        }
        func.blocks[b].stmts = stmts;
    }
    if done {
        forget_unused(cx, func);
    }
}

/// Writes the call that a statement asks for. Gives the statements before it that
/// only prepared the call.
fn write(cx: &Context, func: &mut Func, stmts: &mut [Stmt], at: usize, kind: Postpone, site: u64) -> Vec<usize> {
    let word = func.word;
    let Stmt::Eval(Expr::Call(asking), from) = &stmts[at] else { return Vec::new() };
    let Some(mut what) = asking.args.first().cloned() else { return Vec::new() };
    let from = from.clone();
    if what.as_const().is_some() {
        // Older versions of the runtime first receive a size.
        return Vec::new();
    }
    let mut useless = Vec::new();
    if kind == Postpone::Kept {
        // The first argument is a description, with the function after three words.
        let Some(place) = Place::of(&what, word) else { return Vec::new() };
        let Some((_, value)) = stored(&stmts[..at], place.after(3 * i64::from(word)), word) else { return Vec::new() };
        let value = value.clone();
        useless.extend(stored(&stmts[..at], place.after(3 * i64::from(word)), word).map(|s| s.0));
        what = value;
    }
    let place = Place::of(&what, word);
    let written = place.and_then(|p| if let (i, Expr::Addr(a)) = stored(&stmts[..at], p, word)? { Some((i, *a)) } else { None });
    let code = match place {
        Some(Place::Data(a)) => cx.program.image.read_uint(a, word.into()),
        _ => written.map(|w| w.1),
    };
    let code = code.filter(|a| cx.program.functions.contains_key(a));
    // Nothing reads the address of the code any more.
    useless.extend(written.filter(|_| code.is_some()).map(|w| w.0));
    let call = |callee: Callee, args: Vec<Expr>| Call { site, callee, args, types: Vec::new(), guessed_from: usize::MAX, size: 0, float: false, result: None };
    let known = code.zip(place).and_then(|(f, p)| wrapped(cx, func, &mut stmts[..at], f, p));
    let inner = known.map(|(call, kept)| {
        useless.extend(kept);
        call
    });
    let inner = inner.unwrap_or_else(|| match code {
        Some(f) => call(Callee::Address(f), if matches!(place, Some(Place::Data(_))) { Vec::new() } else { vec![what] }),
        None => call(Callee::Pointer(Box::new(Expr::load(what, word))), Vec::new()),
    });
    let callee = if kind == Postpone::Start { Callee::Start } else { Callee::Later };
    let mut all = asked(callee, Expr::Call(Box::new(inner)), site);
    if let (Expr::Call(all), Some(f)) = (&mut all, code) {
        // What the function finds its variables in, for its own page.
        let kept = stmts[..at].iter().rev().find_map(|s| match s {
            Stmt::Assign(v, Expr::Call(c), _) if place == Some(Place::Var(*v, 0)) => Some(c.result.clone()),
            _ => None,
        });
        all.args.push(Expr::Addr(f));
        all.types.extend(kept.flatten());
    }
    stmts[at] = Stmt::Eval(all, from);
    useless
}

/// The last value written at a place, and the statement that does it. Gives
/// nothing when the variable that leads there changes in between.
fn stored(stmts: &[Stmt], place: Place, word: u8) -> Option<(usize, &Expr)> {
    for (i, s) in stmts.iter().enumerate().rev() {
        match s {
            Stmt::Store { addr, size, value, .. } if Place::of(addr, word) == Some(place) => return (*size == word).then_some((i, value)),
            Stmt::Assign(v, ..) if matches!(place, Place::Var(p, _) if p == *v) => return None,
            _ => {}
        }
    }
    None
}

/// The compiler puts a call with arguments in a function without any, which
/// finds them behind the address that it receives. Gives the call of the source,
/// and the statements that keep its arguments.
fn wrapped(cx: &Context, func: &mut Func, before: &mut [Stmt], f: u64, place: Place) -> Option<(Call, Vec<usize>)> {
    if f == func.addr || !cx.program.image.told.wrappers.contains(&f) {
        return None;
    }
    let word = func.word;
    let (outer, mut call) = only_call(super::body(cx, f, &[]))?;
    let kept = |e: &Expr| match e {
        Expr::Load { addr, size, .. } => match Place::of(addr, word)? {
            Place::Var(v, k) if Some(v) == outer => Some((k, *size)),
            _ => None,
        },
        _ => None,
    };
    let mut wanted = Vec::new();
    call.args.iter().for_each(|a| a.visit(&mut |e| wanted.extend(kept(e))));
    let mut values: BTreeMap<i64, usize> = BTreeMap::new();
    for (k, size) in wanted {
        let (i, value) = stored(before, place.after(k), word).filter(|_| size == word)?;
        if matches!(value, Expr::Float(..)) {
            return None;
        }
        values.insert(k, i);
    }
    // Each value is computed where it was, and used later.
    let mut now = BTreeMap::new();
    let mut useless = Vec::new();
    for (k, i) in values {
        let Stmt::Store { value, from, .. } = &before[i] else { return None };
        let changes = |e: &Expr| matches!(e, Expr::Var(v) if before[i..].iter().any(|s| matches!(s, Stmt::Assign(w, ..) if w == v)));
        if value.has_call() || value.reads_memory() || value.any(&mut |e| changes(e)) {
            let v = func.new_var(word, Origin::Temp);
            now.insert(k, Expr::Var(v));
            before[i] = Stmt::Assign(v, value.clone(), from.clone());
        } else {
            now.insert(k, value.clone());
            useless.push(i);
        }
    }
    let mut whole = true;
    for a in &mut call.args {
        a.visit_mut(&mut |e| {
            if let Some((k, _)) = kept(e) {
                *e = now[&k].clone();
            }
        });
        whole &= !a.any(&mut |e| matches!(e, Expr::Var(v) if Some(*v) == outer));
    }
    whole.then_some((call, useless))
}

/// The call that is all the work of a function, and the variable that leads to
/// what the function keeps.
fn only_call(body: super::Body) -> Option<(Option<VarId>, Call)> {
    let block = body.func.blocks.first().filter(|b| matches!(b.term, Term::Return(_) | Term::Stop) && b.phis.is_empty())?;
    let (last, before) = block.stmts.split_last()?;
    let mut call = match last {
        Stmt::Eval(Expr::Call(c), _) | Stmt::Assign(_, Expr::Call(c), _) => (**c).clone(),
        _ => return None,
    };
    let mut values: BTreeMap<VarId, Expr> = BTreeMap::new();
    let replaced = |e: &Expr, values: &BTreeMap<VarId, Expr>| {
        let mut e = e.clone();
        e.visit_mut(&mut |e| {
            if let Expr::Var(v) = e {
                if let Some(value) = values.get(v) {
                    *e = value.clone();
                }
            }
        });
        e
    };
    for s in before {
        let Stmt::Assign(v, e, _) = s else { return None };
        if e.has_call() || values.contains_key(v) {
            return None;
        }
        let e = replaced(e, &values);
        values.insert(*v, e);
    }
    let outer = match &body.param_vars[..] {
        [] => None,
        [one] => *one,
        _ => return None,
    };
    if !matches!(call.callee, Callee::Address(_) | Callee::Import(_)) {
        return None;
    }
    // Nobody waits for its results.
    call.size = 0;
    call.args = call.args.iter().map(|a| replaced(a, &values)).collect();
    // Nothing of the frame of that function can be used here.
    let own = |e: &Expr| matches!(e, Expr::Stack(_)) || matches!(e, Expr::Var(v) if Some(*v) != outer) || matches!(e, Expr::Call(_));
    let sound = !call.args.iter().any(|a| a.any(&mut |e| own(e)));
    sound.then_some((outer, call))
}

/// The memory of a function value that nothing uses any more, and what said which
/// calls the function asked for.
fn forget_unused(cx: &Context, func: &mut Func) {
    let makers = &cx.program.image.told.makers;
    let makes = |e: &Expr| matches!(e, Expr::Call(c) if matches!(&c.callee, Callee::Address(a) if makers.contains_key(a)));
    loop {
        let used = func.use_counts();
        let before: usize = func.blocks.iter().map(|b| b.stmts.len()).sum();
        for b in &mut func.blocks {
            b.stmts.retain(|s| !matches!(s, Stmt::Assign(v, e, _) if used[*v] == 0 && (!e.has_call() || makes(e))));
        }
        if func.blocks.iter().map(|b| b.stmts.len()).sum::<usize>() == before {
            return;
        }
    }
}
