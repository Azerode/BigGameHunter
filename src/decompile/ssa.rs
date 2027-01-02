//! Static single assignment form: every variable gets exactly one definition.

use super::graph::*;
use super::ir::*;
use super::sources::{Sources, Walk};
use std::collections::{BTreeMap, BTreeSet};

/// When several blocks set the flags for one test, each of them gets its own
/// test, and the results are merged instead of the flags.
pub fn split_flags(func: &mut Func) {
    let is_flags = |func: &Func, v: VarId| matches!(func.vars[v].origin, Origin::Register(n) if usize::from(n) == FLAGS);
    let mut results: BTreeMap<(VarId, u8), VarId> = BTreeMap::new();
    loop {
        let merged: BTreeMap<VarId, (BlockId, usize)> = func
            .blocks
            .iter()
            .enumerate()
            .flat_map(|(b, block)| block.phis.iter().enumerate().map(move |(i, p)| (p.var, (b, i))))
            .filter(|p| is_flags(func, p.0))
            .collect();
        let mut new: Vec<(VarId, u8, VarId)> = Vec::new();
        let mut count = func.vars.len();
        func.for_each_expr_mut(&mut |e| {
            e.visit_mut(&mut |e| {
                let Expr::Cond(code, flags) = e else { return };
                let Expr::Var(v) = **flags else { return };
                if merged.contains_key(&v) {
                    let result = *results.entry((v, *code)).or_insert_with(|| {
                        new.push((v, *code, count));
                        count += 1;
                        count - 1
                    });
                    *e = Expr::Var(result);
                }
            })
        });
        if new.is_empty() {
            return;
        }
        // The new tests may read flags that were merged as well.
        new.iter().for_each(|_| {
            func.new_var(1, Origin::Temp);
        });
        for (v, code, result) in new {
            let (b, i) = merged[&v];
            let mut args = func.blocks[b].phis[i].args.clone();
            for (from, e) in &mut args {
                let test = func.new_var(1, Origin::Temp);
                func.blocks[*from].stmts.push(Stmt::Assign(test, Expr::Cond(code, Box::new(e.clone())), Origins::default()));
                *e = Expr::Var(test);
            }
            func.blocks[b].phis.push(Phi { var: result, args });
        }
    }
}

