//! Compilers can write what follows an addition to a list twice: after the call
//! that makes the list larger, and for when there is a place left. Puts the two
//! together, so that only the call depends on the check.

use super::ir::*;
use super::lists::{Finder, Part};
use super::simplify::negate;
use std::collections::BTreeMap;

/// The most statements to compare.
const LONGEST: usize = 60;

/// The end of a block that is the same as another whole block.
pub struct Twins {
    /// The block with the check, the one with the call and the other one.
    start: BlockId,
    slow: BlockId,
    fast: BlockId,
    /// Where both go on, and the block that each comes from.
    exits: Vec<Exit>,
    /// What the code reads again after the call, by the variable of the other.
    again: BTreeMap<VarId, VarId>,
}

/// A block, and where the slow way and the fast one come from.
type Exit = (BlockId, BlockId, BlockId);

struct Pairs<'t, 'f> {
    f: &'t Finder<'f>,
    slow: BlockId,
    fast: BlockId,
    again: BTreeMap<VarId, VarId>,
}

impl Finder<'_> {
    /// The two copies after the check of a block.
    pub fn twins(&self, start: BlockId) -> Option<Twins> {
        let blocks = &self.func.blocks;
        let Term::Branch(_, yes, no) = blocks[start].term else { return None };
        [(yes, no), (no, yes)].into_iter().find_map(|(slow, fast)| {
            if slow == fast || self.preds[slow] != [start] || self.preds[fast] != [start] {
                return None;
            }
            let effects = |b: BlockId| blocks[b].stmts.iter().filter(|s| !Finder::is_quiet(s));
            let mut after = effects(slow);
            let Stmt::Eval(Expr::Call(c), _) = after.next()? else { return None };
            super::lists::grown(self.cx, c)?;
            let list = self.place(c.args.first()?);
            let writes = |s: &Stmt| self.writes(s).is_some_and(|w| w.0 == list && w.1 == Part::Length);
            if !effects(fast).any(writes) || blocks[fast].stmts.len() > LONGEST || blocks[slow].stmts.len() > LONGEST {
                return None;
            }
            let mut pairs = Pairs { f: self, slow, fast, again: BTreeMap::new() };
            let exits = pairs.statements(after, effects(fast)).then(|| pairs.ends()).flatten()?;
            Some(Twins { start, slow, fast, exits, again: pairs.again })
        })
    }
}

