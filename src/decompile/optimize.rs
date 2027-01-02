//! Cleans up a function in SSA form until it reads like source code.

use super::graph::Dominators;
use super::ir::*;
use super::stackargs::after;
use super::simplify::{as_mask, lane, simplify};
use super::switch;
use crate::image::Image;
use crate::model::{relative_entry, IMPORTED, RELATIVE};
use std::collections::{BTreeMap, BTreeSet};

/// Expressions larger than this keep an intermediate variable.
const MAX_INLINE: usize = 36;

pub fn optimize(func: &mut Func, image: &Image) {
    clean(func, image);
    let fixed = fix_choices(func, image) | super::syscalls::fix(func, image);
    if fixed {
        clean(func, image);
    }
    if split_lanes(func) {
        clean(func, image);
        split_lanes(func);
        clean(func, image);
    }
    // What is clean stays so until something changes it.
    let mut settled = false;
    let mut again = |func: &mut Func, changed: bool| {
        if changed || !settled {
            settled = clean(func, image);
        }
    };
    let dropped = drop_leftovers(func);
    let forgotten = super::bits::forget_unread(func);
    again(func, dropped || forgotten);
    let changed = narrow(func);
    again(func, changed);
    let changed = retype_floats(func);
    again(func, changed);
    if func.loose {
        join_straight(func);
        again(func, true);
    }
    if func.word == 4 {
        let changed = join_stores(func);
        again(func, changed);
    }
    let count = func.blocks.len();
    recover_switches(func);
    let changed = func.blocks.len() != count || func.blocks.iter().any(|b| matches!(b.term, Term::Switch(..)));
    again(func, changed);
    if super::whole::compare(func) {
        again(func, true);
    }
}

/// Reads the order of bytes that `bgh_shuffle` receives, when the program keeps
/// it in a place that does not change.
fn fix_choices(func: &mut Func, image: &Image) -> bool {
    let read = |e: &Expr| match e {
        Expr::Load { addr, size: 8, .. } => match **addr {
            Expr::Addr(a) if image.is_kept(a) => image.read_uint(a, 8),
            _ => None,
        },
        _ => None,
    };
    let is_shuffle = |e: &Expr| matches!(e, Expr::Call(c) if c.callee == Callee::Value("bgh_shuffle"));
    let statements = || func.blocks.iter().flat_map(|b| &b.stmts);
    if !statements().any(|s| s.exprs().into_iter().any(|e| e.any(&mut |e| is_shuffle(e)))) {
        return false;
    }
    let kept: BTreeMap<VarId, u64> = statements()
        .filter_map(|s| if let Stmt::Assign(v, e, _) = s { Some((*v, read(e)?)) } else { None })
        .collect();
    let mut changed = false;
    func.for_each_expr_mut(&mut |e| {
        e.visit_mut(&mut |e| {
            let Expr::Call(c) = e else { return };
            let (Callee::Value("bgh_shuffle"), Some(choice)) = (&c.callee, c.args.get_mut(2)) else { return };
            let known = if let Expr::Var(v) = choice { kept.get(v).copied() } else { read(choice) };
            if let Some(known) = known {
                *choice = Expr::int(known, 8);
                changed = true;
            }
        })
    });
    changed
}

/// Joins each block with the only one that follows it, in SSA form, so that
/// values can move from one to the other.
fn join_straight(func: &mut Func) {
    let preds = func.predecessors();
    // Where the content of each block went.
    let mut moved: Vec<BlockId> = (0..func.blocks.len()).collect();
    for b in 0..func.blocks.len() {
        if moved[b] != b {
            continue;
        }
        while let Term::Jump(t) = func.blocks[b].term {
            if t == b || t == 0 || preds[t].len() != 1 || !func.blocks[t].phis.is_empty() {
                break;
            }
            let next = &mut func.blocks[t];
            let (stmts, term, from) = (std::mem::take(&mut next.stmts), std::mem::replace(&mut next.term, Term::Stop), std::mem::take(&mut next.from));
            let block = &mut func.blocks[b];
            block.stmts.extend(stmts);
            block.term = term;
            block.from.add(&from);
            moved[t] = b;
        }
    }
    for p in func.blocks.iter_mut().flat_map(|b| &mut b.phis) {
        p.args.iter_mut().for_each(|a| {
            while moved[a.0] != a.0 {
                a.0 = moved[a.0];
            }
        });
    }
    super::graph::remove_unreachable(func);
}

/// Joins the stores of the two halves of one value, in 32-bit programs.
fn join_stores(func: &mut Func) -> bool {
    let mut changed = false;
    let mut known: BTreeMap<VarId, Expr> = BTreeMap::new();
    for s in func.blocks.iter().flat_map(|b| &b.stmts) {
        if let Stmt::Assign(v, e, _) = s {
            if !e.reads_memory() && !e.has_call() && e.nodes() < 12 {
                known.insert(*v, e.clone());
            }
        }
    }
    let value = |e: &Expr| match e {
        Expr::Var(v) => known.get(v).cloned().unwrap_or_else(|| e.clone()),
        e => e.clone(),
    };
    let low = |e: &Expr| match value(e) {
        Expr::Cast(Cast::Trunc, 8, 4, x) => Some(*x),
        _ => None,
    };
    let high = |e: &Expr| match low(e)? {
        Expr::Bin(Bin::Shr, 8, x, c) if c.is_const(32) => Some(*x),
        _ => None,
    };
    for b in &mut func.blocks {
        let mut i = 0;
        while i < b.stmts.len() {
            let next = (i + 1..b.stmts.len()).find(|&j| !matches!(&b.stmts[j], Stmt::Assign(_, e, _) if !e.reads_memory() && !e.has_call()));
            let joined = next.and_then(|j| {
                let (Stmt::Store { addr: a, size: 4, value: x, .. }, Stmt::Store { addr: c, size: 4, value: y, .. }) = (&b.stmts[i], &b.stmts[j]) else {
                    return None;
                };
                let (addr, whole) = if after(a, c) {
                    (a, low(x).filter(|w| high(y).as_ref() == Some(w))?)
                } else if after(c, a) {
                    (c, low(y).filter(|w| high(x).as_ref() == Some(w))?)
                } else {
                    return None;
                };
                let from = b.stmts[i].origins().with(&b.stmts[j].origins());
                Some((j, match whole {
                    Expr::Cast(Cast::FloatToBits, 8, _, x) => Stmt::Store { addr: addr.clone(), size: 8, float: true, value: *x, from },
                    whole => Stmt::Store { addr: addr.clone(), size: 8, float: false, value: whole, from },
                }))
            });
            if let Some((j, s)) = joined {
                b.stmts[j] = s;
                b.stmts.remove(i);
                changed = true;
            } else {
                i += 1;
            }
        }
    }
    changed
}

/// Returns true when nothing is left to clean.
fn clean(func: &mut Func, image: &Image) -> bool {
    const STEPS: usize = 5;
    // Steps without any effect since the last change.
    let mut quiet = 0;
    for step in 0..24 * STEPS {
        let changed = match step % STEPS {
            0 => read_constants(func, image),
            1 => simplify_all(func),
            2 => propagate(func),
            3 => remove_dead(func),
            _ => inline_single_uses(func, image),
        };
        quiet = if changed { 0 } else { quiet + 1 };
        if quiet == STEPS {
            return true;
        }
    }
    false
}

/// Replaces reads of constant memory by their value.
fn read_constants(func: &mut Func, image: &Image) -> bool {
    let mut changed = false;
    func.for_each_expr_mut(&mut |e| {
        e.visit_mut(&mut |e| {
            if let Some(load) = relative_load(e, image) {
                *e = load;
                changed = true;
                return;
            }
            let Expr::Load { addr, size, float } = e else { return };
            let Expr::Addr(a) = **addr else { return };
            if image.imports.contains_key(&a) && *size == image.abi.word() {
                *e = Expr::Addr(a | IMPORTED);
                changed = true;
                return;
            }
            if !is_fixed(addr, image) {
                return;
            }
            let Some(v) = image.read_uint(a, u64::from(*size)) else { return };
            *e = if *float {
                Expr::Float(if *size == 4 { f64::from(f32::from_bits(v as u32)) } else { f64::from_bits(v) }, *size)
            } else if *size == image.abi.word() && image.is_address(a, v) {
                Expr::Addr(v)
            } else {
                Expr::int(v, *size)
            };
            changed = true;
        })
    });
    // Storing the bits of a float is storing the float.
    for s in func.blocks.iter_mut().flat_map(|b| &mut b.stmts) {
        if let Stmt::Store { float: float @ false, value, .. } = s {
            if let Expr::Cast(Cast::FloatToBits, _, _, x) = value {
                *value = std::mem::replace(x, Expr::Const(0, 1));
                *float = true;
                changed = true;
            }
        }
    }
    changed
}

/// Simplifies an expression. A call whose result turns out to be useless is
/// returned, because it must still happen.
fn simplify_around_call(e: &mut Expr, shape: &Func, changed: &mut bool) -> Option<Expr> {
    let calls = |e: &Expr| {
        let mut out = Vec::new();
        e.visit(&mut |e| {
            if matches!(e, Expr::Call(_)) {
                out.push(e.clone());
            }
        });
        out
    };
    if !e.has_call() {
        *changed |= simplify(e, shape);
        return None;
    }
    let old = e.clone();
    let mut before = calls(e);
    let now = simplify(e, shape);
    if calls(e).len() >= before.len() {
        *changed |= now;
        return None;
    }
    if before.len() == 1 {
        *changed = true;
        return before.pop();
    }
    *e = old;
    None
}

