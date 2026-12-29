//! `await` inside `catch` and `finally`. A method cannot stop there, so the
//! compiler keeps the exception in a variable, leaves the `try`, and runs the
//! code after it. A number tells which answer to run, or where the `try` was
//! left. Here this code is an answer again.

use super::hidden::{known, remove_unreachable, values};
use crate::dotnet::code::{Body, Protection};
use crate::dotnet::lift::{Block, End, Lifted, AGAIN};
use crate::dotnet::signature::Type;
use crate::dotnet::tree::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};

fn filled(e: &Expr) -> Option<(VarId, &Expr)> {
    match &e.kind {
        Kind::Assign(place, value) => if let Kind::Var(v) = place.kind { Some((v, value)) } else { None },
        _ => None,
    }
}

/// The places of a part of the code. In a damaged file, it can end before it
/// starts.
pub fn between((from, to): (u32, u32)) -> std::ops::Range<u32> {
    from..to.max(from)
}

fn bare(e: &Expr) -> &Expr {
    if let Kind::Cast(inner) | Kind::As(inner) = &e.kind { bare(inner) } else { e }
}

/// Reads another variable instead of one.
fn renamed(e: &mut Expr, from: VarId, to: VarId, ty: &Type) {
    if e.kind == Kind::Var(from) {
        (e.kind, e.ty) = (Kind::Var(to), ty.clone());
        return;
    }
    e.parts_mut().into_iter().for_each(|p| renamed(p, from, to, ty));
}

/// For each filter, the variables that have the exception after it, and the one
/// that has it now.
type Filters = BTreeMap<usize, (Vec<VarId>, VarId)>;

struct Finder<'a> {
    filters: &'a Filters,
    body: &'a Body,
    blocks: &'a BTreeMap<u32, Block>,
    caught: &'a BTreeMap<u32, VarId>,
    defs: HashMap<VarId, Expr>,
}

/// An answer that only keeps the exception and a number, and leaves.
struct Keeper {
    /// The variable with the exception. A filter keeps it by itself.
    kept: Option<VarId>,
    number: Option<(VarId, i64)>,
    /// Where it goes on.
    next: u32,
}

/// What replaces the answers of one `try`.
struct Change {
    /// The clauses with where their code starts and ends.
    clauses: Vec<(usize, (u32, u32), bool)>,
    ends: Vec<(u32, End)>,
    /// The variables with the exception, by the start of the answer.
    caught: Vec<(u32, Vec<VarId>)>,
    /// Variables that only had the exception to test it, in one block.
    unused: (u32, Vec<VarId>),
}