/// Rewrites registers and stack slots. Returns the variables that hold the
/// value a location had when the function started.
pub fn construct(func: &mut Func, sources: &Sources) -> BTreeMap<VarId, VarId> {
    remove_unreachable(func);
    // The entry must have no predecessor, so that it can hold no phi.
    if func.blocks.iter().any(|b| b.term.targets().contains(&0)) {
        let copy = func.blocks[0].clone();
        func.blocks.push(copy);
        let moved = func.blocks.len() - 1;
        for b in &mut func.blocks {
            b.term.targets_mut().into_iter().filter(|t| **t == 0).for_each(|t| *t = moved);
        }
        func.blocks[0].stmts.clear();
        func.blocks[0].term = Term::Jump(moved);
    }
    let originals = func.vars.len();
    let versioned = |func: &Func, v: VarId| {
        v < LOCATIONS || matches!(func.vars[v].origin, Origin::StackSlot(_))
    };
    let dom = Dominators::new(func);
    let preds = func.predecessors();
    let live = live_in(func);

    // Dominance frontiers.
    let mut frontier: Vec<Vec<BlockId>> = vec![Vec::new(); func.blocks.len()];
    for b in 0..func.blocks.len() {
        if preds[b].len() < 2 {
            continue;
        }
        for &p in &preds[b] {
            let mut at = p;
            while at != dom.idom[b] {
                if !frontier[at].contains(&b) {
                    frontier[at].push(b);
                }
                at = dom.idom[at];
            }
        }
    }

    let mut definitions: BTreeMap<VarId, Vec<BlockId>> = BTreeMap::new();
    for (id, b) in func.blocks.iter().enumerate() {
        for s in &b.stmts {
            if let Stmt::Assign(v, _, _) = s {
                if versioned(func, *v) {
                    definitions.entry(*v).or_default().push(id);
                }
            }
        }
    }
    let mut phis: Vec<Vec<VarId>> = vec![Vec::new(); func.blocks.len()];
    for (&v, blocks) in &definitions {
        let mut queue = blocks.clone();
        let mut done: BTreeSet<BlockId> = BTreeSet::new();
        while let Some(b) = queue.pop() {
            for &f in &frontier[b] {
                if live[f].get(v) && done.insert(f) {
                    phis[f].push(v);
                    queue.push(f);
                }
            }
        }
    }

    // Renaming, walking down the dominator tree.
    let spots = sources.spots(func);
    let mut entries: BTreeMap<VarId, VarId> = BTreeMap::new();
    let mut current: BTreeMap<VarId, Vec<VarId>> = BTreeMap::new();
    let mut original: Vec<Vec<VarId>> = vec![Vec::new(); func.blocks.len()];
    enum Step {
        Enter(BlockId),
        Leave(Vec<VarId>),
    }
    let fresh = |func: &mut Func, v: VarId| {
        let var = func.vars[v].clone();
        func.vars.push(var);
        func.vars.len() - 1
    };
    // Phi results need their variables before any edge is visited.
    for b in 0..func.blocks.len() {
        for &v in &phis[b] {
            let var = fresh(func, v);
            func.blocks[b].phis.push(Phi { var, args: Vec::new() });
            original[b].push(v);
        }
    }
    let mut steps = vec![Step::Enter(0)];
    while let Some(step) = steps.pop() {
        let b = match step {
            Step::Enter(b) => b,
            Step::Leave(pushed) => {
                for v in pushed {
                    current.entry(v).or_default().pop();
                }
                continue;
            }
        };
        let mut pushed = Vec::new();
        for (i, &v) in original[b].iter().enumerate() {
            current.entry(v).or_default().push(func.blocks[b].phis[i].var);
            pushed.push(v);
        }
        let mut lookup = |func: &mut Func, current: &BTreeMap<VarId, Vec<VarId>>, v: VarId| -> VarId {
            if let Some(&top) = current.get(&v).and_then(|s| s.last()) {
                return top;
            }
            *entries.entry(v).or_insert_with(|| {
                func.vars.push(func.vars[v].clone());
                func.vars.len() - 1
            })
        };
        let mut walk = Walk::start(&spots, func, func.blocks[b].addr, &current);
        let mut stmts = std::mem::take(&mut func.blocks[b].stmts);
        let renamed = |func: &Func, v: VarId| v < originals && versioned(func, v);
        for s in &mut stmts {
            if let Some(&at) = s.addresses().first() {
                walk.reach(func, at, &current);
            }
            for e in s.exprs_mut() {
                e.visit_mut(&mut |e| {
                    if let Expr::Var(v) = e {
                        if renamed(func, *v) {
                            *v = lookup(func, &current, *v);
                        }
                    }
                });
            }
            if let Stmt::Assign(v, _, _) = s {
                if renamed(func, *v) {
                    let new = fresh(func, *v);
                    current.entry(*v).or_default().push(new);
                    pushed.push(*v);
                    walk.wrote(*v);
                    *v = new;
                }
            }
        }
        if let Some(&at) = func.blocks[b].from.addresses().first() {
            walk.reach(func, at, &current);
        }
        func.blocks[b].stmts = stmts;
        let mut term = std::mem::replace(&mut func.blocks[b].term, Term::Stop);
        for e in term.exprs_mut() {
            e.visit_mut(&mut |e| {
                if let Expr::Var(v) = e {
                    if renamed(func, *v) {
                        *v = lookup(func, &current, *v);
                    }
                }
            });
        }
        for t in term.targets() {
            for i in 0..original[t].len() {
                let value = lookup(func, &current, original[t][i]);
                func.blocks[t].phis[i].args.push((b, Expr::Var(value)));
            }
        }
        func.blocks[b].term = term;
        steps.push(Step::Leave(pushed));
        steps.extend(dom.children[b].iter().rev().map(|&c| Step::Enter(c)));
    }
    spots.received(func, &entries);
    super::sources::follow_copies(func, &entries);
    entries
}