fn simplify_all(func: &mut Func) -> bool {
    let shape = Func { addr: func.addr, word: func.word, blocks: Vec::new(), vars: std::mem::take(&mut func.vars), bottom: func.bottom, starts: std::mem::take(&mut func.starts), named: BTreeSet::new(), widths: BTreeMap::new(), inputs: BTreeMap::new(), maps: Vec::new(), loose: func.loose, methods: BTreeSet::new(), caught: Vec::new(), passed: Default::default() };
    let mut changed = false;
    for b in &mut func.blocks {
        for (_, e) in b.phis.iter_mut().flat_map(|p| &mut p.args) {
            changed |= simplify(e, &shape);
        }
        let mut i = 0;
        while i < b.stmts.len() {
            let exprs = b.stmts[i].exprs_mut().into_iter();
            let calls: Vec<Expr> = exprs.filter_map(|e| simplify_around_call(e, &shape, &mut changed)).collect();
            i += calls.len() + 1;
            let at = i - calls.len() - 1;
            let from = b.stmts[at].origins();
            b.stmts.splice(at..at, calls.into_iter().map(|c| Stmt::Eval(c, from.clone())));
        }
        let exprs = b.term.exprs_mut().into_iter();
        let mut calls: Vec<Expr> = exprs.filter_map(|e| simplify_around_call(e, &shape, &mut changed)).collect();
        if let Term::Branch(c, yes, no) = &b.term {
            if yes == no && c.has_call() {
                calls.push(c.clone());
            }
        }
        b.stmts.extend(calls.into_iter().map(|c| Stmt::Eval(c, b.from.clone())));
    }
    (func.vars, func.starts) = (shape.vars, shape.starts);
    let mut cut: Vec<(BlockId, BlockId)> = Vec::new();
    for (id, b) in func.blocks.iter_mut().enumerate() {
        if let Term::Branch(c, yes, no) = &b.term {
            let (target, other) = match c.as_const() {
                Some(0) => (*no, *yes),
                Some(_) => (*yes, *no),
                None if yes == no => (*yes, *no),
                None => continue,
            };
            b.term = Term::Jump(target);
            if other != target {
                cut.push((id, other));
            }
            changed = true;
        }
    }
    for id in 0..func.blocks.len() {
        let Some(target) = known_case(func, id) else { continue };
        let unused = func.blocks[id].term.targets().into_iter().filter(|t| *t != target);
        cut.extend(unused.map(|t| (id, t)));
        func.blocks[id].term = Term::Jump(target);
        changed = true;
    }
    // A test with a known result leaves one edge unused.
    for (from, to) in &cut {
        for p in &mut func.blocks[*to].phis {
            p.args.retain(|a| a.0 != *from);
        }
    }
    if !cut.is_empty() {
        super::graph::remove_unreachable(func);
    }
    changed
}

/// Where a `switch` on a known value leads.
fn known_case(func: &Func, id: BlockId) -> Option<BlockId> {
    let Term::Switch(e, cases, default) = &func.blocks[id].term else { return None };
    let (Expr::Const(value, _) | Expr::Addr(value)) = e else { return None };
    // Until the index is recovered, it is the address read from the table.
    if let Some(c) = cases.iter().find(|c| func.blocks[c.1].addr == *value) {
        return Some(c.1);
    }
    let value = sign_extend(e.as_const()?, func.size_of(e));
    Some(cases.iter().find(|c| c.0 == value).map_or(*default, |c| c.1))
}

/// Expressions that are as readable as a variable, so they replace it everywhere.
fn is_trivial(e: &Expr) -> bool {
    match e {
        Expr::Const(..) | Expr::Float(..) | Expr::Addr(_) | Expr::Var(_) | Expr::Stack(_) | Expr::Unknown(..) | Expr::Thread(_) | Expr::Text(_) => true,
        Expr::Flags { .. } => true,
        Expr::Select(c, x, _, 1) if matches!(**x, Expr::Flags { .. }) => is_trivial(c),
        // Tests of the x87 status word only make sense as a whole.
        e if e.nodes() < 40 && e.any(&mut |x| matches!(x, Expr::Bin(Bin::FStatus, ..))) => true,
        e if halves(e).is_some() => true,
        // Vector comparisons are used several times by the instructions that follow.
        Expr::Un(Un::Neg, ..) if e.nodes() < 12 => {
            as_mask(e).is_some_and(|c| matches!(c, Expr::Bin(_, _, a, b) if is_test(a) && is_test(b)))
        }
        Expr::Cast(kind, _, _, x) => {
            matches!(kind, Cast::Zext | Cast::Sext | Cast::Trunc | Cast::BitsToFloat | Cast::FloatToBits)
                && is_trivial(x)
        }
        // Rounding term of a signed division by a power of two.
        Expr::Bin(Bin::Shr, _, s, c) if c.as_const().is_some() => {
            matches!(&**s, Expr::Bin(Bin::Sar, _, x, c) if c.as_const().is_some() && matches!(**x, Expr::Var(_)))
        }
        // A mix of an old register value and new low bits.
        Expr::Bin(Bin::Or, _, a, _) => {
            matches!(&**a, Expr::Bin(Bin::And, _, x, c) if c.as_const().is_some() && is_trivial(x))
        }
        // Address computations repeat in the source as well.
        Expr::Bin(Bin::Add, size, a, b) => {
            // In 32-bit programs, a sum with a variable may as well be a number.
            let address = matches!(**a, Expr::Stack(_) | Expr::Addr(_)) || *size == 8 && matches!(**a, Expr::Var(_));
            address && b.as_const().is_some()
        }
        Expr::Bin(Bin::Sub, 8, a, b) => matches!(**a, Expr::Var(_)) && b.as_const().is_some(),
        _ => false,
    }
}

/// Half of a 64-bit variable, which 32-bit code keeps in a register.
fn is_half(e: &Expr) -> bool {
    let Expr::Cast(Cast::Trunc, 8, 4, x) = e else { return false };
    match &**x {
        Expr::Var(_) => true,
        Expr::Bin(Bin::Shr, 8, x, by) => by.is_const(32) && matches!(**x, Expr::Var(_)),
        _ => false,
    }
}

/// The two 32-bit halves of a 64-bit value that was joined from parts.
fn halves(e: &Expr) -> Option<[Expr; 2]> {
    fn part(e: &Expr, low: &mut Vec<Expr>, high: &mut Vec<Expr>) -> Option<()> {
        match e {
            Expr::Bin(Bin::Or, 8, a, b) => {
                part(a, low, high)?;
                part(b, low, high)
            }
            Expr::Bin(Bin::Shl, 8, x, c) => {
                let Expr::Cast(Cast::Zext, from, _, x) = &**x else { return None };
                let c = c.as_const()?;
                let x = Expr::cast(Cast::Zext, *from, 4, (**x).clone());
                if !is_trivial(&x) || c >= 64 || c % 32 + u64::from(*from) * 8 > 32 {
                    return None;
                }
                let shifted = if c % 32 == 0 { x } else { Expr::bin(Bin::Shl, 4, x, Expr::int(c % 32, 4)) };
                if c < 32 { low } else { high }.push(shifted);
                Some(())
            }
            Expr::Cast(Cast::Zext, from, _, x) if *from <= 4 && is_trivial(x) => {
                low.push(Expr::cast(Cast::Zext, *from, 4, (**x).clone()));
                Some(())
            }
            Expr::Const(v, _) => {
                low.push(Expr::int(*v & mask(4), 4));
                high.push(Expr::int(*v >> 32, 4));
                Some(())
            }
            _ => None,
        }
    }
    if !matches!(e, Expr::Bin(Bin::Or | Bin::Shl, 8, ..)) {
        return None;
    }
    let (mut low, mut high) = (Vec::new(), Vec::new());
    part(e, &mut low, &mut high)?;
    let all = |parts: Vec<Expr>| parts.into_iter().reduce(|a, b| Expr::bin(Bin::Or, 4, a, b)).unwrap_or(Expr::int(0, 4));
    Some([all(low), all(high)])
}