impl Finder<'_> {
    /// Whether an expression is one of some variables, where a block uses it.
    fn is(&self, b: &Block, e: &Expr, all: &[VarId]) -> bool {
        matches!(&self.at_end(b, e, &|v| all.contains(&v)).kind, Kind::Var(v) if all.contains(v))
    }

    /// What an expression is at the end of a block. The compiler uses some
    /// variables again and again, so the block tells first what they have.
    fn at_end<'e>(&'e self, b: &'e Block, e: &'e Expr, stop: &dyn Fn(VarId) -> bool) -> &'e Expr {
        let mut e = bare(e);
        let mut to = b.stmts.len();
        // Damaged code can turn in circles.
        for _ in 0..50 {
            let Kind::Var(v) = e.kind else { break };
            let set = b.stmts[..to].iter().enumerate().rev().find_map(|(i, s)| filled(s).filter(|f| f.0 == v).map(|f| (i, f.1)));
            match (set, self.defs.get(&v)) {
                (Some((i, value)), _) => (e, to) = (bare(value), i),
                _ if stop(v) => break,
                (None, Some(value)) => e = bare(value),
                _ => break,
            }
        }
        e
    }

    /// The variables that have the value of another one at the end of a block.
    fn copies(&self, b: &Block, v: VarId) -> Vec<VarId> {
        let mut out: Vec<VarId> = b.stmts.iter().filter_map(filled).map(|f| f.0).filter(|w| self.is(b, &Expr::new(Kind::Var(*w), Type::Object, 0), &[v])).collect();
        out.push(v);
        out
    }

    /// What a block does to a variable, seen as the number that it gives.
    fn number_set(&self, b: &Block, v: VarId) -> Option<i64> {
        b.stmts.iter().rev().filter_map(filled).find(|f| f.0 == v).and_then(|f| if let Kind::Int(n) = known(&self.defs, f.1).kind { Some(n) } else { None })
    }

    fn keeper(&self, clause: usize) -> Option<Keeper> {
        let c = &self.body.clauses[clause];
        if !matches!(c.kind, Protection::Catch(_) | Protection::Filter(..)) {
            return None;
        }
        let mut blocks = self.blocks.range(between(c.handler)).map(|b| b.1);
        let b = blocks.next()?;
        let (End::Goto(next), None) = (&b.end, blocks.next()) else { return None };
        let mut kept = None;
        let mut number = None;
        let mut names: Vec<VarId> = self.caught.get(&c.handler.0).copied().into_iter().collect();
        for (v, value) in b.stmts.iter().map(filled).collect::<Option<Vec<_>>>()? {
            // The filter can have kept the exception already.
            match &bare(value).kind {
                Kind::Var(w) if names.contains(w) => {
                    names.push(v);
                    kept = Some(v);
                }
                _ => match &known(&self.defs, value).kind {
                    Kind::Int(n) => number = Some((v, *n)),
                    Kind::Var(_) => {}
                    _ => return None,
                },
            }
        }
        // Slots only carry the value to the variable that others read.
        Some(Keeper { kept, number, next: *next })
    }

    /// Where a number leads from a block that only looks at it.
    fn decided(&self, mut at: u32, number: VarId, n: i64) -> u32 {
        // The last place that a test chose. What comes after it without a test
        // can already be outside of a `try`.
        let mut chosen = None;
        let mut names = vec![number];
        for _ in 0..self.blocks.len() {
            let Some(b) = self.blocks.get(&at) else { break };
            let value = |e: &Expr| -> Option<i64> {
                match &self.at_end(b, e, &|v| names.contains(&v)).kind {
                    Kind::Var(v) if names.contains(v) => Some(n),
                    Kind::Int(n) => Some(*n),
                    Kind::Binary { op: Op::Sub, left, right, .. } if self.is(b, left, &names) => if let Kind::Int(by) = right.kind { Some(n - by) } else { None },
                    _ => None,
                }
            };
            // The code can copy the number first, and nothing else.
            if !b.stmts.iter().all(|e| filled(e).is_some_and(|f| match &f.1.kind {
                Kind::Var(_) | Kind::Int(_) => true,
                Kind::Binary { left, right, .. } => matches!((&left.kind, &right.kind), (Kind::Var(_), Kind::Int(_))),
                _ => false,
            })) {
                break;
            }
            fn test(c: &Expr, value: &dyn Fn(&Expr) -> Option<i64>) -> Option<bool> {
                match &c.kind {
                    Kind::Not(c) => Some(!test(c, value)?),
                    Kind::Compare { test: Test::Eq, left, right, .. } => Some(value(left)? == value(right)?),
                    Kind::Compare { test: Test::Ne, left, right, .. } => Some(value(left)? != value(right)?),
                    Kind::Truth(c) => Some(value(c)? != 0),
                    _ => None,
                }
            }
            let next = match &b.end {
                End::Goto(t) if b.stmts.is_empty() => *t,
                End::Test(c, yes, no) => match test(c, &value) {
                    Some(true) => *yes,
                    Some(false) => *no,
                    None => break,
                },
                End::Switch(e, all, other) => match value(e) {
                    Some(n) => usize::try_from(n).ok().and_then(|n| all.get(n)).copied().unwrap_or(*other),
                    None => break,
                },
                _ => break,
            };
            // The next test can look at the copy.
            let copies: BTreeSet<VarId> = names.iter().flat_map(|v| self.copies(b, *v)).filter(|v| !names.contains(v)).collect();
            names.extend(copies);
            if !matches!(b.end, End::Goto(_)) {
                chosen = Some(next);
            }
            at = next;
        }
        chosen.unwrap_or(at)
    }

    /// The block that looks whether an exception was kept, and where the code
    /// goes on without one: `if (kept != null) { throw it again }`.
    fn rethrow(&self, at: u32, kept: VarId) -> Option<u32> {
        let b = &self.blocks[&at];
        let End::Test(c, yes, no) = &b.end else { return None };
        let (c, yes, no) = if let Kind::Not(c) = &c.kind { (&**c, *no, *yes) } else { (c, *yes, *no) };
        let (what, there) = match &c.kind {
            Kind::Truth(e) => (&**e, yes),
            Kind::Compare { test: Test::Ne, left, right, .. } if right.kind == Kind::Null => (&**left, yes),
            _ => return None,
        };
        (self.is(b, what, &[kept]) && self.throws(there, &self.copies(b, kept), Some(no))).then_some(no)
    }

    /// Whether some code only throws a kept exception. `after` is where the
    /// method that does it would come back.
    fn throws(&self, at: u32, kept: &[VarId], after: Option<u32>) -> bool {
        let Some(b) = self.blocks.get(&at) else { return false };
        let captures = b.stmts.iter().any(|e| matches!(&e.kind, Kind::Call(c) if c.method.name == "Throw" && c.object.as_ref().is_some_and(|o| matches!(&self.at_end(b, o, &|_| false).kind, Kind::Call(c) if c.method.name == "Capture"))));
        match &b.end {
            End::Test(_, one, two) => {
                let tells = b.stmts.iter().chain(b.end.expr()).any(|e| {
                    let mut found = false;
                    e.walk(&mut |e| found |= matches!(&e.kind, Kind::As(x) if self.is(b, x, kept)));
                    found
                });
                let kept: Vec<VarId> = kept.iter().flat_map(|v| self.copies(b, *v)).collect();
                tells && [*one, *two].iter().all(|t| self.is_end(*t, &kept, after))
            }
            _ => captures && self.is_end(at, kept, after),
        }
    }

    fn is_end(&self, at: u32, kept: &[VarId], after: Option<u32>) -> bool {
        let Some(b) = self.blocks.get(&at) else { return false };
        match &b.end {
            End::Throw(Some(e), _) => self.is(b, e, kept),
            End::Goto(t) => {
                let last = b.stmts.last().is_some_and(|e| matches!(&e.kind, Kind::Call(c) if c.method.name == "Throw"));
                last && after.is_none_or(|a| a == *t)
            }
            _ => false,
        }
    }

    /// The blocks that some code reaches, without those of `stop`.
    fn reached(&self, from: u32, stop: &BTreeSet<u32>) -> BTreeSet<u32> {
        let mut seen = BTreeSet::new();
        let mut waiting = vec![from];
        while let Some(at) = waiting.pop() {
            if !stop.contains(&at) && seen.insert(at) {
                waiting.extend(self.blocks.get(&at).map(|b| b.end.exits()).unwrap_or_default());
            }
        }
        seen
    }

    /// The blocks of a `try` that leave it, and where they go.
    fn leaving(&self, (from, to): (u32, u32)) -> Vec<(u32, u32)> {
        let within = |at: u32| (from..to).contains(&(at & !AGAIN));
        self.blocks.iter().filter(|(at, _)| within(**at)).flat_map(|(at, b)| b.end.exits().into_iter().filter(|t| !within(*t)).map(|t| (*at, t))).collect()
    }

    /// The end of a block that now goes somewhere else.
    fn redirected(&self, at: u32, from: u32, to: u32) -> End {
        let mut end = self.blocks[&at].end.clone();
        let new = |t: &mut u32| if *t == from { *t = to };
        match &mut end {
            End::Goto(t) => new(t),
            End::Test(_, a, b) => {
                new(a);
                new(b);
            }
            End::Switch(_, all, other) => {
                all.iter_mut().for_each(new);
                new(other);
            }
            _ => {}
        }
        end
    }

    /// The end of the protected ranges and answers around a place, when another
    /// place is in the same ones.
    fn limit(&self, at: u32, same_as: u32) -> Option<u32> {
        let ranges = self.body.clauses.iter().flat_map(|c| [c.body, c.handler]);
        let mut out = u32::MAX;
        for (from, to) in ranges.filter(|r| (r.0..r.1).contains(&at)) {
            if !(from..to).contains(&same_as) {
                return None;
            }
            out = out.min(to);
        }
        Some(out)
    }

    /// `finally` with `await`.
    fn finally(&self, clause: usize) -> Option<Change> {
        let c = &self.body.clauses[clause];
        let k = self.keeper(clause)?;
        let start = k.next;
        if start < c.handler.1 || k.number.is_some() {
            return None;
        }
        let kept = k.kept?;
        // The first test on the exception ends the code of the `finally`.
        let (test, after) = self.blocks.range(start..).find_map(|(at, _)| Some((*at, self.rethrow(*at, kept)?)))?;
        let end = *self.blocks[&test].end.exits().iter().min()?;
        let inside = self.reached(start, &BTreeSet::from([test]));
        if end <= test || self.limit(start, c.body.0).is_none_or(|l| end > l) || inside.iter().any(|at| !(start..end).contains(&(at & !AGAIN))) {
            return None;
        }
        let leaving = self.leaving(c.body);
        if leaving.iter().any(|(_, t)| *t != start) {
            return None;
        }
        // The number that tells where to go after it.
        let number = self.numbers(after);
        let mut ends = vec![(test, End::Finished)];
        for (at, _) in leaving {
            let to = match number {
                Some(v) => self.decided(after, v, self.number_before(at, v, c.body)?),
                None => after,
            };
            ends.push((at, self.redirected(at, start, to)));
        }
        let mut unused = self.copies(&self.blocks[&test], kept);
        unused.pop();
        Some(Change { clauses: vec![(clause, (start, end), true)], ends, caught: Vec::new(), unused: (test, unused) })
    }

    /// The variable that a block looks at to choose where to go.
    fn numbers(&self, at: u32) -> Option<VarId> {
        let b = self.blocks.get(&at)?;
        let (End::Test(c, ..) | End::Switch(c, ..)) = &b.end else { return None };
        let mut e = c;
        loop {
            e = match &e.kind {
                Kind::Not(x) | Kind::Truth(x) => x,
                Kind::Compare { left, .. } | Kind::Binary { left, .. } => left,
                Kind::Var(_) => break,
                _ => return None,
            };
        }
        let Kind::Var(v) = self.at_end(b, e, &|v| self.is_number(v)).kind else { return None };
        self.is_number(v).then_some(v)
    }

    /// Whether only numbers of the program go in a variable.
    fn is_number(&self, v: VarId) -> bool {
        let mut sets = self.blocks.values().flat_map(|b| &b.stmts).filter_map(filled).filter(|f| f.0 == v).peekable();
        sets.peek().is_some() && sets.all(|f| matches!(known(&self.defs, f.1).kind, Kind::Int(_)))
    }

    /// The number when a block of a `try` ends: the one that it sets, or the one
    /// that comes from the blocks before it.
    fn number_before(&self, at: u32, v: VarId, within: (u32, u32)) -> Option<i64> {
        let mut seen = BTreeSet::new();
        let mut found = BTreeSet::new();
        let mut waiting = vec![at];
        while let Some(at) = waiting.pop() {
            if !seen.insert(at) {
                continue;
            }
            let b = &self.blocks[&at];
            if b.stmts.iter().filter_map(filled).any(|f| f.0 == v) {
                found.insert(self.number_set(b, v)?);
                continue;
            }
            if !(within.0..within.1).contains(&(at & !AGAIN)) {
                // Before the `try`, the number is still zero.
                found.insert(0);
                continue;
            }
            waiting.extend(self.blocks.iter().filter(|(_, b)| b.end.exits().contains(&at)).map(|b| *b.0));
        }
        (found.len() == 1).then(|| found.first().copied())?
    }

    /// `catch` with `await`, for all those of a `try`.
    fn catches(&self, clause: usize) -> Option<Change> {
        let body = self.body.clauses[clause].body;
        let first = self.keeper(clause)?;
        let (number, _) = first.number?;
        let all: Vec<(usize, Keeper)> = (0..self.body.clauses.len()).filter(|i| self.body.clauses[*i].body == body).filter_map(|i| Some((i, self.keeper(i)?))).filter(|(_, k)| k.next == first.next && k.number.is_some_and(|n| n.0 == number)).collect();
        let mut other = self.decided(first.next, number, 0);
        // A block that only jumps is not a place of its own.
        while let Some(Block { stmts, end: End::Goto(t), .. }) = self.blocks.get(&other) {
            if !stmts.is_empty() || *t <= other || self.limit(other, *t).is_none_or(|l| *t >= l) {
                break;
            }
            other = *t;
        }
        let mut starts: Vec<(usize, u32, Vec<VarId>)> = Vec::new();
        for (i, k) in &all {
            let start = self.decided(first.next, number, k.number?.1);
            if start == first.next || start == other || starts.iter().any(|s| s.1 == start) {
                return None;
            }
            let names = match k.kept {
                Some(v) => self.copies(self.blocks.get(&first.next)?, v),
                None => self.filters.get(i).map(|f| f.0.clone()).unwrap_or_default(),
            };
            starts.push((*i, start, names));
        }
        // Where the code goes on after the `try`, whatever happened.
        let mut after: BTreeSet<u32> = self.leaving(body).into_iter().map(|l| l.1).filter(|t| *t != first.next).collect();
        after.insert(other);
        // So do the blocks that it leads to.
        let mut stop: BTreeSet<u32> = starts.iter().map(|s| s.1).chain([first.next]).collect();
        stop.extend(self.blocks.range(between(body)).map(|b| *b.0));
        after = after.iter().flat_map(|a| self.reached(*a, &stop)).chain(after.iter().copied()).collect();
        let all_starts: BTreeSet<u32> = starts.iter().map(|s| s.1).collect();
        let mut clauses = Vec::new();
        for (i, start, _) in &starts {
            // The code of an answer ends where another one starts, or what
            // comes after the `try`.
            let reached = self.reached(*start, &after);
            let next = all_starts.iter().chain(&after).copied().filter(|s| s > start).min();
            let end = next.or_else(|| self.blocks.keys().next_back().map(|k| (k & !AGAIN) + 1))?;
            if *start < self.body.clauses[*i].handler.1 || !reached.contains(start) {
                return None;
            }
            clauses.push((*i, (*start, end.min(self.limit(*start, body.0)?)), false));
        }
        let mut ends = Vec::new();
        for (at, t) in self.leaving(body) {
            // Others leave the `try` for good, as in the source.
            if t == first.next {
                ends.push((at, self.redirected(at, t, other)));
            }
        }
        // `throw;` is long there.
        for ((_, (from, to), _), (_, _, kept)) in clauses.iter().zip(&starts) {
            for (at, b) in self.blocks.range(between((*from, *to))) {
                if self.throws(*at, kept, None) {
                    let place = b.stmts.last().map_or(*at, |e| e.at);
                    ends.push((*at, End::Throw(None, place)));
                }
            }
        }
        Some(Change { clauses, ends, caught: starts.into_iter().map(|s| (s.1, s.2)).collect(), unused: (0, Vec::new()) })
    }
}