/// Turns the function back into ordinary code with assignments instead of phis.
/// Expects `split_critical_edges` to have run.
pub fn destruct(func: &mut Func) {
    let live = live_in(func);

    // Only variables that may share a name need interference information.
    let mut related: Vec<bool> = vec![false; func.vars.len()];
    for b in &func.blocks {
        for p in &b.phis {
            related[p.var] = true;
            for (_, e) in &p.args {
                if let Expr::Var(v) = e {
                    related[*v] = true;
                }
            }
        }
    }
    for (v, var) in func.vars.iter().enumerate() {
        related[v] |= var.source.is_some() || matches!(var.origin, Origin::StackSlot(_) | Origin::Named(_));
    }
    let mut conflicts: BTreeMap<VarId, BTreeSet<VarId>> = BTreeMap::new();
    let mut conflict = |a: VarId, b: VarId| {
        if a != b {
            conflicts.entry(a).or_default().insert(b);
            conflicts.entry(b).or_default().insert(a);
        }
    };
    // Values present at the start are all defined together. There can be
    // thousands of them, too many to note each pair.
    let mut start = Bits::new(func.vars.len());
    let mut defined: Vec<bool> = vec![false; func.vars.len()];
    for b in 0..func.blocks.len() {
        let mut now = live_out(func, b, &live);
        for s in func.blocks[b].stmts.iter().rev() {
            if let Stmt::Assign(v, _, _) = s {
                defined[*v] = true;
                if related[*v] {
                    now.ones().filter(|&o| related[o]).for_each(|o| conflict(*v, o));
                }
            }
            step_back(s, &mut now);
        }
        for (i, p) in func.blocks[b].phis.iter().enumerate() {
            defined[p.var] = true;
            now.ones().filter(|&o| related[o]).for_each(|o| conflict(p.var, o));
            for q in &func.blocks[b].phis[i + 1..] {
                conflict(p.var, q.var);
            }
        }
        if b == 0 {
            start = now;
        }
    }

    // Merge variables connected by phis when they are never alive together.
    let mut class: Vec<VarId> = (0..func.vars.len()).collect();
    let mut members: BTreeMap<VarId, Vec<VarId>> = BTreeMap::new();
    let mut sources: Vec<Option<Named>> = func.vars.iter().map(|v| v.source).collect();
    let mut merge = |func: &Func, class: &mut Vec<VarId>, x: VarId, y: VarId| -> bool {
        let (a, b) = (class[x], class[y]);
        if a == b {
            return true;
        }
        if func.vars[a].size != func.vars[b].size || func.vars[a].float != func.vars[b].float {
            return false;
        }
        // Two variables of the function stay apart. The parameters of a function
        // copied inside it are other names for the same values.
        let own = |v: VarId| sources[v].filter(|s| s.own);
        if own(a).is_some() && own(b).is_some() && own(a) != own(b) {
            return false;
        }
        let source = own(a).or(own(b)).or(sources[a]).or(sources[b]);
        let list = |m: &BTreeMap<VarId, Vec<VarId>>, v| m.get(&v).cloned().unwrap_or_else(|| vec![v]);
        let (left, right) = (list(&members, a), list(&members, b));
        let right_set: BTreeSet<VarId> = right.iter().copied().collect();
        let clash = [&left, &right].iter().all(|m| m.iter().any(|v| start.get(*v))) || left.iter().any(|l| {
            conflicts.get(l).is_some_and(|c| {
                if c.len() < right.len() { c.iter().any(|x| right_set.contains(x)) } else { right.iter().any(|x| c.contains(x)) }
            })
        });
        if clash {
            return false;
        }
        for &v in &right {
            class[v] = a;
        }
        members.entry(a).or_insert(left).extend(right);
        members.remove(&b);
        sources[a] = source;
        true
    };
    // Same stack slot first: these are versions of one source variable.
    for pass in 0..3 {
        for b in 0..func.blocks.len() {
            for p in 0..func.blocks[b].phis.len() {
                let phi = func.blocks[b].phis[p].clone();
                for (_, e) in &phi.args {
                    if let Expr::Var(v) = e {
                        let (x, y) = (&func.vars[*v], &func.vars[phi.var]);
                        let closest = match () {
                            () if x.source.is_some() && x.source == y.source => 0,
                            () if x.origin == y.origin => 1,
                            () => 2,
                        };
                        if closest == pass {
                            merge(func, &mut class, phi.var, *v);
                        }
                    }
                }
            }
        }
    }
    let mut slots: BTreeMap<i64, Vec<VarId>> = BTreeMap::new();
    let used = func.use_counts();
    for (v, var) in func.vars.iter().enumerate() {
        if let Origin::StackSlot(k) | Origin::Named(k) = var.origin {
            if defined[v] || used[v] > 0 {
                slots.entry(k).or_default().push(v);
            }
        }
    }
    let mut same: BTreeMap<Named, Vec<VarId>> = BTreeMap::new();
    for (v, var) in func.vars.iter().enumerate() {
        if let Some(s) = var.source.filter(|_| defined[v] || used[v] > 0) {
            same.entry(s).or_default().push(v);
        }
    }
    for list in slots.values().chain(same.values()) {
        for (i, &x) in list.iter().enumerate().take(64) {
            for &y in list[i + 1..].iter().take(64) {
                merge(func, &mut class, x, y);
            }
        }
    }

    // Name each class after the member that says most about it.
    let mut best: BTreeMap<VarId, (u8, VarId)> = BTreeMap::new();
    for v in 0..func.vars.len() {
        let rank = match (func.vars[v].param, func.vars[v].origin) {
            (Some(_), _) => 0,
            (_, Origin::StackSlot(_) | Origin::Named(_)) => 1,
            (_, Origin::Register(_)) => 2,
            _ => 3,
        };
        let entry = best.entry(class[v]).or_insert((rank, v));
        *entry = (*entry).min((rank, v));
    }
    for (class, (_, v)) in &best {
        func.vars[*v].source = sources[*class];
    }
    let name = |v: VarId| best[&class[v]].1;

    func.for_each_expr_mut(&mut |e| {
        e.visit_mut(&mut |e| {
            if let Expr::Var(v) = e {
                *v = name(*v);
            }
        })
    });
    let mut edges: BTreeMap<BlockId, Vec<(VarId, Expr, Origins)>> = BTreeMap::new();
    let addresses: Vec<u64> = func.blocks.iter().map(|b| b.addr).collect();
    for b in &mut func.blocks {
        for s in &mut b.stmts {
            if let Stmt::Assign(v, _, _) = s {
                *v = name(*v);
            }
        }
        for p in b.phis.drain(..) {
            let var = name(p.var);
            for (from, e) in p.args {
                if e != Expr::Var(var) {
                    let origins = func.inputs.get(&(p.var, addresses[from])).cloned().unwrap_or_default();
                    edges.entry(from).or_default().push((var, e, origins));
                }
            }
        }
        b.stmts.retain(|s| !matches!(s, Stmt::Assign(v, Expr::Var(w), _) if v == w));
    }
    for (b, copies) in edges {
        let stmts = sequence(func, copies);
        func.blocks[b].stmts.extend(stmts);
    }
}