impl Pairs<'_, '_> {
    fn statements<'s>(&mut self, a: impl Iterator<Item = &'s Stmt>, mut b: impl Iterator<Item = &'s Stmt>) -> bool {
        for x in a {
            let same = match (x, b.next()) {
                (Stmt::Store { addr: a, size: n, float: f, value: v, .. }, Some(Stmt::Store { addr: b, size: m, float: g, value: w, .. })) => n == m && f == g && self.same(a, b, 0) && self.same(v, w, 0),
                (Stmt::Eval(v, _), Some(Stmt::Eval(w, _))) => self.same(v, w, 0),
                _ => false,
            };
            if !same {
                return false;
            }
        }
        b.next().is_none()
    }

    /// Where both go on, when it is in the same way and with the same values.
    fn ends(&mut self) -> Option<Vec<Exit>> {
        let func = self.f.func;
        let (a, b) = (&func.blocks[self.slow].term, &func.blocks[self.fast].term);
        let (to, mut also) = (a.targets(), b.targets());
        let same = match (a, b) {
            (Term::Jump(_), Term::Jump(_)) => true,
            (Term::Branch(x, ..), Term::Branch(y, ..)) => {
                let straight = self.same(x, y, 0);
                straight || {
                    also.reverse();
                    negate(y).is_some_and(|y| self.same(x, &y, 0))
                }
            }
            (Term::Return(x), Term::Return(y)) => x.len() == y.len() && x.iter().zip(y).all(|(x, y)| self.same(x, y, 0)),
            _ => false,
        };
        if !same || to.len() != also.len() {
            return None;
        }
        let ways = to.into_iter().zip(also).map(|(x, y)| (self.way(self.slow, x), self.way(self.fast, y)));
        let exits: Vec<_> = ways.map(|(x, y)| (x.1 == y.1).then_some((x.1, x.0, y.0))).collect::<Option<_>>()?;
        let equal = exits.iter().all(|(to, from, also)| {
            func.blocks[*to].phis.iter().all(|p| {
                let given = |from| p.args.iter().find(|a| a.0 == from).map(|a| &a.1);
                matches!((given(*from), given(*also)), (Some(x), Some(y)) if self.same(x, y, 0))
            })
        });
        equal.then_some(exits)
    }

    /// Where a way goes, after a block that does nothing.
    fn way(&self, from: BlockId, to: BlockId) -> (BlockId, BlockId) {
        let block = &self.f.func.blocks[to];
        match block.term {
            Term::Jump(next) if block.phis.is_empty() && block.stmts.is_empty() && self.f.preds[to] == [from] => (to, next),
            _ => (from, to),
        }
    }

    /// How many effects come before a value of a block.
    fn before(&self, v: VarId) -> usize {
        let Some((block, at)) = self.f.set.get(&v) else { return 0 };
        let before = self.f.func.blocks[*block].stmts[..*at].iter().filter(|s| !Finder::is_quiet(s)).count();
        before - usize::from(*block == self.slow && before > 0)
    }

    /// Whether the code reads a value just after the call.
    fn read_after(&self, v: VarId) -> bool {
        let Some(Expr::Load { addr, .. }) = self.f.values.get(&v) else { return false };
        let mut own = |e: &Expr| matches!(e, Expr::Var(v) if self.f.set.get(v).is_some_and(|s| s.0 == self.slow));
        self.before(v) == 0 && !addr.any(&mut own)
    }

    /// Whether two expressions have the same value, each in its block.
    fn same(&mut self, a: &Expr, b: &Expr, depth: usize) -> bool {
        if a == b {
            return true;
        }
        if depth > 20 {
            return false;
        }
        let inside = |e: &Expr, block: BlockId| if let Expr::Var(v) = e { self.f.set.get(v).is_some_and(|s| s.0 == block) } else { false };
        let (own, other) = (inside(a, self.slow), inside(b, self.fast));
        if let (Expr::Var(x), Expr::Var(y), true, false) = (a, b, own, other) {
            // The call can change it, so the code reads it again.
            if self.read_after(*x) {
                return *self.again.entry(*y).or_insert(*x) == *x;
            }
        }
        if let (Expr::Var(x), Expr::Var(y), true, true) = (a, b, own, other) {
            let reads = |v| self.f.values.get(v).is_some_and(|e| matches!(e, Expr::Load { .. }));
            if (reads(x) || reads(y)) && self.before(*x) != self.before(*y) {
                return false;
            }
        }
        if own || other {
            let value = |e: &Expr, inside: bool| if let (Expr::Var(v), true) = (e, inside) { self.f.values.get(v).cloned() } else { Some(e.clone()) };
            let (Some(x), Some(y)) = (value(a, own), value(b, other)) else { return false };
            return !x.has_call() && !y.has_call() && self.same(&x, &y, depth + 1);
        }
        let alike = match (a, b) {
            (Expr::Load { size: n, float: f, .. }, Expr::Load { size: m, float: g, .. }) => n == m && f == g,
            (Expr::Un(p, n, _), Expr::Un(q, m, _)) => p == q && n == m,
            (Expr::Bin(p, n, ..), Expr::Bin(q, m, ..)) => p == q && n == m,
            (Expr::Cast(p, n, k, _), Expr::Cast(q, m, l, _)) => p == q && n == m && k == l,
            (Expr::Select(.., n), Expr::Select(.., m)) => n == m,
            (Expr::Call(c), Expr::Call(d)) => c.callee == d.callee && !matches!(c.callee, Callee::Pointer(_)) && c.size == d.size,
            _ => false,
        };
        let (x, y) = (a.children(), b.children());
        alike && x.len() == y.len() && x.into_iter().zip(y).all(|(x, y)| self.same(x, y, depth + 1))
    }
}

impl Twins {
    /// Keeps one copy. What the code reads again depends on the way.
    pub fn apply(self, func: &mut Func) {
        for (to, from, _) in &self.exits {
            func.blocks[*to].phis.iter_mut().for_each(|p| p.args.retain(|a| a.0 != *from));
        }
        let call = func.blocks[self.slow].stmts.iter().position(|s| !Finder::is_quiet(s)).unwrap_or(0);
        let mut n = 0;
        func.blocks[self.slow].stmts.retain(|s| {
            n += 1;
            n <= call + 1 || matches!(s, Stmt::Assign(v, Expr::Load { .. }, _) if self.again.values().any(|x| x == v))
        });
        func.blocks[self.slow].term = Term::Jump(self.fast);
        for (old, read) in self.again {
            let var = func.vars[old].clone();
            func.vars.push(Var { param: None, ..var });
            let new = func.vars.len() - 1;
            let mut change = |e: &mut Expr| e.visit_mut(&mut |e| if *e == Expr::Var(old) { *e = Expr::Var(new) });
            let block = &mut func.blocks[self.fast];
            block.stmts.iter_mut().flat_map(|s| s.exprs_mut()).for_each(&mut change);
            block.term.exprs_mut().into_iter().for_each(&mut change);
            for (to, _, from) in &self.exits {
                let given = func.blocks[*to].phis.iter_mut().flat_map(|p| &mut p.args).filter(|a| a.0 == *from);
                given.for_each(|a| change(&mut a.1));
            }
            func.blocks[self.fast].phis.push(Phi { var: new, args: vec![(self.start, Expr::Var(old)), (self.slow, Expr::Var(read))] });
        }
    }
}