/// `return` inside a `try` that has to wait before the method ends. The value
/// goes from one variable to another on its way out.
fn return_at_once(body: &Body, lifted: &mut Lifted, vars: &[Var]) {
    let blocks = &lifted.blocks;
    let mut found: Vec<(u32, End)> = Vec::new();
    for (at, b) in blocks {
        let End::Goto(first) = b.end else { continue };
        let inside = |c: &(u32, u32), at: u32| (c.0..c.1).contains(&(at & !AGAIN));
        // Only when another way out of the same `try` goes elsewhere.
        let left: Vec<_> = body.clauses.iter().filter(|c| inside(&c.body, *at) && !inside(&c.body, first)).collect();
        let others = left.iter().any(|c| blocks.iter().filter(|(at, _)| inside(&c.body, **at)).flat_map(|(_, b)| b.end.exits()).any(|t| t != first && !inside(&c.body, t)));
        if !others {
            continue;
        }
        let mut passed: Vec<(VarId, &Expr)> = Vec::new();
        let mut next = first;
        let end = loop {
            let Some(b) = blocks.get(&next).filter(|_| passed.len() < 100) else { break None };
            let Some(all) = b.stmts.iter().map(|e| filled(e).filter(|f| matches!(f.1.kind, Kind::Var(_) | Kind::Int(_) | Kind::Null | Kind::Default))).collect::<Option<Vec<_>>>() else { break None };
            passed.extend(all);
            match &b.end {
                End::Goto(t) if *t != next => next = *t,
                End::Return(e, place) => break Some((e, *place)),
                _ => break None,
            }
        };
        let Some((value, place)) = end else { continue };
        let Some(mut e) = value.as_ref() else {
            found.push((*at, End::Return(None, place)));
            continue;
        };
        let mut to = passed.len();
        while let Kind::Var(v) = e.kind {
            let Some(i) = passed[..to].iter().rposition(|p| p.0 == v) else { break };
            (e, to) = (passed[i].1, i);
        }
        // What runs before the end must not change the value.
        if let Kind::Var(v) = e.kind {
            let changed = left.iter().any(|c| blocks.range(between(c.handler)).flat_map(|b| &b.1.stmts).filter_map(filled).any(|f| f.0 == v));
            if changed || vars[v].captured {
                continue;
            }
        }
        found.push((*at, End::Return(Some(e.clone()), place)));
    }
    for (at, end) in found {
        lifted.blocks.get_mut(&at).unwrap().end = end;
    }
    remove_unreachable(lifted);
}