/// Gives the halves of vector registers their own variables, so that a loop
/// over vectors reads like one over numbers.
fn split_lanes(func: &mut Func) -> bool {
    let word = func.word;
    let next = |a: &Expr| Expr::bin(Bin::Add, word, a.clone(), Expr::int(4, word));
    let mut changed = false;
    for b in &mut func.blocks {
        let mut i = 0;
        while i < b.stmts.len() {
            if let Stmt::Store { addr, size: 8, value, from, .. } = &b.stmts[i] {
                if let Some((size, values)) = pieces(value).filter(|_| !addr.reads_memory() && !value.reads_memory()) {
                    let at = |i: usize| Expr::bin(Bin::Add, word, addr.clone(), Expr::int(i as u64 * u64::from(size), word));
                    let new: Vec<Stmt> = values
                        .into_iter()
                        .enumerate()
                        .map(|(i, value)| Stmt::Store { addr: at(i), size, float: false, value, from: from.clone() })
                        .collect();
                    i += new.len();
                    b.stmts.splice(i - new.len()..=i - new.len(), new);
                    changed = true;
                    continue;
                }
                if let Some([low, high]) = halves(value).filter(|_| !addr.reads_memory()) {
                    let store = |addr, value| Stmt::Store { addr, size: 4, float: false, value, from: from.clone() };
                    let pair = [store(addr.clone(), low), store(next(addr), high)];
                    b.stmts.splice(i..=i, pair);
                    changed = true;
                    i += 1;
                }
            }
            i += 1;
        }
    }

    // Bitwise operations on whole registers are done on each half.
    for b in 0..func.blocks.len() {
        let mut i = 0;
        while i < func.blocks[b].stmts.len() {
            i += 1;
            let Stmt::Assign(v, e, from) = &func.blocks[b].stmts[i - 1] else { continue };
            let (v, from) = (*v, from.clone());
            let vector = matches!(func.vars[v].origin, Origin::Register(n) if (VECTOR..FLAGS).contains(&(n as usize)));
            let bitwise = matches!(e, Expr::Bin(Bin::Or | Bin::And | Bin::Xor, 8, ..) | Expr::Un(Un::Not, 8, _));
            if !vector || !bitwise || e.reads_memory() || e.has_call() || halves(e).is_some() {
                continue;
            }
            let (Some(low), Some(high)) = (lane(e, 0, 4, func), lane(e, 32, 4, func)) else { continue };
            let (l, h) = (func.new_var(4, Origin::Temp), func.new_var(4, Origin::Temp));
            let both = super::vector::join(&[Expr::Var(l), Expr::Var(h)], 4);
            let new = [Stmt::Assign(l, low, from.clone()), Stmt::Assign(h, high, from.clone()), Stmt::Assign(v, both, from)];
            func.blocks[b].stmts.splice(i - 1..i, new);
            i += 2;
            changed = true;
        }
    }

    // How each variable is used: whole, or only by halves.
    let mut whole = vec![false; func.vars.len()];
    fn uses(e: &Expr, whole: &mut Vec<bool>) {
        if let Expr::Cast(Cast::Trunc, 8, 1..=4, x) = e {
            match &**x {
                Expr::Var(_) => return,
                Expr::Bin(Bin::Shr, 8, v, c) if matches!(**v, Expr::Var(_)) && c.is_const(32) => return,
                _ => {}
            }
        }
        if let Expr::Bin(Bin::Shr, 8, v, c) = e {
            if matches!(**v, Expr::Var(_)) && c.is_const(32) {
                return;
            }
        }
        if let Expr::Var(v) = e {
            whole[*v] = true;
        }
        e.children().into_iter().for_each(|c| uses(c, whole));
    }
    let mut seen_halved = vec![false; func.vars.len()];
    for b in &func.blocks {
        b.stmts.iter().flat_map(Stmt::exprs).chain(b.term.exprs()).for_each(|e| {
            uses(e, &mut whole);
            e.visit(&mut |e| {
                if let Expr::Bin(Bin::Shr, 8, v, c) = e {
                    if let (Expr::Var(v), true) = (&**v, c.is_const(32)) {
                        seen_halved[*v] = true;
                    }
                }
            });
        });
    }
    // Loop variables made of two halves.
    let mut joined: BTreeMap<VarId, [Expr; 2]> = BTreeMap::new();
    for s in func.blocks.iter().flat_map(|b| &b.stmts) {
        if let Stmt::Assign(v, e, _) = s {
            if let Some(h) = halves(e) {
                joined.insert(*v, h);
            }
        }
    }
    let phis: Vec<(BlockId, VarId, Vec<(BlockId, Expr)>)> = func
        .blocks
        .iter()
        .enumerate()
        .flat_map(|(b, block)| block.phis.iter().map(move |p| (b, p.var, p.args.clone())))
        .filter(|p| func.vars[p.1].size == 8 && !func.vars[p.1].float)
        .collect();
    let mut chosen: BTreeSet<VarId> = phis.iter().map(|p| p.1).filter(|&v| !whole[v]).collect();
    loop {
        let before = chosen.len();
        for (_, v, args) in &phis {
            let fits = args.iter().all(|(_, e)| match e {
                Expr::Const(..) => true,
                Expr::Var(x) => chosen.contains(x) || joined.contains_key(x),
                _ => false,
            });
            if !fits {
                chosen.remove(v);
            }
        }
        if chosen.len() == before {
            break;
        }
    }
    // At least one input must really be made of halves.
    let vector = |args: &[(BlockId, Expr)]| args.iter().any(|(_, e)| matches!(e, Expr::Var(x) if joined.contains_key(x)));
    if !phis.iter().any(|p| chosen.contains(&p.1) && (vector(&p.2) || seen_halved[p.1])) {
        chosen.clear();
    }
    let mut parts: BTreeMap<VarId, [VarId; 2]> = BTreeMap::new();
    for (_, v, _) in &phis {
        if chosen.contains(v) {
            let origin = func.vars[*v].origin;
            parts.insert(*v, [func.new_var(4, origin), func.new_var(4, origin)]);
        }
    }
    for (b, v, args) in &phis {
        let Some(new) = parts.get(v) else { continue };
        for (half, &var) in new.iter().enumerate() {
            let mut inputs = Vec::new();
            for (from, e) in args {
                let value = match e {
                    Expr::Var(x) => match parts.get(x) {
                        Some(p) => Expr::Var(p[half]),
                        None => joined[x][half].clone(),
                    },
                    e => Expr::int(e.as_const().unwrap_or(0) >> (32 * half), 4),
                };
                let value = if is_atom(&value) {
                    value
                } else {
                    let t = func.new_var(4, Origin::Temp);
                    func.blocks[*from].stmts.push(Stmt::Assign(t, value, Origins::default()));
                    Expr::Var(t)
                };
                inputs.push((*from, value));
            }
            func.blocks[*b].phis.push(Phi { var, args: inputs });
        }
        func.blocks[*b].phis.retain(|p| p.var != *v);
        let both = super::vector::join(&[Expr::Var(new[0]), Expr::Var(new[1])], 4);
        func.blocks[*b].stmts.insert(0, Stmt::Assign(*v, both, Origins::default()));
        changed = true;
    }

    // Loads whose halves are used apart.
    let mut loads = Vec::new();
    for (b, block) in func.blocks.iter().enumerate() {
        for (i, s) in block.stmts.iter().enumerate() {
            if let Stmt::Assign(v, Expr::Load { addr, size: 8, float: false }, from) = s {
                if seen_halved.get(*v) == Some(&true) && !whole[*v] && !addr.reads_memory() {
                    loads.push((b, i, *v, (**addr).clone(), from.clone()));
                }
            }
        }
    }
    let in_phi: BTreeSet<VarId> = func
        .blocks
        .iter()
        .flat_map(|b| &b.phis)
        .flat_map(|p| &p.args)
        .filter_map(|(_, e)| if let Expr::Var(v) = e { Some(*v) } else { None })
        .collect();
    for (b, i, v, addr, from) in loads.into_iter().rev().filter(|l| !in_phi.contains(&l.2)) {
        let (low, high) = (func.new_var(4, Origin::Temp), func.new_var(4, Origin::Temp));
        let second = next(&addr);
        let both = super::vector::join(&[Expr::Var(low), Expr::Var(high)], 4);
        func.blocks[b].stmts.splice(
            i..=i,
            [
                Stmt::Assign(low, Expr::load(addr, 4), from.clone()),
                Stmt::Assign(high, Expr::load(second, 4), from.clone()),
                Stmt::Assign(v, both, from),
            ],
        );
        changed = true;
    }
    changed
}

/// A variable, a constant, or some bits of a variable.
fn is_test(e: &Expr) -> bool {
    match e {
        Expr::Bin(Bin::And, _, a, b) => is_trivial(a) && b.as_const().is_some(),
        e => is_trivial(e),
    }
}

/// Values that make up a 64-bit value side by side, all of the same size.
fn pieces(e: &Expr) -> Option<(u8, Vec<Expr>)> {
    fn collect(e: &Expr, out: &mut Vec<(u64, u8, Expr)>) -> Option<()> {
        let (e, by) = match e {
            Expr::Bin(Bin::Or, 8, a, b) => {
                collect(a, out)?;
                return collect(b, out);
            }
            Expr::Bin(Bin::Shl, 8, x, c) => (&**x, c.as_const()?),
            e => (e, 0),
        };
        let Expr::Cast(Cast::Zext, size, 8, x) = e else { return None };
        out.push((by, *size, (**x).clone()));
        Some(())
    }
    let mut out = Vec::new();
    collect(e, &mut out)?;
    out.sort_by_key(|p| p.0);
    let size = out.first()?.1;
    let regular = out.iter().enumerate().all(|(i, p)| p.1 == size && p.0 == i as u64 * u64::from(size) * 8);
    (regular && out.len() * usize::from(size) == 8).then(|| (size, out.into_iter().map(|p| p.2).collect()))
}