/// Orders assignments that happen at the same time.
fn sequence(func: &mut Func, mut copies: Vec<(VarId, Expr, Origins)>) -> Vec<Stmt> {
    let mut out = Vec::new();
    // An undetermined value does not need an assignment.
    copies.retain(|c| !matches!(c.1, Expr::Unknown(..)));
    while !copies.is_empty() {
        let reads = |e: &Expr, v: VarId| e.any(&mut |e| *e == Expr::Var(v));
        let free = (0..copies.len()).find(|&i| {
            let v = copies[i].0;
            copies.iter().enumerate().all(|(j, c)| j == i || !reads(&c.1, v))
        });
        match free {
            Some(i) => {
                let (v, e, from) = copies.remove(i);
                out.push(Stmt::Assign(v, e, from));
            }
            None => {
                // A cycle such as a swap: keep one value aside.
                let v = copies[0].0;
                let var = Var { origin: Origin::Temp, param: None, ..func.vars[v].clone() };
                func.vars.push(var);
                let saved = func.vars.len() - 1;
                out.push(Stmt::Assign(saved, Expr::Var(v), Origins::default()));
                for c in &mut copies {
                    c.1.visit_mut(&mut |e| {
                        if *e == Expr::Var(v) {
                            *e = Expr::Var(saved);
                        }
                    });
                }
            }
        }
    }
    out
}

/// Gives every edge from a branch to a join a block of its own.
pub fn split_critical_edges(func: &mut Func) {
    let preds = func.predecessors();
    for b in 0..func.blocks.len() {
        if func.blocks[b].term.targets().len() < 2 {
            continue;
        }
        for t in func.blocks[b].term.targets() {
            if preds[t].len() < 2 || func.blocks[t].phis.is_empty() {
                continue;
            }
            let middle = func.blocks.len();
            let addr = func.blocks[t].addr;
            func.blocks.push(Block { addr, phis: Vec::new(), stmts: Vec::new(), term: Term::Jump(t), from: Origins::default() });
            func.blocks[b].term.targets_mut().into_iter().filter(|x| **x == t).for_each(|x| *x = middle);
            let before = func.blocks[b].addr;
            for p in &mut func.blocks[t].phis {
                if let Some(from) = func.inputs.get(&(p.var, before)).cloned() {
                    func.inputs.entry((p.var, addr)).or_default().add(&from);
                }
                p.args.iter_mut().filter(|a| a.0 == b).for_each(|a| a.0 = middle);
            }
        }
    }
}