/// The condition of an answer keeps the exception in several variables, for the
/// code after the `try`. Here it only has one.
fn filters(body: &Body, lifted: &mut Lifted, vars: &mut Vec<Var>, own: &mut BTreeSet<VarId>) -> Filters {
    let mut out = Filters::new();
    for (i, c) in body.clauses.iter().enumerate() {
        let Protection::Filter(start, end) = c.kind else { continue };
        let Some(caught) = lifted.caught.get(&start).copied() else { continue };
        let range = between((start, end));
        let mut names = vec![caught];
        let mut ty = None;
        for (v, value) in lifted.blocks.range(range.clone()).flat_map(|b| &b.1.stmts).filter_map(filled) {
            if matches!(bare(value).kind, Kind::Var(w) if names.contains(&w)) {
                names.push(v);
                if matches!(value.kind, Kind::As(_) | Kind::Cast(_)) && value.ty != Type::Object {
                    ty = Some(value.ty.clone());
                }
            }
        }
        // Those that only carry it to the first test stay as they are.
        let in_code = |v: &VarId| *v != caught && vars[*v].origin != Origin::Slot;
        let first = names.iter().position(in_code).unwrap_or(names.len());
        names.drain(..first);
        let (Some(last), Some(ty)) = (names.iter().copied().rfind(in_code), ty) else { continue };
        let elsewhere = lifted.blocks.iter().filter(|(at, _)| !range.contains(at)).flat_map(|b| &b.1.stmts).filter_map(filled).any(|f| f.0 == last && f.1.kind != Kind::Null);
        let new = if elsewhere || vars[last].ty != ty || !matches!(vars[last].origin, Origin::Local(_)) {
            vars.push(Var { origin: Origin::Local(usize::MAX), ty: ty.clone(), shared: false, pinned: false, captured: false, temporary: false, name: None, names: Vec::new() });
            own.insert(vars.len() - 1);
            vars.len() - 1
        } else {
            last
        };
        let mut is_first = true;
        for (_, b) in lifted.blocks.range_mut(range) {
            b.stmts.retain_mut(|e| {
                let sets = filled(e).is_some_and(|f| names.contains(&f.0));
                if let (true, true, Kind::Assign(place, _)) = (sets, is_first, &mut e.kind) {
                    (place.kind, place.ty) = (Kind::Var(new), ty.clone());
                    is_first = false;
                    return true;
                }
                !sets
            });
            b.stmts.iter_mut().chain(b.end.expr_mut()).for_each(|e| names.iter().for_each(|v| renamed(e, *v, new, &ty)));
        }
        out.insert(i, (names, new));
    }
    out
}