fn propagate(func: &mut Func) -> bool {
    let mut value: BTreeMap<VarId, Expr> = BTreeMap::new();
    // Block and origins of these values.
    let mut sources: BTreeMap<VarId, (BlockId, Origins)> = BTreeMap::new();
    // The next value of a loop variable is an assignment of its own.
    let mut joined = vec![false; func.vars.len()];
    for p in func.blocks.iter().flat_map(|b| &b.phis) {
        for (_, e) in &p.args {
            if let Expr::Var(v) = e {
                joined[*v] = true;
            }
        }
    }
    for (id, b) in func.blocks.iter().enumerate() {
        for s in &b.stmts {
            if let Stmt::Assign(v, e, from) = s {
                let pure = !e.reads_memory() && !e.has_call();
                // A source variable set to a constant keeps its name.
                let named = matches!(e, Expr::Const(..) | Expr::Float(..))
                    && matches!(func.vars[*v].origin, Origin::StackSlot(_));
                let step = joined[*v] && matches!(e, Expr::Bin(Bin::Add | Bin::Sub, _, x, _) if matches!(**x, Expr::Var(_)));
                let half = func.word == 4 && is_half(e);
                if (is_trivial(e) || half) && pure && !named && !step && e.nodes() < if halves(e).is_some() { 80 } else { 24 } && !e.any(&mut |x| *x == Expr::Var(*v)) {
                    value.insert(*v, e.clone());
                    sources.insert(*v, (id, from.clone()));
                }
            }
        }
        for p in &b.phis {
            // A phi whose inputs are all the same value is a copy.
            let mut inputs = p.args.iter().map(|a| &a.1).filter(|e| **e != Expr::Var(p.var));
            if let Some(first) = inputs.next() {
                let same = inputs.all(|e| e == first);
                if same && matches!(first, Expr::Var(_) | Expr::Const(..) | Expr::Stack(_) | Expr::Addr(_) | Expr::Unknown(..)) {
                    value.insert(p.var, first.clone());
                }
            }
        }
    }
    if value.is_empty() {
        return false;
    }
    // A value that was only kept in a variable of the source gets its name.
    for (v, e) in value.iter().filter(|_| !func.named.is_empty()) {
        let (Origin::StackSlot(k) | Origin::Named(k), Expr::Var(w)) = (func.vars[*v].origin, e) else { continue };
        let mut w = w;
        for _ in 0..16 {
            let Some(Expr::Var(next)) = value.get(w) else { break };
            w = next;
        }
        let (old, new) = (&func.vars[*v], &func.vars[*w]);
        let free = new.param.is_none() && matches!(new.origin, Origin::Register(_) | Origin::Temp);
        if func.named.contains(&k) && free && (old.size, old.float) == (new.size, new.float) {
            func.vars[*w].origin = Origin::Named(k);
        }
    }
    // Follow chains of copies.
    let replace = |e: &mut Expr, atoms_only: bool, used: &mut Vec<VarId>| {
        let mut changed = false;
        for _ in 0..16 {
            let mut again = false;
            e.visit_mut(&mut |e| {
                if let Expr::Var(v) = e {
                    if let Some(new) = value.get(v).filter(|n| !atoms_only || is_atom(n)) {
                        used.push(*v);
                        *e = new.clone();
                        again = true;
                    }
                }
            });
            changed |= again;
            if !again || e.nodes() > 200 {
                break;
            }
        }
        changed
    };
    let mut changed = false;
    let addresses: Vec<u64> = func.blocks.iter().map(|b| b.addr).collect();
    let mut used = Vec::new();
    // Values prepared far away are not repeated at each place that uses them.
    let near = |used: &mut Vec<VarId>, id: BlockId| {
        let mut out = Origins::default();
        for (_, from) in used.drain(..).filter_map(|v| sources.get(&v)).filter(|s| s.0 == id) {
            out.add(from);
        }
        out
    };
    for (id, b) in func.blocks.iter_mut().enumerate() {
        // Phi arguments stay simple.
        for p in &mut b.phis {
            for a in &mut p.args {
                changed |= replace(&mut a.1, true, &mut used);
                for (_, from) in used.drain(..).filter_map(|v| sources.get(&v)) {
                    func.inputs.entry((p.var, addresses[a.0])).or_default().add(from);
                }
            }
        }
        for s in &mut b.stmts {
            for e in s.exprs_mut() {
                changed |= replace(e, false, &mut used);
            }
            if !used.is_empty() {
                s.add_origins(&near(&mut used, id));
            }
        }
        for e in b.term.exprs_mut() {
            changed |= replace(e, false, &mut used);
        }
        if !used.is_empty() {
            b.from.add(&near(&mut used, id));
        }
    }
    changed
}

fn is_atom(e: &Expr) -> bool {
    matches!(
        e,
        Expr::Const(..) | Expr::Float(..) | Expr::Addr(_) | Expr::Var(_) | Expr::Stack(_) | Expr::Unknown(..) | Expr::Thread(_) | Expr::Text(_)
    )
}

fn remove_dead(func: &mut Func) -> bool {
    let mut live = vec![false; func.vars.len()];
    let mut definition: BTreeMap<VarId, (BlockId, usize, bool)> = BTreeMap::new();
    let mut queue: Vec<VarId> = Vec::new();
    let mark = |e: &Expr, live: &mut Vec<bool>, queue: &mut Vec<VarId>| {
        e.visit(&mut |e| {
            if let Expr::Var(v) = e {
                if !live[*v] {
                    live[*v] = true;
                    queue.push(*v);
                }
            }
        })
    };
    for (id, b) in func.blocks.iter().enumerate() {
        for (i, p) in b.phis.iter().enumerate() {
            definition.insert(p.var, (id, i, true));
        }
        for (i, s) in b.stmts.iter().enumerate() {
            if let Stmt::Assign(v, _, _) = s {
                definition.insert(*v, (id, i, false));
            }
            if s.has_effect() {
                s.exprs().into_iter().for_each(|e| mark(e, &mut live, &mut queue));
            }
        }
        b.term.exprs().into_iter().for_each(|e| mark(e, &mut live, &mut queue));
    }
    while let Some(v) = queue.pop() {
        let Some(&(b, i, phi)) = definition.get(&v) else { continue };
        if phi {
            for (_, e) in &func.blocks[b].phis[i].args {
                mark(e, &mut live, &mut queue);
            }
        } else {
            func.blocks[b].stmts[i].exprs().into_iter().for_each(|e| mark(e, &mut live, &mut queue));
        }
    }
    let mut changed = false;
    for b in &mut func.blocks {
        let before = b.phis.len() + b.stmts.len();
        b.phis.retain(|p| live[p.var]);
        b.stmts.retain(|s| s.has_effect() || matches!(s, Stmt::Assign(v, _, _) if live[*v]));
        changed |= before != b.phis.len() + b.stmts.len();
        for s in &mut b.stmts {
            if let Stmt::Assign(v, e, from) = s {
                if !live[*v] {
                    // Only the call matters, not its result.
                    let mut value = std::mem::replace(e, Expr::Const(0, 1));
                    while let Expr::Cast(_, _, _, x) = value {
                        value = *x;
                    }
                    *s = Stmt::Eval(value, std::mem::take(from));
                    changed = true;
                }
            }
        }
    }
    changed
}

/// Recognises `table + *(int *)(table + 4 * i)`, which position independent
/// code uses in place of a table of addresses.
fn relative_load(e: &Expr, image: &Image) -> Option<Expr> {
    let Expr::Bin(Bin::Add, 8, a, b) = e else { return None };
    let (table, entry) = match (&**a, &**b) {
        (Expr::Addr(t), entry) | (entry, Expr::Addr(t)) => (*t, entry),
        _ => return None,
    };
    let Expr::Cast(Cast::Sext, 4, 8, load) = entry else { return None };
    let Expr::Load { addr, size: 4, .. } = &**load else { return None };
    let Expr::Bin(Bin::Add, 8, x, y) = &**addr else { return None };
    let index = match (&**x, &**y) {
        (Expr::Addr(t), i) | (i, Expr::Addr(t)) if *t == table => i,
        _ => return None,
    };
    if table >= RELATIVE || !is_fixed(&Expr::Addr(table), image) {
        return None;
    }
    relative_entry(image, table, 0)?;
    // Entries are twice as large in the table of addresses.
    let index = Expr::bin(Bin::Mul, 8, index.clone(), Expr::int(2, 8));
    Some(Expr::load(Expr::bin(Bin::Add, 8, Expr::Addr(table | RELATIVE), index), 8))
}

pub fn is_fixed(addr: &Expr, image: &Image) -> bool {
    match addr {
        Expr::Addr(a) => image.is_kept(crate::model::relative_table(*a).unwrap_or(*a)),
        Expr::Bin(Bin::Add, _, a, _) => is_fixed(a, image),
        _ => false,
    }
}

/// Reads memory that something could change.
fn reads_changing(e: &Expr, image: &Image) -> bool {
    e.any(&mut |e| matches!(e, Expr::Load { addr, .. } if !is_fixed(addr, image)) || e.is_property())
}

/// Moves a value into the only place that uses it, when nothing in between
/// could change the result.
fn inline_single_uses(func: &mut Func, image: &Image) -> bool {
    let counts = func.use_counts();
    let mut in_phi = vec![false; func.vars.len()];
    for b in &func.blocks {
        for p in &b.phis {
            for (_, e) in &p.args {
                if let Expr::Var(v) = e {
                    in_phi[*v] = true;
                }
            }
        }
    }
    let vars = &func.vars;
    let loose = func.loose;
    let methods = &func.methods;
    let mut changed = false;
    for b in &mut func.blocks {
        let mut i = 0;
        while i < b.stmts.len() {
            let Stmt::Assign(v, value, _) = &b.stmts[i] else {
                i += 1;
                continue;
            };
            let v = *v;
            let nodes = value.nodes();
            // What a `catch` receives stays at its start, and the other results of
            // a call after it.
            let caught = matches!(value, Expr::Call(c) if matches!(c.callee, Callee::Caught(_) | Callee::Result(_)));
            if caught || counts[v] != 1 || in_phi[v] || nodes > MAX_INLINE {
                i += 1;
                continue;
            }
            let is_slot = matches!(vars[v].origin, Origin::StackSlot(_));
            let (call, load) = (value.has_call(), reads_changing(value, image));
            let uses = |e: &Expr| e.any(&mut |e| *e == Expr::Var(v));
            let mut target = None;
            for j in i + 1..=b.stmts.len() {
                let (found, exprs, is_return) = match b.stmts.get(j) {
                    Some(s) => (s.exprs().into_iter().any(uses), s.exprs().collect::<Vec<_>>(), false),
                    None => {
                        (b.term.exprs().into_iter().any(uses), b.term.exprs().collect(), matches!(b.term, Term::Return(_)))
                    }
                };
                let other_call = exprs.iter().any(|e| e.has_call());
                let other_load = exprs.iter().any(|e| reads_changing(e, image));
                if found {
                    let size: usize = exprs.iter().map(|e| e.nodes()).sum();
                    let fits = nodes + size <= MAX_INLINE + 8;
                    // Source variables stay, unless they only pass a value on.
                    let keep = is_slot && !loose && !is_return && nodes > 1;
                    let order = if call {
                        !other_call && !other_load || loose && comes_first(&exprs, v, image)
                    } else if load && other_call {
                        // Arguments are read before the call happens.
                        exprs.len() == 1 && exprs[0].has_call() && uses_only_in_arguments(exprs[0], v, methods)
                    } else {
                        true
                    };
                    if fits && !keep && order {
                        target = Some(j);
                    }
                    break;
                }
                let blocks_load = other_call || matches!(b.stmts.get(j), Some(Stmt::Store { .. } | Stmt::Asm(..)));
                if load && blocks_load || call && (blocks_load || other_load) {
                    break;
                }
            }
            let Some(j) = target else {
                i += 1;
                continue;
            };
            let Stmt::Assign(_, value, from) = b.stmts.remove(i) else { continue };
            let mut value = Some(value);
            let mut put = |e: &mut Expr| {
                e.visit_mut(&mut |e| {
                    if *e == Expr::Var(v) {
                        if let Some(value) = value.take() {
                            *e = value;
                        }
                    }
                })
            };
            match b.stmts.get_mut(j - 1) {
                Some(s) => {
                    s.exprs_mut().into_iter().for_each(&mut put);
                    s.add_origins(&from);
                }
                None => {
                    b.term.exprs_mut().into_iter().for_each(&mut put);
                    b.from.add(&from);
                }
            }
            changed = true;
            i = i.saturating_sub(1);
        }
    }
    changed
}

