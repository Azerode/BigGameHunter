//! Variables that lead to a table of methods, by what the code does with them.
//! Such a table starts with what destroys the value, its size and its
//! alignment. The methods come next.

use super::ir::*;
use std::collections::{BTreeMap, BTreeSet};

/// Words before the first method.
const HEAD: u64 = 3;

/// What the code does with one variable.
#[derive(Default)]
struct Uses {
    /// Calls a method of the table.
    method: bool,
    /// Calls what destroys the value.
    destroys: bool,
    /// Reads the size of the value.
    size: bool,
    /// Does what nobody does with a table.
    other: bool,
}

/// The variables that lead to a table of methods.
pub fn variables(func: &Func) -> Vec<VarId> {
    let mut defined: BTreeMap<VarId, Option<&Expr>> = BTreeMap::new();
    for s in func.blocks.iter().flat_map(|b| &b.stmts) {
        if let Stmt::Assign(v, e, _) = s {
            defined.entry(*v).and_modify(|known| *known = None).or_insert(Some(e));
        }
    }
    let mut uses: BTreeMap<VarId, Uses> = BTreeMap::new();
    let word = u64::from(func.word);
    func.for_each_expr(&mut |e| {
        e.visit(&mut |e| match e {
            Expr::Load { addr, size, .. } => match place(addr) {
                Some((v, at)) if *size != func.word || at % word != 0 => uses.entry(v).or_default().other = true,
                Some((v, at)) if at == word => uses.entry(v).or_default().size = true,
                _ => {}
            },
            Expr::Call(c) => {
                let Callee::Pointer(p) = &c.callee else { return };
                let read = match &**p {
                    Expr::Var(f) => defined.get(f).copied().flatten(),
                    p => Some(p),
                };
                let Some(Expr::Load { addr, .. }) = read else { return };
                let Some((v, at)) = place(addr) else { return };
                let found = uses.entry(v).or_default();
                // An object with functions gives itself to them.
                found.other |= c.args.contains(&Expr::Var(v));
                found.destroys |= at == 0;
                found.method |= at >= HEAD * word;
            }
            _ => {}
        })
    });
    let written = func.blocks.iter().flat_map(|b| &b.stmts).filter_map(|s| if let Stmt::Store { addr, .. } = s { place(addr) } else { None });
    let written: BTreeSet<VarId> = written.map(|w| w.0).collect();
    let is_table = |u: &Uses| !u.other && (u.method || u.destroys && u.size);
    uses.into_iter().filter(|(v, u)| is_table(u) && !written.contains(v) && func.vars[*v].size == func.word).map(|u| u.0).collect()
}

/// A variable and the distance from what it leads to.
fn place(addr: &Expr) -> Option<(VarId, u64)> {
    match addr {
        Expr::Var(v) => Some((*v, 0)),
        Expr::Bin(Bin::Add, _, a, b) => match (&**a, b.as_const()) {
            (Expr::Var(v), Some(n)) => Some((*v, n)),
            _ => None,
        },
        _ => None,
    }
}
