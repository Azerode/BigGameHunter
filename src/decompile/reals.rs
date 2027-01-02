//! Calls through a pointer that return a floating point number. Nothing tells it
//! but the code after the call, which reads the register for such results.

use super::ir::*;
use std::collections::{BTreeMap, BTreeSet};

/// Whether an operation reads its operands as floating point numbers.
fn takes_floats(e: &Expr) -> bool {
    match e {
        Expr::Un(op, ..) => op.is_float(),
        Expr::Bin(op, ..) => op.is_float(),
        Expr::Cast(kind, ..) => matches!(kind, Cast::FloatToBits | Cast::FloatToFloat | Cast::FloatToInt | Cast::FloatToUInt | Cast::FloatRound),
        _ => false,
    }
}

/// The variables that join values of several ways, and that the code reads. The
/// register for these results is always there, so many say nothing. `returned`
/// tells that the function gives back what the register has.
fn joined_and_read(func: &Func, returned: bool) -> BTreeSet<VarId> {
    let mut read: BTreeSet<VarId> = BTreeSet::new();
    let mut look = |e: &Expr| {
        e.visit(&mut |e| {
            if let Expr::Var(v) = e {
                read.insert(*v);
            }
        })
    };
    for b in &func.blocks {
        b.stmts.iter().flat_map(|s| s.exprs()).for_each(&mut look);
        let returns = matches!(b.term, Term::Return(_));
        b.term.exprs().into_iter().filter(|e| returned || !returns || !is_passed(e)).for_each(&mut look);
    }
    let phis: Vec<&Phi> = func.blocks.iter().flat_map(|b| &b.phis).collect();
    let mut waiting: Vec<VarId> = phis.iter().map(|p| p.var).filter(|v| read.contains(v)).collect();
    let mut out: BTreeSet<VarId> = waiting.iter().copied().collect();
    let by_var: BTreeMap<VarId, &Phi> = phis.into_iter().map(|p| (p.var, p)).collect();
    while let Some(v) = waiting.pop() {
        for (_, e) in &by_var[&v].args {
            if let Expr::Var(w) = e {
                if by_var.contains_key(w) && out.insert(*w) {
                    waiting.push(*w);
                }
            }
        }
    }
    out
}

/// Whether a value is only passed on.
fn is_passed(e: &Expr) -> bool {
    match e {
        Expr::Var(_) | Expr::Unknown(..) => true,
        Expr::Cast(_, _, _, x) => is_passed(x),
        _ => false,
    }
}

/// Calls something with each place where the code reads what a call left in the
/// register, and with whether it reads a number there.
fn look(e: &mut Expr, float: bool, found: &mut dyn FnMut(&mut Expr, bool)) {
    if matches!(e, Expr::Unknown(_, site) if *site != 0) && !e.is_unset() {
        return found(e, float);
    }
    let floats = takes_floats(e) || float && matches!(e, Expr::Select(..));
    e.children_mut().into_iter().for_each(|c| look(c, floats, found));
}

/// Whether a value is only what a call left.
fn is_left(e: &Expr) -> bool {
    match e {
        Expr::Unknown(..) => true,
        Expr::Cast(_, _, _, x) => is_left(x),
        _ => false,
    }
}

fn look_everywhere(func: &mut Func, joined: &BTreeSet<VarId>, returned: bool, found: &mut dyn FnMut(&mut Expr, bool)) {
    let vars = &func.vars;
    for b in &mut func.blocks {
        for p in b.phis.iter_mut().filter(|p| joined.contains(&p.var)) {
            p.args.iter_mut().for_each(|a| look(&mut a.1, vars[p.var].float, found));
        }
        for s in &mut b.stmts {
            match s {
                Stmt::Assign(v, e, _) => look(e, vars[*v].float, found),
                Stmt::Store { addr, value, float, .. } => {
                    look(addr, false, found);
                    look(value, *float, found);
                }
                Stmt::Eval(e, _) => look(e, false, found),
                Stmt::Asm(..) => {}
            }
        }
        // The register is always there when a function returns: only what the code
        // computes from it counts, unless it is known to be the result.
        let returns = matches!(b.term, Term::Return(_));
        for e in b.term.exprs_mut().into_iter().filter(|e| returned || !returns || !is_left(e)) {
            look(e, false, found);
        }
    }
}