/// Whether a call can take the place of a variable that only one of these
/// expressions uses: nothing else in them depends on when things happen.
fn comes_first(exprs: &[&Expr], v: VarId, image: &Image) -> bool {
    exprs.iter().all(|e| {
        let used = e.any(&mut |e| *e == Expr::Var(v));
        **e == Expr::Var(v) || if used { comes_first(&e.children().collect::<Vec<_>>(), v, image) } else { !e.has_call() && !reads_changing(e, image) }
    })
}

/// The place of a method in the tables is also read before its call.
fn uses_only_in_arguments(e: &Expr, v: VarId, methods: &BTreeSet<u64>) -> bool {
    match e {
        Expr::Call(c) => {
            let method = matches!(c.callee, Callee::Pointer(_)) && methods.contains(&c.site);
            let first = if method { e.children().collect::<Vec<_>>() } else { c.args.iter().collect() };
            !first.iter().any(|a| a.has_call()) && first.iter().any(|a| a.any(&mut |e| *e == Expr::Var(v)))
        }
        _ => e.children().into_iter().all(|c| {
            let used = c.any(&mut |e| *e == Expr::Var(v));
            !used || uses_only_in_arguments(c, v, methods)
        }),
    }
}

/// Variables that only carry the bits of a float become float variables.
fn retype_floats(func: &mut Func) -> bool {
    #[derive(Clone, Copy, Default)]
    struct Votes {
        float: usize,
        size: u8,
        other: usize,
    }
    let mut votes = vec![Votes::default(); func.vars.len()];
    fn uses(e: &Expr, votes: &mut [Votes]) {
        match e {
            Expr::Cast(Cast::BitsToFloat, size, _, x) => {
                let mut inner = &**x;
                if let Expr::Cast(Cast::Trunc, _, _, y) = inner {
                    inner = y;
                }
                if let Expr::Var(v) = inner {
                    votes[*v].float += 1;
                    votes[*v].size = votes[*v].size.max(*size);
                    return;
                }
                uses(x, votes);
            }
            Expr::Var(v) => votes[*v].other += 1,
            _ => e.children().into_iter().for_each(|c| uses(c, votes)),
        }
    }
    let mut definitions: BTreeMap<VarId, Option<u8>> = BTreeMap::new();
    let mut links: Vec<(VarId, VarId)> = Vec::new();
    for b in &func.blocks {
        for p in &b.phis {
            for (_, e) in &p.args {
                match e {
                    Expr::Var(v) => links.push((p.var, *v)),
                    Expr::Const(..) | Expr::Unknown(..) => {}
                    _ => votes[p.var].other += 1,
                }
            }
        }
        for s in &b.stmts {
            match s {
                // Memory takes the bits of any type.
                Stmt::Store { addr, value: Expr::Var(_), .. } => uses(addr, &mut votes),
                _ => s.exprs().into_iter().for_each(|e| uses(e, &mut votes)),
            }
            if let Stmt::Assign(v, e, _) = s {
                let bits = match e {
                    Expr::Cast(Cast::Zext, _, _, x) => x,
                    _ => e,
                };
                let kind = match bits {
                    Expr::Cast(Cast::FloatToBits, _, size, _) => Some(*size),
                    _ => None,
                };
                definitions.insert(*v, kind);
                if kind.is_none() && !matches!(e, Expr::Load { .. } | Expr::Const(..) | Expr::Unknown(..)) {
                    votes[*v].other += 1;
                }
                if let Some(size) = kind {
                    votes[*v].size = votes[*v].size.max(size);
                    votes[*v].float += 1;
                }
            }
        }
        b.term.exprs().into_iter().for_each(|e| uses(e, &mut votes));
    }
    // Variables joined by phis change together.
    let mut group: Vec<VarId> = (0..func.vars.len()).collect();
    fn root(group: &mut [VarId], mut v: VarId) -> VarId {
        while group[v] != v {
            group[v] = group[group[v]];
            v = group[v];
        }
        v
    }
    for (a, b) in links {
        let (a, b) = (root(&mut group, a), root(&mut group, b));
        if a != b {
            group[a] = b;
            let (x, y) = (votes[a], votes[b]);
            votes[b] = Votes { float: x.float + y.float, size: x.size.max(y.size), other: x.other + y.other };
        }
    }
    let mut size_of: Vec<Option<u8>> = Vec::new();
    for v in 0..func.vars.len() {
        let r = root(&mut group, v);
        let good = votes[r].float > 0 && votes[r].other == 0 && !func.vars[v].float;
        // Values received in a vector register are floating point numbers.
        let received = func.vars[v].param.is_some()
            && matches!(func.vars[v].origin, Origin::Register(n) if (VECTOR..VECTOR_HIGH).contains(&(n as usize)));
        size_of.push(if good && func.vars[v].size >= votes[r].size {
            Some(votes[r].size)
        } else {
            (received && !func.vars[v].float && func.vars[v].size >= 4).then_some(func.vars[v].size)
        });
    }
    if size_of.iter().all(Option::is_none) {
        return false;
    }
    let bits = |v: VarId, size: u8, old: u8| {
        let b = Expr::cast(Cast::FloatToBits, size, size, Expr::Var(v));
        Expr::cast(Cast::Zext, size, old, b)
    };
    let old: Vec<u8> = func.vars.iter().map(|v| v.size).collect();
    let as_float = |e: Expr, size: u8, old: u8| {
        Expr::cast(Cast::BitsToFloat, size, size, Expr::cast(Cast::Trunc, old, size, e))
    };
    for b in &mut func.blocks {
        for p in &mut b.phis {
            let Some(size) = size_of[p.var] else { continue };
            for (_, e) in &mut p.args {
                if !matches!(e, Expr::Var(_)) {
                    let value = std::mem::replace(e, Expr::Const(0, 8));
                    *e = as_float(value, size, old[p.var]);
                }
            }
        }
        let change = |e: &mut Expr| {
            e.visit_mut(&mut |e| {
                if let Expr::Var(v) = e {
                    if let Some(size) = size_of[*v] {
                        *e = bits(*v, size, old[*v]);
                    }
                }
            })
        };
        for s in &mut b.stmts {
            s.exprs_mut().into_iter().for_each(change);
            if let Stmt::Assign(v, e, _) = s {
                if let Some(size) = size_of[*v] {
                    let value = std::mem::replace(e, Expr::Const(0, 8));
                    *e = as_float(value, size, old[*v]);
                }
            }
        }
        b.term.exprs_mut().into_iter().for_each(change);
    }
    for (v, size) in size_of.into_iter().enumerate() {
        if let Some(size) = size {
            func.vars[v].size = size;
            func.vars[v].float = true;
        }
    }
    true
}

/// Instructions that set one byte of a register keep the rest of its old value.
/// When that old value has no other use, the compiler did not mean to keep it.
fn drop_leftovers(func: &mut Func) -> bool {
    /// The old value in `(old & upper bits) | new low bits`.
    fn old_value(e: &mut Expr) -> Option<&mut Expr> {
        let Expr::Bin(Bin::Or, size, kept, low) = e else { return None };
        let Expr::Bin(Bin::And, _, old, bits) = &mut **kept else { return None };
        let from = match **low {
            Expr::Cast(Cast::Zext, from @ (1 | 2), _, _) => from,
            Expr::Const(c, _) => [1, 2].into_iter().find(|s| bits.is_const(mask(*size) & !mask(*s)) && c <= mask(*s))?,
            _ => return None,
        };
        let inner = match &**old {
            Expr::Cast(Cast::Trunc, _, _, x) => x,
            x => x,
        };
        let plain = matches!(inner, Expr::Var(_) | Expr::Unknown(..));
        (plain && bits.is_const(mask(*size) & !mask(from))).then_some(&mut **old)
    }
    let mut meant = vec![true; func.vars.len()];
    for v in 0..meant.len() {
        // Values received on entry have no definition.
        meant[v] = !matches!(func.vars[v].origin, Origin::Register(_));
    }
    for s in func.blocks.iter().flat_map(|b| &b.stmts) {
        if let Stmt::Assign(v, e, _) = s {
            meant[*v] = !matches!(e, Expr::Call(_));
        }
    }
    for p in func.blocks.iter().flat_map(|b| &b.phis) {
        meant[p.var] = true;
    }
    let mut merged = vec![0; func.vars.len()];
    let uses = func.use_counts();
    let word = func.word;
    let mut changed = false;
    let mut visit = |replace: bool, merged: &mut Vec<usize>| {
        func.for_each_expr_mut(&mut |e| {
            e.visit_mut(&mut |e| {
                let Some(old) = old_value(e) else { return };
                let mut var = None;
                old.visit(&mut |x| {
                    if let Expr::Var(v) = x {
                        var = Some(*v);
                    }
                });
                match var {
                    Some(v) if !replace => merged[v] += 1,
                    Some(v) if meant[v] || merged[v] < uses[v] => {}
                    None if !replace => {}
                    _ => {
                        *old = Expr::int(0, word);
                        changed = true;
                    }
                }
            })
        });
    };
    visit(false, &mut merged);
    visit(true, &mut merged);
    changed
}

