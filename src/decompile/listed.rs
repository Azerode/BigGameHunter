//! Calls through a table of functions, `table[i](x)`. What the code does with
//! the result says something about all the functions of the table.

use super::ir::*;
use super::signature::Returns;
use super::Context;
use std::collections::{BTreeMap, BTreeSet};

/// More functions than this are not one table.
const MOST: u64 = 4096;

/// The functions of a table whose result the code uses, with its kind.
pub fn used(cx: &Context, func: &Func) -> Vec<(u64, Returns)> {
    let values = Values::new(func);
    // The register of a result is always there when the function returns.
    let mut uses: BTreeSet<VarId> = BTreeSet::new();
    let mut look = |e: &Expr| e.visit(&mut |e| uses.extend(if let Expr::Var(v) = e { Some(*v) } else { None }));
    for b in &func.blocks {
        b.stmts.iter().flat_map(Stmt::exprs).chain(b.term.exprs().into_iter().filter(|_| !matches!(b.term, Term::Return(_)))).for_each(&mut look);
    }
    let mut out = Vec::new();
    for s in func.blocks.iter().flat_map(|b| &b.stmts) {
        let Stmt::Assign(v, Expr::Call(c), _) = s else { continue };
        let Callee::Pointer(p) = &c.callee else { continue };
        if uses.contains(v) && cx.targets(c).is_empty() {
            let kind = if c.float { Returns::Float(c.size) } else { Returns::Int(c.size) };
            out.extend(values.functions(cx, p).into_iter().map(|f| (f, kind)));
        }
    }
    out
}

/// What each variable of a function can hold.
struct Values<'a> {
    given: BTreeMap<VarId, Vec<&'a Expr>>,
}

/// An address inside a table: the sum of a place, an offset that moves, and the
/// distance between two values of it.
#[derive(Default)]
struct Address {
    base: u64,
    fixed: bool,
    step: Option<u64>,
}

impl<'a> Values<'a> {
    fn new(func: &'a Func) -> Values<'a> {
        let mut given: BTreeMap<VarId, Vec<&Expr>> = BTreeMap::new();
        for b in &func.blocks {
            for p in &b.phis {
                given.entry(p.var).or_default().extend(p.args.iter().map(|a| &a.1));
            }
            for s in &b.stmts {
                if let Stmt::Assign(v, e, _) = s {
                    given.entry(*v).or_default().push(e);
                }
            }
        }
        Values { given }
    }

    /// The functions of the program that an address to call can lead to, when it
    /// comes from tables.
    fn functions(&self, cx: &Context, address: &Expr) -> BTreeSet<u64> {
        let mut out = BTreeSet::new();
        let mut seen: BTreeSet<VarId> = BTreeSet::new();
        let mut queue = vec![address];
        while let Some(e) = queue.pop() {
            match e {
                Expr::Var(v) if seen.insert(*v) => queue.extend(self.given.get(v).into_iter().flatten()),
                Expr::Addr(a) | Expr::Const(a, _) => out.extend(Some(*a).filter(|a| cx.program.functions.contains_key(a))),
                Expr::Load { addr, .. } => {
                    let mut place = Address::default();
                    self.read(addr, &mut place, 0);
                    if let (true, Some(step)) = (place.fixed, place.step) {
                        out.extend(listed(cx, place.base, step));
                    }
                }
                _ => {}
            }
        }
        out
    }

    fn read(&self, e: &Expr, out: &mut Address, depth: usize) {
        const DEEP: usize = 8;
        match e {
            Expr::Addr(a) => (out.base, out.fixed) = (out.base.wrapping_add(*a), true),
            Expr::Const(a, _) => out.base = out.base.wrapping_add(*a),
            Expr::Bin(Bin::Add, _, a, b) => [a, b].into_iter().for_each(|x| self.read(x, out, depth)),
            Expr::Bin(Bin::Mul, _, _, by) if by.as_const().is_some() => out.step = by.as_const(),
            Expr::Bin(Bin::Shl, _, _, by) if by.as_const().is_some_and(|n| n < 16) => out.step = by.as_const().map(|n| 1 << n),
            Expr::Var(v) if depth < DEEP => if let Some([one]) = self.given.get(v).map(|g| &g[..]) {
                self.read(one, out, depth + 1);
            },
            _ => {}
        }
    }
}

/// The functions whose addresses follow each other from a place.
fn listed(cx: &Context, base: u64, step: u64) -> Vec<u64> {
    let image = &cx.program.image;
    let word = u64::from(image.abi.word());
    if step < word || step % word != 0 {
        return Vec::new();
    }
    let places = (0..MOST).map(|i| base.wrapping_add(i * step));
    places.map_while(|p| image.read_uint(p, word).filter(|f| image.is_address(p, *f) && cx.program.functions.contains_key(f))).collect()
}
