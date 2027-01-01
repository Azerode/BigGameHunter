//! Recognises a value added at the end of a list that grows, which compilers copy
//! into the program: when there is no place left, a function moves the list and
//! adds the value; otherwise the code puts the value there by itself. The source
//! has only one call.

use super::build::StackObject;
use super::copied::{apart, drop_unused, values_in, variables};
use super::ir::*;
use super::Context;
use crate::ctype::CType;
use std::collections::{BTreeMap, BTreeSet};

/// The most blocks that putting a value in its place takes.
const LARGEST: usize = 40;

/// The most bytes that a value takes.
const MOST_WIDE: i64 = 4096;

struct Finder<'f> {
    func: &'f Func,
    preds: Vec<Vec<BlockId>>,
    values: BTreeMap<VarId, &'f Expr>,
}

/// One list, while the program adds a value to it.
struct List<'e> {
    /// Where it keeps the end of its values, and the end of its memory.
    last: (Expr, i64),
    limit: (Expr, i64),
    /// Both before the value is there.
    old: [&'e Expr; 2],
}

/// What to change for one list.
struct Added {
    /// The block that checks if there is a place left.
    start: BlockId,
    /// The one with the call.
    slow: BlockId,
    /// Where the call is there.
    call: usize,
    /// The blocks that go away.
    gone: BTreeSet<BlockId>,
    /// How many bytes each value takes.
    size: i64,
}

/// Runs while each variable still has one value. Gives the places of the stack
/// that hold one whole value, but that are not one object yet.
pub fn find(cx: &Context, objects: &[StackObject], func: &mut Func) -> Vec<StackObject> {
    let Some((one, several)) = cx.program.pack.adds() else { return Vec::new() };
    let mut wholes = Vec::new();
    let mut changed = false;
    let mut next = 0;
    while next < func.blocks.len() {
        let f = Finder { func, preds: func.predecessors(), values: values_in(func) };
        let branches = (next..func.blocks.len()).filter(|&b| matches!(func.blocks[b].term, Term::Branch(..)));
        let Some(added) = branches.into_iter().find_map(|b| f.added(b)) else { break };
        if let Some(Expr::Stack(k)) = added.apply(func, one, several) {
            let whole = StackObject { start: k, end: k + added.size };
            let alone = |o: &StackObject| o.start <= whole.start && o.end >= whole.end;
            if added.size <= MOST_WIDE && !objects.iter().any(alone) {
                wholes.push(whole);
            }
        }
        // Blocks have other numbers from now on.
        super::graph::remove_unreachable(func);
        changed = true;
        next = 0;
    }
    if changed {
        drop_unused(func);
        super::optimize::optimize(func, &cx.program.image);
    }
    wholes
}

impl Added {
    /// Gives the address of the value, when there is only one.
    fn apply(&self, func: &mut Func, one: &str, several: &str) -> Option<Expr> {
        func.blocks[self.start].term = Term::Jump(self.slow);
        for p in func.blocks.iter_mut().flat_map(|b| &mut b.phis) {
            p.args.retain(|a| !self.gone.contains(&a.0));
        }
        let Some(s) = func.blocks[self.slow].stmts.get_mut(self.call) else { return None };
        let mut given = None;
        for e in s.exprs_mut() {
            e.visit_mut(&mut |e| {
                let Expr::Call(c) = e else { return };
                // The function also receives where the value goes.
                if c.args.len() > 2 {
                    c.args.remove(1);
                }
                c.callee = Callee::Import(if c.args.len() == 2 { one } else { several }.into());
                c.types = c.args.iter().map(|_| CType::Void.pointer()).take(1).collect();
                c.guessed_from = usize::MAX;
                given = Some(c.args[1].clone()).filter(|_| c.args.len() == 2);
            });
        }
        given
    }
}