/// Replaces variables whose upper bits are never used by smaller ones.
fn narrow(func: &mut Func) -> bool {
    let count = func.vars.len();
    let mut needed: Vec<u8> = vec![0; count];
    for (&v, &width) in &func.widths {
        needed[v] = width;
    }
    fn uses(e: &Expr, width: u8, needed: &mut [u8]) {
        match e {
            Expr::Var(v) => needed[*v] = needed[*v].max(width),
            Expr::Cast(Cast::Trunc, _, to, x) => uses(x, *to, needed),
            _ => e.children().into_iter().for_each(|c| uses(c, 8, needed)),
        }
    }
    let mut links: Vec<(VarId, VarId)> = Vec::new();
    for b in &func.blocks {
        for p in &b.phis {
            for (_, e) in &p.args {
                if let Expr::Var(v) = e {
                    links.push((p.var, *v));
                }
            }
        }
        for s in &b.stmts {
            s.exprs().into_iter().for_each(|e| uses(e, 8, &mut needed));
        }
        b.term.exprs().into_iter().for_each(|e| uses(e, 8, &mut needed));
    }
    let mut changed = true;
    while changed {
        changed = false;
        for &(p, a) in &links {
            let width = needed[p].max(needed[a]);
            if needed[p] != width || needed[a] != width {
                needed[p] = width;
                needed[a] = width;
                changed = true;
            }
        }
    }
    let old: Vec<u8> = func.vars.iter().map(|v| v.size).collect();
    let new: Vec<u8> = (0..count)
        .map(|v| if func.vars[v].float || needed[v] == 0 { old[v] } else { needed[v].min(old[v]) })
        .collect();
    if new == old {
        return false;
    }
    for b in &mut func.blocks {
        for p in &mut b.phis {
            let (to, from) = (new[p.var], old[p.var]);
            for (_, e) in &mut p.args {
                if to < from && !matches!(e, Expr::Var(_)) {
                    let value = std::mem::replace(e, Expr::Const(0, 8));
                    *e = match value {
                        Expr::Const(c, _) => Expr::int(c, to),
                        Expr::Unknown(_, tag) => Expr::Unknown(to, tag),
                        other => Expr::cast(Cast::Trunc, from, to, other),
                    };
                }
            }
        }
        let change = |e: &mut Expr| {
            e.visit_mut(&mut |e| {
                if let Expr::Var(v) = e {
                    *e = Expr::cast(Cast::Zext, new[*v], old[*v], Expr::Var(*v));
                }
            })
        };
        for s in &mut b.stmts {
            s.exprs_mut().into_iter().for_each(change);
            if let Stmt::Assign(v, e, _) = s {
                let value = std::mem::replace(e, Expr::Const(0, 8));
                *e = match value {
                    // The result of a call keeps its own size.
                    Expr::Call(mut c) if !c.float && c.size == old[*v] => {
                        c.size = new[*v];
                        Expr::Call(c)
                    }
                    other => Expr::cast(Cast::Trunc, old[*v], new[*v], other),
                };
            }
        }
        b.term.exprs_mut().into_iter().for_each(change);
    }
    for (v, var) in func.vars.iter_mut().enumerate() {
        var.size = new[v];
    }
    simplify_all(func);
    true
}

/// `switch (x - 5)` with cases 0, 1 is `switch (x)` with 5, 6.
fn count_from_value(e: &mut Expr, cases: &mut [(i64, BlockId)]) {
    let Expr::Bin(op @ (Bin::Add | Bin::Sub), size, x, c) = &*e else { return };
    let Some(c) = c.as_const() else { return };
    let shift = if *op == Bin::Add { c.wrapping_neg() } else { c };
    for case in cases.iter_mut() {
        case.0 = sign_extend((case.0 as u64).wrapping_add(shift) & mask(*size), *size);
    }
    *e = (**x).clone();
}

/// The same once the value that is compared and looked up is written there.
pub fn simplify_switches(func: &mut Func) {
    for b in &mut func.blocks {
        let Term::Switch(e, cases, _) = &mut b.term else { continue };
        while let Expr::Cast(Cast::Zext, from, _, x) = e {
            if cases.iter().any(|c| c.0 as u64 > mask(*from) >> 1) {
                break;
            }
            *e = std::mem::replace(&mut **x, Expr::Const(0, 8));
        }
        // A small part of a number has no sign.
        if let Expr::Cast(Cast::Sext, _, _, x) = e {
            if matches!(&**x, Expr::Bin(Bin::And, size, _, bits) if bits.as_const().is_some_and(|b| b <= mask(*size) >> 1)) {
                *e = std::mem::replace(&mut **x, Expr::Const(0, 8));
            }
        }
        count_from_value(e, cases);
    }
}

fn recover_switches(func: &mut Func) {
    super::dispatch::take_indexes(func);
    // Table jumps: replace the target address by the index.
    let mut tables: Vec<BlockId> = Vec::new();
    for (id, b) in func.blocks.iter_mut().enumerate() {
        if let Term::Switch(e, cases, _) = &mut b.term {
            if let Some((table, mut index)) = switch::index(e) {
                if let Some(map) = func.maps.iter().find(|m| m.table == table) {
                    // One table gives the number of the case for each value.
                    let Some((_, value)) = switch::first_table(&index).filter(|(addr, _)| *addr == map.addr) else { continue };
                    let block = |n: u8| cases.iter().find(|c| c.0 == i64::from(n)).map(|c| c.1);
                    *cases = map.cases.iter().enumerate().filter_map(|(i, n)| Some((i as i64, block(*n)?))).collect();
                    index = value;
                }
                tables.push(id);
                while let Expr::Cast(Cast::Zext | Cast::Sext, _, _, x) = index {
                    index = *x;
                }
                *e = index;
            }
            count_from_value(e, cases);
        }
    }
    // The range check before a table jump becomes the default case.
    let preds = func.predecessors();
    for b in 0..func.blocks.len() {
        let Term::Branch(Expr::Bin(Bin::ULt | Bin::ULe, ..), yes, no) = func.blocks[b].term else { continue };
        for (inner, default) in [(no, yes), (yes, no)] {
            let block = &func.blocks[inner];
            if !tables.contains(&inner) || preds[inner].len() != 1 || !block.stmts.is_empty() || !block.phis.is_empty() || inner == default {
                continue;
            }
            if let Term::Switch(e, cases, _) = &block.term {
                let values: Vec<(i64, BlockId)> = cases.iter().filter(|c| c.1 != default).copied().collect();
                let e = e.clone();
                // Phi inputs that came from the table block now come from here.
                let targets: Vec<BlockId> = values.iter().map(|c| c.1).chain([default]).collect();
                let clash = targets.iter().any(|&t| {
                    func.blocks[t].phis.iter().any(|p| {
                        let from = |x| p.args.iter().find(|a| a.0 == x).map(|a| &a.1);
                        matches!((from(b), from(inner)), (Some(x), Some(y)) if x != y)
                    })
                });
                if clash {
                    continue;
                }
                for t in targets {
                    for p in &mut func.blocks[t].phis {
                        if p.args.iter().any(|a| a.0 == b) {
                            p.args.retain(|a| a.0 != inner);
                        }
                        p.args.iter_mut().filter(|a| a.0 == inner).for_each(|a| a.0 = b);
                    }
                }
                func.blocks[b].term = Term::Switch(e, values, default);
                func.blocks[inner].term = Term::Stop;
                let from = std::mem::take(&mut func.blocks[inner].from);
                func.blocks[b].from.add(&from);
                break;
            }
        }
    }
    super::graph::remove_unreachable(func);
    super::dispatch::join(func);
    comparison_switches(func);
    super::graph::remove_unreachable(func);
}