/// Puts back the answers that wait for something.
pub fn protect(body: &mut Body, lifted: &mut Lifted, vars: &mut Vec<Var>, own: &mut BTreeSet<VarId>) {
    let filters = filters(body, lifted, vars, own);
    // Those inside others come first in the list of clauses.
    let mut clause = 0;
    while clause < body.clauses.len() {
        let f = Finder { filters: &filters, body, blocks: &lifted.blocks, caught: &lifted.caught, defs: values(lifted) };
        let ch = f.catches(clause).or_else(|| f.finally(clause));
        if std::env::var("DBGW").is_ok() {
            if clause == 0 { for (at, b) in &lifted.blocks { eprintln!("  {at:x} {:?} {:x?}", b.stmts.iter().filter_map(filled).map(|f| (f.0, match &f.1.kind { Kind::Int(n) => format!("#{n}"), Kind::Var(v) => format!("v{v}"), Kind::Cast(c) | Kind::As(c) => format!("cast {:?}", if let Kind::Var(v) = c.kind { v } else { 999 }), _ => "?".into() })).collect::<Vec<_>>(), b.end.exits()); } }
            eprintln!("clause {clause} {:x?} {:?}: {}", (body.clauses[clause].body, body.clauses[clause].handler), body.clauses[clause].kind, ch.is_some());
            if let Some(c) = &ch { eprintln!("   {:x?} ends {:x?} caught {:x?}", c.clauses, c.ends.iter().map(|e| (e.0, e.1.exits())).collect::<Vec<_>>(), c.caught); }
        }
        let Some(change) = ch else {
            clause += 1;
            continue;
        };
        let mut thrown: Vec<(u32, Vec<VarId>, VarId)> = Vec::new();
        for (i, handler, is_finally) in change.clauses {
            let c = &mut body.clauses[i];
            lifted.starts.remove(&c.handler.0);
            let caught = lifted.caught.remove(&c.handler.0);
            lifted.blocks.retain(|at, _| !(c.handler.0..c.handler.1).contains(&(at & !AGAIN)));
            lifted.starts.insert(handler.0);
            if is_finally {
                c.kind = Protection::Finally;
            } else if let Some((v, names)) = caught.zip(change.caught.iter().find(|x| x.0 == handler.0).map(|x| &x.1)) {
                lifted.caught.insert(handler.0, v);
                let v = filters.get(&i).map_or(v, |f| f.1);
                thrown.push((handler.0, names.clone(), v));
                for kept in names.iter().copied().filter(|k| *k != v) {
                    let sets = |b: &Block| b.stmts.iter().filter_map(filled).any(|f| f.0 == kept);
                    if !lifted.blocks.range(between(handler)).any(|b| sets(b.1)) {
                        for (_, b) in lifted.blocks.range_mut(between(handler)) {
                            b.stmts.iter_mut().chain(b.end.expr_mut()).for_each(|e| renamed(e, kept, v, &vars[v].ty));
                        }
                        continue;
                    }
                    // The code also uses the variable for something else.
                    let b = lifted.blocks.get_mut(&handler.0).unwrap();
                    let (ty, at) = (vars[kept].ty.clone(), handler.0);
                    let value = Expr::new(Kind::Var(v), vars[v].ty.clone(), at);
                    b.stmts.insert(0, Expr::new(Kind::Assign(Expr::new(Kind::Var(kept), ty.clone(), at).boxed(), value.boxed()), ty, at));
                }
            }
            c.handler = handler;
        }
        if let Some(b) = lifted.blocks.get_mut(&change.unused.0) {
            b.stmts.retain(|e| filled(e).is_none_or(|f| !change.unused.1.contains(&f.0)));
        }
        for (at, end) in change.ends {
            if let Some(b) = lifted.blocks.get_mut(&at) {
                if matches!(end, End::Throw(None, _)) {
                    let names: Vec<VarId> = thrown.iter().flat_map(|c| c.1.iter().copied().chain([c.2])).collect();
                    let reads = |e: &Expr| {
                        let mut found = false;
                        e.walk(&mut |e| found |= matches!(&e.kind, Kind::Var(v) if names.contains(v)));
                        found
                    };
                    let first = b.stmts.iter().position(reads).unwrap_or(0);
                    b.stmts.truncate(first);
                }
                b.end = end;
            }
        }
        remove_unreachable(lifted);
        clause += 1;
    }
    return_at_once(body, lifted, vars);
}