/// Gives their type to these calls. `returned` tells that the function itself
/// returns such a number.
pub fn settle(func: &mut Func, returned: bool) {
    // The register for whole numbers is always there too when a function returns.
    let mut uses = func.use_counts();
    for b in &func.blocks {
        let Term::Return(values) = &b.term else { continue };
        values.iter().take(1).for_each(|e| {
            e.visit(&mut |e| {
                if let Expr::Var(v) = e {
                    uses[*v] = uses[*v].saturating_sub(1);
                }
            })
        });
    }
    let joined = joined_and_read(func, returned);
    let mut sizes: BTreeMap<u64, u8> = BTreeMap::new();
    look_everywhere(func, &joined, returned, &mut |e, _| {
        if let Expr::Unknown(size, site) = e {
            sizes.entry(*site).and_modify(|s| *s = (*s).max(*size)).or_insert(*size);
        }
    });
    if sizes.is_empty() {
        return;
    }
    let mut results: BTreeMap<u64, (VarId, u8)> = BTreeMap::new();
    let mut taken: BTreeSet<(BlockId, usize)> = BTreeSet::new();
    for (b, block) in func.blocks.iter().enumerate() {
        for (n, s) in block.stmts.iter().enumerate() {
            let (unused, e) = match s {
                Stmt::Eval(e, _) => (true, e),
                Stmt::Assign(v, e, _) => (uses[*v] == 0, e),
                _ => continue,
            };
            let Expr::Call(c) = e else { continue };
            let size = sizes.get(&c.site).copied().filter(|s| matches!(s, 4 | 8));
            if let (true, Callee::Pointer(_), Some(size)) = (unused, &c.callee, size) {
                taken.insert((b, n));
                results.insert(c.site, (0, size));
            }
        }
    }
    for (v, size) in results.values_mut() {
        *v = func.new_var(*size, Origin::Temp);
        func.vars[*v].float = true;
    }
    let mut gone: BTreeSet<VarId> = BTreeSet::new();
    for (b, n) in taken {
        let s = &mut func.blocks[b].stmts[n];
        let (old, e, from) = match s {
            Stmt::Eval(e, from) => (None, e, from),
            Stmt::Assign(v, e, from) => (Some(*v), e, from),
            _ => continue,
        };
        let Expr::Call(c) = e else { continue };
        let Some((v, size)) = results.get(&c.site).copied() else { continue };
        gone.extend(old);
        (c.float, c.size) = (true, size);
        *s = Stmt::Assign(v, e.clone(), from.clone());
    }
    let vars = &func.vars;
    let nothing = &mut |e: &mut Expr| {
        if let Expr::Var(v) = e {
            if gone.contains(v) {
                *e = Expr::Unknown(vars[*v].size, 0);
            }
        }
    };
    for b in &mut func.blocks {
        if let Term::Return(values) = &mut b.term {
            values.iter_mut().take(1).for_each(|e| e.visit_mut(nothing));
        }
    }
    look_everywhere(func, &joined, returned, &mut |e, float| {
        let Expr::Unknown(read, site) = e else { return };
        let Some((v, size)) = results.get(site).copied() else { return };
        let read = *read;
        *e = match (float, read == size) {
            (true, true) => Expr::Var(v),
            (true, false) => Expr::cast(Cast::FloatToFloat, size, read, Expr::Var(v)),
            (false, _) => Expr::cast(Cast::Trunc, size, read, Expr::cast(Cast::FloatToBits, size, size, Expr::Var(v))),
        };
    });
}