/// Compilers turn small switches into a tree of comparisons with constants.
fn comparison_switches(func: &mut Func) {
    let dom = Dominators::new(func);
    let preds = func.predecessors();
    let test = |func: &Func, b: BlockId| -> Option<(Bin, Expr, u8, u64, BlockId, BlockId)> {
        let Term::Branch(Expr::Bin(op, size, x, c), yes, no) = &func.blocks[b].term else { return None };
        if !matches!(op, Bin::Eq | Bin::Ne | Bin::SLt | Bin::SLe | Bin::ULt | Bin::ULe) {
            return None;
        }
        let c_side = &**c;
        match (&**x, &**c) {
            (Expr::Var(_) | Expr::Cast(..), Expr::Const(c, _)) if x.nodes() <= 2 => {
                Some((*op, (**x).clone(), *size, *c, *yes, *no))
            }
            (Expr::Const(c, _), Expr::Var(_) | Expr::Cast(..)) if c_side.nodes() <= 2 => {
                // c < x is the opposite of x <= c.
                let (op, yes, no) = match op {
                    Bin::SLt => (Bin::SLe, no, yes),
                    Bin::SLe => (Bin::SLt, no, yes),
                    Bin::ULt => (Bin::ULe, no, yes),
                    Bin::ULe => (Bin::ULt, no, yes),
                    _ => (*op, yes, no),
                };
                match &func.blocks[b].term {
                    Term::Branch(Expr::Bin(_, _, _, v), ..) => Some((op, (**v).clone(), *size, *c, *yes, *no)),
                    _ => None,
                }
            }
            _ => None,
        }
    };
    let mut absorbed = vec![false; func.blocks.len()];
    for root in dom.order.clone() {
        if absorbed[root] {
            continue;
        }
        let Some((_, subject, size, ..)) = test(func, root) else { continue };
        // Walk the tree, keeping the range of values that reaches each block.
        let bits = u32::from(size) * 8;
        let (low, high) = (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1);
        let mut leaves: Vec<(BlockId, BlockId, i128, i128, Vec<i128>)> = Vec::new();
        let mut inner = Vec::new();
        let mut equalities = 0;
        let mut stack = vec![(root, root, low, high, Vec::new())];
        while let Some((from, b, lo, hi, holes)) = stack.pop() {
            if lo > hi {
                continue;
            }
            // Look through blocks that only jump. Some jump to each other for ever.
            let mut b = b;
            for _ in 0..func.blocks.len() {
                let Block { stmts, phis, term: Term::Jump(t), .. } = &func.blocks[b] else { break };
                if !stmts.is_empty() || !phis.is_empty() || !func.blocks[*t].phis.is_empty() || *t == b {
                    break;
                }
                b = *t;
                if b == root {
                    break;
                }
            }
            let usable = !inner.contains(&b) && (b == root || (preds[b].len() == 1 && func.blocks[b].stmts.is_empty() && func.blocks[b].phis.is_empty()));
            let step = test(func, b).filter(|t| usable && t.1 == subject && t.2 == size);
            let Some((op, _, _, c, yes, no)) = step else {
                leaves.push((from, b, lo, hi, holes));
                continue;
            };
            inner.push(b);
            let c = i128::from(sign_extend(c, size));
            let split = |below: i128| ((lo, hi.min(below)), (lo.max(below + 1), hi));
            match op {
                Bin::Eq | Bin::Ne => {
                    equalities += 1;
                    let (same, other) = if op == Bin::Eq { (yes, no) } else { (no, yes) };
                    if c >= lo && c <= hi && !holes.contains(&c) {
                        stack.push((b, same, c, c, Vec::new()));
                    }
                    let mut rest = holes.clone();
                    rest.push(c);
                    let (mut lo, mut hi) = (lo, hi);
                    while rest.contains(&lo) {
                        lo += 1;
                    }
                    while rest.contains(&hi) {
                        hi -= 1;
                    }
                    stack.push((b, other, lo, hi, rest));
                }
                Bin::SLt | Bin::SLe => {
                    let (a, z) = split(if op == Bin::SLe { c } else { c - 1 });
                    stack.push((b, yes, a.0, a.1, holes.clone()));
                    stack.push((b, no, z.0, z.1, holes));
                }
                // Unsigned: `x <= c` means 0 <= x <= c when c is not negative.
                Bin::ULt | Bin::ULe if c >= 0 && lo >= 0 => {
                    let (a, z) = split(if op == Bin::ULe { c } else { c - 1 });
                    stack.push((b, yes, a.0, a.1, holes.clone()));
                    stack.push((b, no, z.0, z.1, holes));
                }
                _ => {
                    leaves.push((from, b, lo, hi, holes));
                    inner.pop();
                }
            }
        }
        let small = |l: &(BlockId, BlockId, i128, i128, Vec<i128>)| l.3 - l.2 < 16;
        let mut default = None;
        let mut fine = true;
        for l in leaves.iter().filter(|l| !small(l)) {
            fine &= default.is_none_or(|d| d == l.1);
            default = Some(l.1);
        }
        let Some(default) = default.filter(|_| fine) else { continue };
        // Every phi must receive one value whatever the path through the tree.
        let one_value = leaves.iter().all(|l| {
            func.blocks[l.1].phis.iter().all(|p| {
                let mut values = p.args.iter().filter(|a| inner.contains(&a.0)).map(|a| &a.1);
                let first = values.next();
                values.all(|v| Some(v) == first)
            })
        });
        if !one_value {
            continue;
        }
        let mut cases: Vec<(i64, BlockId)> = Vec::new();
        for l in leaves.iter().filter(|l| l.1 != default && small(l)) {
            for v in l.2..=l.3 {
                if !l.4.contains(&v) {
                    cases.push((v as i64, l.1));
                }
            }
        }
        // A few comparisons in a row can also be plain `if` statements.
        if equalities < 3 && (equalities < 2 || inner.len() < 4 || cases.len() < 3) || inner.len() < 3 {
            continue;
        }
        cases.sort_unstable();
        for l in &leaves {
            for p in &mut func.blocks[l.1].phis {
                let value = p.args.iter().find(|a| inner.contains(&a.0)).cloned();
                p.args.retain(|a| !inner.contains(&a.0));
                if let Some((_, e)) = value {
                    p.args.push((root, e));
                }
            }
        }
        for &b in &inner {
            absorbed[b] = true;
            if b != root {
                func.blocks[b].term = Term::Stop;
                let from = std::mem::take(&mut func.blocks[b].from);
                func.blocks[root].from.add(&from);
            }
        }
        func.blocks[root].term = Term::Switch(subject, cases, default);
    }
}

/// Moves `y = x + 1` after the last use of `x` when both are the same source
/// variable, so that they can share one name. Runs in SSA form.
pub fn sink_updates(func: &mut Func) {
    let vars = &func.vars;
    let mut partner: BTreeMap<VarId, Vec<VarId>> = BTreeMap::new();
    for p in func.blocks.iter().flat_map(|b| &b.phis) {
        for (_, e) in &p.args {
            if let Expr::Var(v) = e {
                partner.entry(*v).or_default().push(p.var);
            }
        }
    }
    let related = |v: VarId, w: VarId| {
        let slot = matches!(vars[v].origin, Origin::StackSlot(_)) && vars[v].origin == vars[w].origin;
        slot || partner.get(&v).is_some_and(|p| p.contains(&w))
    };
    for b in &mut func.blocks {
        for i in (0..b.stmts.len()).rev() {
            let Stmt::Assign(v, e, _) = &b.stmts[i] else { continue };
            let v = *v;
            if e.reads_memory() || e.has_call() {
                continue;
            }
            let mut old = Vec::new();
            e.visit(&mut |e| {
                if let Expr::Var(w) = e {
                    if *w != v && related(v, *w) {
                        old.push(*w);
                    }
                }
            });
            let mentions = |s: &Stmt, v: VarId| s.exprs().into_iter().any(|e| e.any(&mut |e| *e == Expr::Var(v)));
            let end = (i + 1..b.stmts.len()).find(|&j| mentions(&b.stmts[j], v)).unwrap_or(b.stmts.len());
            let last = (i + 1..end).rev().find(|&j| old.iter().any(|&w| mentions(&b.stmts[j], w)));
            if let Some(last) = last {
                let s = b.stmts.remove(i);
                b.stmts.insert(last, s);
            }
        }
    }
    // `y = x + 1; if (x == 5) break; x = y;` becomes `if (x == 5) break; x = x + 1;`.
    let preds = func.predecessors();
    let counts = func.use_counts();
    let mut only_edge: BTreeMap<VarId, Vec<BlockId>> = BTreeMap::new();
    for p in func.blocks.iter().flat_map(|b| &b.phis) {
        for (from, e) in &p.args {
            if let Expr::Var(v) = e {
                only_edge.entry(*v).or_default().push(*from);
            }
        }
    }
    for b in 0..func.blocks.len() {
        if func.blocks[b].term.targets().len() < 2 {
            continue;
        }
        for i in (0..func.blocks[b].stmts.len()).rev() {
            let Stmt::Assign(v, e, _) = &func.blocks[b].stmts[i] else { continue };
            if e.reads_memory() || e.has_call() {
                continue;
            }
            let Some(edges) = only_edge.get(v) else { continue };
            let to = edges[0];
            if edges.len() == counts[*v] && edges.iter().all(|&x| x == to) && preds[to] == [b] {
                let s = func.blocks[b].stmts.remove(i);
                func.blocks[to].stmts.insert(0, s);
            }
        }
    }
}

/// `if (p + 1 == end) break; p = p + 1;` becomes `p = p + 1; if (p == end) break;`,
/// which reads as `do ... while`. Runs after SSA form is gone.
pub fn advance_before_test(func: &mut Func) {
    let preds = func.predecessors();
    let live = super::graph::live_in(func);
    for step in 0..func.blocks.len() {
        let ([test], [Stmt::Assign(v, next, _)], Term::Jump(_)) =
            (&preds[step][..], &func.blocks[step].stmts[..], &func.blocks[step].term)
        else {
            continue;
        };
        let (test, v, next) = (*test, *v, next.clone());
        let old = |e: &Expr| *e == Expr::Var(v);
        let Term::Branch(c, yes, no) = &func.blocks[test].term else { continue };
        let exit = if *yes == step { *no } else { *yes };
        if exit == step || next.has_call() || next.reads_memory() || !next.any(&mut |e| old(e)) || !c.any(&mut |e| *e == next) {
            continue;
        }
        // Every use of the old value must be part of the new one.
        let advance = |e: &Expr| {
            let mut e = e.clone();
            // The mark keeps the new value apart from uses of the old one.
            e.visit_mut(&mut |e| {
                if *e == next {
                    *e = Expr::Unknown(1, u64::MAX);
                }
            });
            if e.any(&mut |e| old(e)) {
                return None;
            }
            e.visit_mut(&mut |e| {
                if *e == Expr::Unknown(1, u64::MAX) {
                    *e = Expr::Var(v);
                }
            });
            Some(e)
        };
        let Some(c) = advance(c) else { continue };
        let mut after = None;
        if live[exit].get(v) {
            // The code after the loop can only follow when it is short.
            let block = &func.blocks[exit];
            let assigned = block.stmts.iter().any(|s| matches!(s, Stmt::Assign(x, _, _) if *x == v));
            let kept = block.term.targets().iter().any(|&t| live[t].get(v));
            if preds[exit].len() != 1 || assigned || kept {
                continue;
            }
            let mut block = block.clone();
            let mut complete = true;
            for e in block.stmts.iter_mut().flat_map(|s| s.exprs_mut()).chain(block.term.exprs_mut()) {
                match advance(e) {
                    Some(new) => *e = new,
                    None => complete = false,
                }
            }
            if !complete {
                continue;
            }
            after = Some(block);
        }
        if let Some(block) = after {
            func.blocks[exit] = block;
        }
        if let Term::Branch(old, ..) = &mut func.blocks[test].term {
            *old = c;
        }
        let s = func.blocks[step].stmts.remove(0);
        func.blocks[test].stmts.push(s);
    }
}