impl Finder<'_> {
    fn value(&self, e: &Expr) -> Expr {
        let mut e = e;
        for _ in 0..10 {
            let Expr::Var(v) = e else { break };
            let Some(value) = self.values.get(v) else { break };
            e = value;
        }
        e.clone()
    }

    /// Where an address is, from a variable or the stack.
    fn place(&self, e: &Expr) -> (Expr, i64) {
        let (mut base, mut distance) = apart(e);
        for _ in 0..10 {
            let next = self.value(&base);
            if next == base || !matches!(next, Expr::Stack(_) | Expr::Var(_) | Expr::Bin(..)) {
                break;
            }
            let (b, more) = apart(&next);
            if b == next && more == 0 {
                break;
            }
            (base, distance) = (b, distance.wrapping_add(more));
        }
        (base, distance)
    }

    /// An expression with what its variables hold.
    fn full(&self, e: &Expr) -> Expr {
        let mut e = e.clone();
        for _ in 0..6 {
            let mut same = true;
            e.visit_mut(&mut |x| {
                if let Expr::Var(v) = x {
                    if let Some(value) = self.values.get(v).filter(|v| !v.has_call()) {
                        *x = (*value).clone();
                        same = false;
                    }
                }
            });
            if same {
                break;
            }
        }
        e
    }

    fn read_at(&self, e: &Expr) -> Option<(Expr, i64)> {
        match self.value(e) {
            Expr::Load { addr, size, float: false } if size == self.func.word => Some(self.place(&addr)),
            _ => None,
        }
    }

    fn added(&self, start: BlockId) -> Option<Added> {
        let Term::Branch(Expr::Bin(op, _, x, y), yes, no) = &self.func.blocks[start].term else { return None };
        let ways: &[(BlockId, BlockId)] = match op {
            Bin::Eq => &[(*yes, *no)],
            Bin::Ne => &[(*no, *yes)],
            Bin::ULt | Bin::ULe => &[(*yes, *no), (*no, *yes)],
            _ => return None,
        };
        ways.iter().find_map(|&(slow, fast)| {
            if slow == fast || self.preds[fast] != [start] {
                return None;
            }
            let (call, list) = self.call(start, slow, [x, y])?;
            // The end of the values, then the end of the memory. The program may
            // have read them long before.
            let word = i64::from(self.func.word);
            let end = |n: i64| (list.0.clone(), list.1 + n * word);
            let (gone, size) = [(x, y), (y, x)].into_iter().find_map(|(last, limit)| {
                let is = |e: &Expr, n: i64| self.read_at(e).is_none_or(|p| p == end(n));
                let list = List { last: end(1), limit: end(2), old: [last, limit] };
                if is(last, 1) && is(limit, 2) { self.puts(start, slow, fast, &list) } else { None }
            })?;
            Some(Added { start, slow, call, gone, size })
        })
    }

    /// The first call of a block, when it gives a list to a function, and where
    /// this list is.
    fn call(&self, start: BlockId, slow: BlockId, ends: [&Expr; 2]) -> Option<(usize, (Expr, i64))> {
        let stmts = &self.func.blocks[slow].stmts;
        let at = stmts.iter().position(|s| s.exprs().any(|e| e.has_call()))?;
        let (Stmt::Eval(Expr::Call(c), _) | Stmt::Assign(_, Expr::Call(c), _)) = &stmts[at] else { return None };
        if !matches!(c.callee, Callee::Address(_) | Callee::Import(_)) || c.args.len() < 2 || c.args.iter().any(Expr::has_call) {
            return None;
        }
        // Other ways that know that there is no place can reach the same call.
        let phi = |e: &Expr| self.func.blocks[slow].phis.iter().find(|p| *e == Expr::Var(p.var)).and_then(|p| p.args.iter().find(|a| a.0 == start));
        let given = self.value(phi(&c.args[1]).map_or(&c.args[1], |a| &a.1));
        let gets_end = ends.iter().any(|end| self.value(end) == given);
        (gets_end == (c.args.len() > 2)).then(|| (at, self.place(&c.args[0])))
    }

    /// The blocks that put the value at the end of the list, when they do only that.
    fn puts(&self, start: BlockId, slow: BlockId, fast: BlockId, list: &List) -> Option<(BTreeSet<BlockId>, i64)> {
        let blocks = &self.func.blocks;
        let (end, last) = (&list.last, list.old[0]);
        // Those that only this way reaches.
        let mut gone = BTreeSet::from([fast]);
        let mut near = BTreeSet::new();
        loop {
            near.extend(gone.iter().flat_map(|b| blocks[*b].term.targets()));
            let more: Vec<BlockId> = near.iter().copied().filter(|b| !gone.contains(b) && *b != start && self.closed(*b, &gone)).collect();
            if more.is_empty() {
                break;
            }
            gone.extend(more);
            if gone.len() > LARGEST {
                return None;
            }
        }
        // Without what follows the new end of the list.
        let moves = |b: &BlockId| {
            blocks[*b].stmts.iter().find_map(|s| match s {
                Stmt::Store { addr, value, .. } if self.place(addr) == *end => {
                    let (base, more) = self.place(value);
                    let (from, less) = self.place(last);
                    let again = self.read_at(&base).is_some_and(|p| p == *end);
                    let more = if base == from { more - less } else { more };
                    (more > 0 && (base == from || again)).then_some(more)
                }
                _ => None,
            })
        };
        let mut moving = gone.iter().filter_map(|b| Some((*b, moves(b)?)));
        let (Some((put, size)), None) = (moving.next(), moving.next()) else { return None };
        self.only_puts(&gone, last).then_some(())?;
        let (base, distance) = self.place(last);
        let moved = (base, distance + size);
        self.goes_on(slow, put, &gone, list, &moved).then_some((gone, size))
    }

    /// Whether other blocks reach a block only from some, or from itself through
    /// a loop.
    fn closed(&self, b: BlockId, gone: &BTreeSet<BlockId>) -> bool {
        let mut seen = BTreeSet::from([b]);
        let mut next = vec![b];
        while let Some(x) = next.pop() {
            for p in &self.preds[x] {
                if !gone.contains(p) && seen.insert(*p) {
                    next.push(*p);
                }
            }
            if seen.len() > 8 {
                return false;
            }
        }
        // A block without predecessors is the start of the function.
        seen.iter().all(|x| !self.preds[*x].is_empty())
    }

    /// Whether what the blocks write is only the value.
    fn only_puts(&self, gone: &BTreeSet<BlockId>, last: &Expr) -> bool {
        let blocks = || gone.iter().map(|b| &self.func.blocks[*b]);
        let mut about: BTreeSet<VarId> = BTreeSet::new();
        variables(last, &mut |v| {
            about.insert(v);
        });
        let end = self.value(last);
        let speaks = |e: &Expr, about: &BTreeSet<VarId>| {
            let mut found = *e == end;
            variables(e, &mut |v| found |= about.contains(&v));
            found
        };
        loop {
            let before = about.len();
            for b in blocks() {
                let given = b.phis.iter().filter(|p| p.args.iter().any(|a| speaks(&a.1, &about))).map(|p| p.var);
                let given: Vec<VarId> = given.collect();
                about.extend(given);
                for s in &b.stmts {
                    if let Stmt::Assign(v, e, _) = s {
                        if speaks(e, &about) {
                            about.insert(*v);
                        }
                    }
                }
            }
            if about.len() == before {
                break;
            }
        }
        blocks().flat_map(|b| &b.stmts).all(|s| {
            let mut calls = true;
            for e in s.exprs() {
                e.visit(&mut |e| if let Expr::Call(c) = e { calls &= c.args.iter().any(|a| speaks(a, &about)) });
            }
            calls && !matches!(s, Stmt::Asm(..))
        })
    }

    /// Whether the program goes on in the same way after the value is there and
    /// after the call. `moved` is the new end of the list, that the program reads
    /// again after the call.
    fn goes_on(&self, slow: BlockId, put: BlockId, gone: &BTreeSet<BlockId>, list: &List, moved: &(Expr, i64)) -> bool {
        let blocks = &self.func.blocks;
        let mut kept = BTreeSet::from([slow]);
        let mut next = vec![slow];
        while let Some(b) = next.pop() {
            for t in blocks[b].term.targets() {
                if kept.len() < LARGEST && kept.insert(t) {
                    next.push(t);
                }
            }
        }
        let again = |x: &Expr, y: &Expr| {
            let read = self.read_at(y);
            let stays = self.value(x) == self.value(list.old[1]);
            self.place(x) == *moved && read.as_ref() == Some(&list.last) || stays && read.as_ref() == Some(&list.limit)
        };
        let same = |x: &Expr, y: &Expr| x == y || self.full(x) == self.full(y) || again(x, y);
        let leaves: Vec<BlockId> = gone.iter().flat_map(|b| blocks[*b].term.targets()).filter(|t| !gone.contains(t)).collect();
        // Every way out meets the other way, with the same values.
        let given = |v: &Expr, t: BlockId, from: BlockId| {
            let phi = blocks[t].phis.iter().find(|p| *v == Expr::Var(p.var));
            phi.and_then(|p| p.args.iter().find(|a| a.0 == from)).map_or(v.clone(), |a| a.1.clone())
        };
        let returned = |b: &BlockId| if let Term::Return(v) = &blocks[*b].term { Some(v.clone()) } else { None };
        let returns_too = |v: &[Expr]| {
            let nothing = v.iter().all(|e| matches!(e, Expr::Unknown(..)));
            nothing || kept.iter().filter_map(returned).any(|o| o.len() == v.len() && o.iter().zip(v).all(|(a, b)| same(b, a)))
        };
        let only_returns = |t: BlockId| {
            let from = self.preds[t].iter().filter(|p| gone.contains(p));
            let values = returned(&t).filter(|_| blocks[t].stmts.is_empty());
            values.is_some_and(|values| from.into_iter().all(|p| returns_too(&values.iter().map(|v| given(v, t, *p)).collect::<Vec<_>>())))
        };
        let meets = leaves.iter().all(|t| {
            only_returns(*t) || kept.contains(t)
                && blocks[*t].phis.iter().all(|p| {
                    let (from_here, others): (Vec<_>, Vec<_>) = p.args.iter().partition(|a| gone.contains(&a.0));
                    from_here.iter().all(|a| others.iter().any(|b| kept.contains(&b.0) && same(&a.1, &b.1)))
                })
        });
        let returns = gone.iter().filter_map(returned).all(|v| returns_too(&v));
        // A test that follows is also after the call.
        let tests = |b: BlockId| if let Term::Branch(c, ..) = &blocks[b].term { Some(self.full(c)) } else { None };
        let mut last = put;
        while let Term::Jump(t) = blocks[last].term {
            if !gone.contains(&t) {
                break;
            }
            last = t;
        }
        let tested = tests(last).is_none_or(|c| kept.iter().any(|b| tests(*b).as_ref() == Some(&c)));
        meets && returns && tested
    }
}