/// Copies small blocks that return into the blocks that jump to them, so that
/// early returns read as such. Runs after SSA form is gone.
pub fn duplicate_returns(func: &mut Func) {
    for _ in 0..3 {
        let preds = func.predecessors();
        let mut changed = false;
        for b in 0..func.blocks.len() {
            let small = func.blocks[b].stmts.is_empty() && matches!(func.blocks[b].term, Term::Return(_));
            if !small || preds[b].len() < 2 {
                continue;
            }
            for &p in &preds[b] {
                if matches!(func.blocks[p].term, Term::Jump(_)) && p != b {
                    // Only worth it when the block computed the result.
                    let term = func.blocks[b].term.clone();
                    let Term::Return(values) = &term else { continue };
                    let last = func.blocks[p].stmts.last();
                    let sets = matches!((last, values.first()), (Some(Stmt::Assign(v, _, _)), Some(Expr::Var(r))) if v == r);
                    if sets {
                        let Some(Stmt::Assign(_, value, from)) = func.blocks[p].stmts.pop() else { continue };
                        func.blocks[p].term = Term::Return(vec![value]);
                        func.blocks[p].from.add(&from);
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
        super::graph::remove_unreachable(func);
    }
}

/// Follows a condition through a variable that only carries it to a later
/// test: `t = 0; if (a) t = b; if (t) ...`. Runs after SSA form is gone.
pub fn thread_conditions(func: &mut Func) {
    let counts = func.use_counts();
    for b in 0..func.blocks.len() {
        if !func.blocks[b].stmts.is_empty() {
            continue;
        }
        let Term::Branch(c, yes, no) = func.blocks[b].term.clone() else { continue };
        let mut used = Vec::new();
        c.visit(&mut |e| {
            if let Expr::Var(v) = e {
                used.push(*v);
            }
        });
        let [v] = used[..] else { continue };
        // A flag of the source program stays; only compiler temporaries go.
        let source_variable = func.vars[v].param.is_some() || matches!(func.vars[v].origin, Origin::StackSlot(_));
        if counts[v] != 1 || source_variable || yes == b || no == b {
            continue;
        }
        let shape = Func { addr: func.addr, word: func.word, blocks: Vec::new(), vars: func.vars.clone(), bottom: func.bottom, starts: func.starts.clone(), named: BTreeSet::new(), widths: BTreeMap::new(), inputs: BTreeMap::new(), maps: Vec::new(), loose: func.loose, methods: BTreeSet::new(), caught: Vec::new(), passed: Default::default() };
        for p in 0..func.blocks.len() {
            if !matches!(func.blocks[p].term, Term::Jump(t) if t == b) {
                continue;
            }
            let last = func.blocks[p].stmts.iter().rposition(|s| matches!(s, Stmt::Assign(x, _, _) if *x == v));
            let Some(i) = last else { continue };
            let Stmt::Assign(_, value, _) = &func.blocks[p].stmts[i] else { continue };
            let alone = i + 1 == func.blocks[p].stmts.len();
            if !(alone || value.as_const().is_some()) {
                continue;
            }
            let mut test = c.clone();
            let value = value.clone();
            test.visit_mut(&mut |e| {
                if *e == Expr::Var(v) {
                    *e = value.clone();
                }
            });
            simplify(&mut test, &shape);
            let from = func.blocks[p].stmts.remove(i).origins().with(&func.blocks[b].from);
            func.blocks[p].from.add(&from);
            func.blocks[p].term = match test.as_const() {
                Some(0) => Term::Jump(no),
                Some(_) => Term::Jump(yes),
                None => Term::Branch(test, yes, no),
            };
        }
    }
    super::graph::remove_unreachable(func);
}

/// Joins blocks and conditions. Runs after SSA form is gone.
pub fn merge_blocks(func: &mut Func) {
    super::graph::remove_unreachable(func);
    loop {
        let mut changed = false;
        // Skip empty blocks.
        for b in 0..func.blocks.len() {
            let mut term = std::mem::replace(&mut func.blocks[b].term, Term::Stop);
            for t in term.targets_mut() {
                let mut hops = 0;
                while let Block { stmts, term: Term::Jump(next), .. } = &func.blocks[*t] {
                    if !stmts.is_empty() || *next == *t || hops > 50 || *t == b {
                        break;
                    }
                    *t = *next;
                    hops += 1;
                    changed = true;
                }
            }
            if let Term::Branch(c, yes, no) = &term {
                if yes == no && !c.has_call() {
                    term = Term::Jump(*yes);
                    changed = true;
                }
            }
            func.blocks[b].term = term;
        }
        super::graph::remove_unreachable(func);
        let preds = func.predecessors();
        for b in 0..func.blocks.len() {
            // A block and its only successor.
            while let Term::Jump(t) = func.blocks[b].term {
                if t == b || t == 0 || preds[t].len() != 1 {
                    break;
                }
                let next = std::mem::replace(&mut func.blocks[t].term, Term::Stop);
                let stmts = std::mem::take(&mut func.blocks[t].stmts);
                func.blocks[b].stmts.extend(stmts);
                func.blocks[b].term = next;
                func.blocks[b].from = std::mem::take(&mut func.blocks[t].from);
                changed = true;
            }
            // `if (a) if (b) x` is `if (a && b) x`.
            let Term::Branch(first, yes, no) = func.blocks[b].term.clone() else { continue };
            for (inner, shared, on_yes) in [(yes, no, true), (no, yes, false)] {
                if inner == b || inner == 0 || preds[inner].len() != 1 || !func.blocks[inner].stmts.is_empty() {
                    continue;
                }
                let Term::Branch(second, yes2, no2) = func.blocks[inner].term.clone() else { continue };
                if first.nodes() + second.nodes() > MAX_INLINE + 10 {
                    continue;
                }
                let both = |op, a: Expr, b: Expr| Expr::bin(op, 1, a, b);
                let not = super::simplify::not;
                let term = if on_yes && no2 == shared {
                    Term::Branch(both(Bin::LogAnd, first.clone(), second), yes2, no2)
                } else if on_yes && yes2 == shared {
                    Term::Branch(both(Bin::LogOr, not(&first), second), yes2, no2)
                } else if !on_yes && yes2 == shared {
                    Term::Branch(both(Bin::LogOr, first.clone(), second), yes2, no2)
                } else if !on_yes && no2 == shared {
                    Term::Branch(both(Bin::LogAnd, not(&first), second), yes2, no2)
                } else {
                    continue;
                };
                func.blocks[b].term = term;
                func.blocks[inner].term = Term::Stop;
                let from = std::mem::take(&mut func.blocks[inner].from);
                func.blocks[b].from.add(&from);
                changed = true;
                break;
            }
        }
        super::graph::remove_unreachable(func);
        if !changed {
            break;
        }
    }
}

/// In 32-bit code, `table[x - 1]` is one access from an address before the
/// table. A test such as `x - 1 <= 6` shows where the table really starts.
pub fn restore_table_starts(func: &mut Func, may_move: &dyn Fn(u64, u64) -> bool) {
    let mut starts: BTreeMap<VarId, u64> = BTreeMap::new();
    func.for_each_expr(&mut |e| {
        e.visit(&mut |e| {
            if let Expr::Bin(Bin::ULt | Bin::ULe, 4, a, b) = e {
                for (x, limit) in [(a, b), (b, a)] {
                    let Expr::Bin(Bin::Sub, 4, v, c) = &**x else { continue };
                    if let (Expr::Var(v), Some(c), Some(_)) = (&**v, c.as_const(), limit.as_const()) {
                        starts.insert(*v, c);
                    }
                }
            }
        })
    });
    func.for_each_expr_mut(&mut |e| {
        e.visit_mut(&mut |e| {
            let Expr::Bin(Bin::Add, 4, base, scaled) = e else { return };
            let Expr::Addr(k) = **base else { return };
            let (x, scale) = match &**scaled {
                Expr::Bin(Bin::Mul, 4, x, s) => (&**x, s.as_const().unwrap_or(0)),
                x => (x, 1),
            };
            let Expr::Var(v) = x else { return };
            let Some(&first) = starts.get(v).filter(|_| scale > 0) else { return };
            let start = k.wrapping_add(first.wrapping_mul(scale)) & mask(4);
            if !may_move(k, start) {
                return;
            }
            let index = Expr::bin(Bin::Sub, 4, x.clone(), Expr::int(first, 4));
            let offset = if scale == 1 { index } else { Expr::bin(Bin::Mul, 4, index, Expr::int(scale, 4)) };
            *e = Expr::bin(Bin::Add, 4, Expr::Addr(start), offset);
        })
    });
}
