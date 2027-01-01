//! From blocks and jumps to `if`, loops, `switch` and `try`.
//!
//! A block that only one other leads to goes inside it. The others come after
//! the closest block that all their paths go through. So a `goto` can always
//! reach its label, because it is in a list of statements around the jump.

use super::code::{Body, Clause, Protection};
use super::lift::{regions, Block, End, Lifted, AGAIN};
use super::signature::Type;
use super::simplify::clean;
use super::tree::*;
use std::collections::{BTreeMap, BTreeSet};

/// Where the jumps lead that do not need a `goto`.
#[derive(Clone, Copy, Default)]
struct Around {
    /// What runs next anyway.
    next: Option<u32>,
    /// What runs after the loop or `switch`.
    outside: Option<u32>,
    /// The start of the loop.
    again: Option<u32>,
}

/// Jumped to at the end of a `finally`.
const FINISHED: u32 = u32::MAX;

struct Flow<'a> {
    body: &'a Body,
    blocks: BTreeMap<u32, Block>,
    caught: &'a BTreeMap<u32, VarId>,
    vars: &'a [Var],
    regions: BTreeMap<u32, Vec<usize>>,
    /// Answers to exceptions that were not understood.
    lost: bool,
    /// Exceptions whose type a filter tells.
    retyped: Vec<(VarId, Type)>,
}

/// The blocks and `try` of one protected range, outside of those inside it.
struct Level {
    /// Exits of each one, inside this level.
    exits: BTreeMap<u32, Vec<u32>>,
    /// The clauses of each `try`, by its first block.
    tries: BTreeMap<u32, Vec<usize>>,
    /// Blocks that lead to each one, without those of the loop that it starts.
    before: BTreeMap<u32, BTreeSet<u32>>,
    /// Place in an order where a block comes after those that lead to it.
    order: BTreeMap<u32, usize>,
    /// Blocks that all the paths to each one go through last.
    parents: BTreeMap<u32, u32>,
    children: BTreeMap<u32, Vec<u32>>,
    loops: BTreeMap<u32, BTreeSet<u32>>,
    /// Blocks that come after a loop, although they are reached from inside.
    moved: BTreeSet<u32>,
    /// Blocks that come after another one, and not inside it.
    after: BTreeSet<u32>,
}

/// The place of a block in the original code.
fn place(at: u32) -> u32 {
    at & !AGAIN
}

/// The statements of a method, and whether something was not understood.
pub fn structure(body: &Body, lifted: &mut Lifted) -> Vec<Stmt> {
    let blocks = std::mem::take(&mut lifted.blocks);
    let regions = blocks.keys().map(|at| (*at, regions(body, *at))).collect();
    let mut f = Flow { body, blocks, caught: &lifted.caught, vars: &lifted.vars, regions, lost: false, retyped: Vec::new() };
    let mut out = f.level(&[], 0, Around::default());
    let (lost, retyped) = (f.lost, f.retyped);
    for (v, ty) in retyped {
        lifted.vars[v].ty = ty;
    }
    if lost {
        lifted.notes.insert("the condition of a `catch` was not recovered".into());
    }
    super::shape::shape(&mut out);
    out
}

impl Flow<'_> {
    fn clause(&self, part: usize) -> &Clause {
        &self.body.clauses[part / 3]
    }

    /// The blocks that are in all the parts of `inside`.
    fn members(&self, inside: &[usize]) -> Vec<u32> {
        self.regions.iter().filter(|(_, r)| inside.iter().all(|i| r.contains(i))).map(|(at, _)| *at).collect()
    }

    /// The outermost `try` that contains a block, below the parts of `inside`.
    fn outermost(&self, at: u32, inside: &[usize]) -> Option<usize> {
        let size = |part: usize| {
            let c = self.clause(part);
            c.body.1 - c.body.0
        };
        // The part of a `catch` belongs to the `try` of its clause.
        let parts = self.regions[&at].iter().filter(|p| !inside.contains(p) && !inside.iter().any(|i| i / 3 == **p / 3));
        parts.max_by_key(|p| (size(**p), std::cmp::Reverse(**p))).map(|p| p / 3)
    }

    /// Clauses that protect the same range and are written together.
    fn group(&self, clause: usize, inside: &[usize]) -> Vec<usize> {
        let c = &self.body.clauses;
        let is_catch = |i: usize| matches!(c[i].kind, Protection::Catch(_) | Protection::Filter(..));
        let same = (0..c.len()).filter(|i| c[*i].body == c[clause].body && !inside.iter().any(|p| p / 3 == *i));
        if is_catch(clause) { same.filter(|i| is_catch(*i)).collect() } else { vec![clause] }
    }

    /// Whether a block is in the answer to an exception of these clauses.
    fn answers(&self, at: u32, group: &[usize]) -> bool {
        self.regions[&at].iter().any(|p| p % 3 == 1 && group.contains(&(p / 3)))
    }

    fn look(&self, inside: &[usize]) -> Level {
        let mut node: BTreeMap<u32, u32> = BTreeMap::new();
        let mut tries = BTreeMap::new();
        for at in self.members(inside) {
            let start = match self.outermost(at, inside) {
                Some(clause) => {
                    let group = self.group(clause, inside);
                    let start = self.body.clauses[clause].body.0;
                    tries.entry(start).or_insert(group);
                    start
                }
                None => at,
            };
            node.insert(at, start);
        }
        let mut exits: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for (at, n) in &node {
            let list = exits.entry(*n).or_default();
            for to in self.blocks[at].end.exits() {
                if let Some(t) = node.get(&to) {
                    // A block always leads to itself in a loop, but a `try` only
                    // does from the answer to an exception.
                    if (t != n || !tries.contains_key(n) || to == *n && self.answers(*at, &tries[n])) && !list.contains(t) {
                        list.push(*t);
                    }
                }
            }
        }
        exits.values_mut().for_each(|e| e.sort_unstable_by_key(|t| place(*t)));
        Level { exits, tries, before: BTreeMap::new(), order: BTreeMap::new(), parents: BTreeMap::new(), children: BTreeMap::new(), loops: BTreeMap::new(), moved: BTreeSet::new(), after: BTreeSet::new() }
    }

    /// Writes a protected range, or the whole method.
    fn level(&mut self, inside: &[usize], start: u32, around: Around) -> Vec<Stmt> {
        let mut level = self.look(inside);
        if !level.exits.contains_key(&start) {
            return Vec::new();
        }
        level.analyse(start);
        self.node(&mut level, inside, start, around)
    }

    /// Writes a block with all those that only it leads to.
    fn node(&mut self, l: &mut Level, inside: &[usize], at: u32, around: Around) -> Vec<Stmt> {
        let mut out = vec![Stmt::Label(at)];
        let Some(body) = l.loops.get(&at).cloned() else {
            let after = l.following(at, |_| true);
            self.sequence(l, inside, at, after, around, &mut out);
            return out;
        };
        let exit = self.exit(l, at, &body, around);
        let mut after = l.following(at, |c| !body.contains(&c));
        if let Some(e) = exit.filter(|e| Some(*e) != around.next) {
            l.moved.insert(e);
            l.after.insert(e);
            after.retain(|a| *a != e);
            after.insert(0, e);
            // What it leads to cannot stay inside the loop either.
            let shared = l.shared(at, e, &body);
            l.moved.extend(&shared);
            after.extend(shared.into_iter().filter(|s| !after.contains(s)).collect::<Vec<_>>());
            after[1..].sort_by_key(|a| l.order[a]);
        }
        l.after.extend(&after);
        let first = after.first().copied().or(around.next);
        let mut code = Vec::new();
        let within = l.following(at, |c| body.contains(&c));
        self.sequence(l, inside, at, within, Around { next: Some(at), again: Some(at), outside: first }, &mut code);
        out.push(Stmt::Loop(code));
        self.rest(l, inside, after, around, &mut out);
        out
    }

    /// Writes one block, then those that come after it.
    fn sequence(&mut self, l: &mut Level, inside: &[usize], at: u32, after: Vec<u32>, around: Around, out: &mut Vec<Stmt>) {
        l.after.extend(&after);
        let next = after.first().copied().or(around.next);
        self.block(l, inside, at, Around { next, ..around }, out);
        self.rest(l, inside, after, around, out);
    }

    fn rest(&mut self, l: &mut Level, inside: &[usize], after: Vec<u32>, around: Around, out: &mut Vec<Stmt>) {
        for (i, a) in after.iter().enumerate() {
            let next = after.get(i + 1).copied().or(around.next);
            out.extend(self.node(l, inside, *a, Around { next, ..around }));
        }
    }

    /// The block where a loop leads when it stops.
    fn exit(&self, l: &Level, at: u32, body: &BTreeSet<u32>, around: Around) -> Option<u32> {
        let last = body.iter().map(|b| place(*b)).max().unwrap_or(0);
        let mut found: Vec<u32> = body.iter().flat_map(|b| &l.exits[b]).filter(|t| !body.contains(t)).copied().collect();
        found.sort_unstable_by_key(|t| place(*t));
        found.dedup();
        let own = |t: &u32| l.is_below(*t, at);
        // The condition of the loop is in its first block, or in the one that starts it again.
        let tests = body.iter().filter(|b| **b == at || l.exits[b].contains(&at));
        let mut by_test = tests.filter(|b| self.blocks.get(b).is_some_and(|b| matches!(b.end, End::Test(..)))).flat_map(|b| &l.exits[b]).copied();
        by_test
            .find(|t| !body.contains(t) && (place(*t) > last && own(t) || Some(*t) == around.next))
            .or_else(|| around.next.filter(|n| found.contains(n)))
            .or_else(|| found.iter().copied().find(|t| own(t) && place(*t) > last))
            .or_else(|| found.iter().copied().find(|t| own(t) && l.before[t].len() > 1))
    }

    fn jump(to: u32, around: Around) -> Vec<Stmt> {
        match Some(to) {
            t if t == around.next => Vec::new(),
            t if t == around.again => vec![Stmt::Continue],
            t if t == around.outside => vec![Stmt::Break],
            _ => vec![Stmt::Goto(to)],
        }
    }

    /// What a block leads to: the block itself if only this one does, or a jump.
    fn branch(&mut self, l: &mut Level, inside: &[usize], from: u32, to: u32, around: Around) -> Vec<Stmt> {
        let only = l.before.get(&to).is_some_and(|b| b.len() == 1 && b.contains(&from)) && l.parents.get(&to) == Some(&from);
        if only && !l.after.contains(&to) && !l.moved.contains(&to) {
            return self.node(l, inside, to, around);
        }
        Self::jump(to, around)
    }

    /// Writes the statements of one block or `try`, and what its end leads to.
    fn block(&mut self, l: &mut Level, inside: &[usize], at: u32, around: Around, out: &mut Vec<Stmt>) {
        if let Some(group) = l.tries.get(&at).cloned() {
            return self.protected(inside, &group, around, out);
        }
        let Some(b) = self.blocks.get_mut(&at) else { return };
        out.extend(std::mem::take(&mut b.stmts).into_iter().map(Stmt::Do));
        match std::mem::replace(&mut b.end, End::Nowhere) {
            End::Goto(t) => out.extend(self.branch(l, inside, at, t, around)),
            End::Test(c, t, f) => {
                let yes = self.branch(l, inside, at, t, around);
                let no = self.branch(l, inside, at, f, around);
                out.push(choice(c, (yes, t), (no, f)));
            }
            End::Switch(e, targets, other) => out.push(self.switch(l, inside, at, (e, targets, other), around)),
            End::Return(e, at) => out.push(Stmt::Return(e, at)),
            End::Throw(e, at) => out.push(Stmt::Throw(e, at)),
            End::Finished => out.extend(Self::jump(FINISHED, around)),
            End::Answer(e) => out.push(Stmt::Do(e)),
            End::Nowhere => out.push(Stmt::Do(Expr::new(Kind::Lost("the code stops here".into()), Type::Unknown, at))),
        }
    }

    fn switch(&mut self, l: &mut Level, inside: &[usize], at: u32, (e, targets, other): (Expr, Vec<u32>, u32), around: Around) -> Stmt {
        let mut sections: Vec<(u32, Section)> = Vec::new();
        let within = Around { outside: around.next, ..around };
        for (i, t) in targets.iter().enumerate().filter(|(_, t)| **t != other) {
            match sections.iter_mut().find(|s| s.0 == *t) {
                Some(s) => s.1.values.push(i as i64),
                None => sections.push((*t, Section { values: vec![i as i64], default: false, body: Vec::new() })),
            }
        }
        sections.push((other, Section { values: Vec::new(), default: true, body: Vec::new() }));
        for (t, s) in &mut sections {
            s.body = self.branch(l, inside, at, *t, within);
            if !ends(&s.body) {
                s.body.push(Stmt::Break);
            }
        }
        // Without a word about the other values, nothing happens for them.
        sections.retain(|(_, s)| !s.default || !matches!(s.body[..], [Stmt::Break]));
        Stmt::Switch(e, sections.into_iter().map(|s| s.1).collect())
    }

    fn protected(&mut self, inside: &[usize], group: &[usize], around: Around, out: &mut Vec<Stmt>) {
        let with = |part: usize| -> Vec<usize> { inside.iter().copied().chain([part]).collect() };
        let clauses: Vec<(usize, Clause)> = group.iter().map(|g| (*g, self.body.clauses[*g].clone())).collect();
        let start = clauses[0].1.body.0;
        let bodies: Vec<usize> = inside.iter().copied().chain(group.iter().map(|g| g * 3)).collect();
        let body = self.level(&bodies, start, around);
        let (mut catches, mut finally, mut fault) = (Vec::new(), None, None);
        for (i, c) in clauses {
            let answer = with(i * 3 + 1);
            match c.kind {
                Protection::Finally | Protection::Fault => {
                    let mut code = self.level(&answer, c.handler.0, Around { next: Some(FINISHED), ..Around::default() });
                    code.push(Stmt::Label(FINISHED));
                    *(if c.kind == Protection::Finally { &mut finally } else { &mut fault }) = Some(code);
                }
                Protection::Catch(_) => {
                    let var = self.caught.get(&c.handler.0).copied();
                    catches.push(Catch { ty: var.map(|v| self.vars[v].ty.clone()), var, when: None, body: self.level(&answer, c.handler.0, around) });
                }
                Protection::Filter(at, _) => {
                    let mut var = self.caught.get(&c.handler.0).copied();
                    let code = self.level(&with(i * 3 + 2), at, Around::default());
                    let asked = self.caught.get(&at).copied();
                    let (ty, when) = match asked.and_then(|v| filter(&code, v, self.vars)) {
                        Some(f) => {
                            // The answer uses the variable that the filter filled.
                            var = f.var.or(var);
                            if let Some(v) = var.filter(|_| f.var == asked) {
                                self.retyped.push((v, f.ty.clone()));
                            }
                            (Some(f.ty), f.when)
                        }
                        None => {
                            self.lost = true;
                            (None, Some(Expr::new(Kind::Lost("condition".into()), Type::Bool, at)))
                        }
                    };
                    catches.push(Catch { ty, var, when, body: self.level(&answer, c.handler.0, around) });
                }
            }
        }
        out.push(Stmt::Try { body, catches, finally, fault });
    }
}

/// An `if`, with the part that comes first in the original code first.
fn choice(c: Expr, (yes, t): (Vec<Stmt>, u32), (no, f): (Vec<Stmt>, u32)) -> Stmt {
    let empty = |s: &[Stmt]| s.iter().all(|s| matches!(s, Stmt::Label(_)));
    match (empty(&yes), empty(&no)) {
        (true, true) => Stmt::Do(c),
        (true, false) => Stmt::If(not(c), no, yes),
        (false, true) => Stmt::If(c, yes, no),
        _ if place(f) < place(t) => Stmt::If(not(c), no, yes),
        _ => Stmt::If(c, yes, no),
    }
}

/// What a filter asks: the type of the exception, the variable that keeps it,
/// and a condition.
struct Filter {
    ty: Type,
    var: Option<VarId>,
    when: Option<Expr>,
}

type Values = BTreeMap<VarId, Expr>;

/// Computes what a filter answers, as one expression.
fn answer(code: &[Stmt], values: &mut Values) -> Option<Option<Expr>> {
    let mut last = None;
    for s in code {
        match s {
            Stmt::Label(_) => {}
            Stmt::Do(Expr { kind: Kind::Assign(place, value), .. }) if matches!(place.kind, Kind::Var(_)) => {
                let Kind::Var(v) = place.kind else { return None };
                let value = known(value, values);
                values.insert(v, value);
            }
            Stmt::Do(e) => last = Some(known(e, values)),
            Stmt::If(c, yes, no) => {
                let c = known(c, values);
                let (mut first, mut second) = (values.clone(), values.clone());
                (answer(yes, &mut first)?.is_none() && answer(no, &mut second)?.is_none()).then_some(())?;
                for (v, a) in first {
                    let value = match second.remove(&v) {
                        Some(b) if b != a => Expr::new(Kind::Choose(Box::new([c.clone(), a, b])), Type::I4, c.at),
                        _ => a,
                    };
                    values.insert(v, value);
                }
                values.extend(second);
            }
            _ => return None,
        }
    }
    Some(last)
}

/// An expression with the known variables replaced by their values.
fn known(e: &Expr, values: &Values) -> Expr {
    let mut out = e.clone();
    fn go(e: &mut Expr, values: &Values) {
        if let Kind::Var(v) = e.kind {
            if let Some(value) = values.get(&v) {
                *e = value.clone();
            }
            return;
        }
        e.parts_mut().into_iter().for_each(|p| go(p, values));
    }
    go(&mut out, values);
    out
}

/// Usual filters first look at the type of the exception, then keep it in a
/// variable, then ask something about it.
fn filter(code: &[Stmt], caught: VarId, vars: &[Var]) -> Option<Filter> {
    let mut values = Values::new();
    let mut e = answer(code, &mut values)??;
    let is_caught = |e: &Expr| matches!(&e.kind, Kind::As(x) if x.kind == Kind::Var(caught));
    clean(&mut e);
    // `(caught is T) ? condition : 0`
    let (test, when) = match e.kind {
        Kind::Choose(three) => match *three {
            [c, yes, Expr { kind: Kind::Int(0), .. }] => (c, Some(yes)),
            [Expr { kind: Kind::Not(c), .. }, Expr { kind: Kind::Int(0), .. }, yes] => (*c, Some(yes)),
            _ => return None,
        },
        Kind::Both(a, b) => (*a, Some(*b)),
        _ => (e, None),
    };
    let ty = match test.kind {
        Kind::Is(x, ty) if x.kind == Kind::Var(caught) => ty,
        Kind::Truth(x) | Kind::Cast(x) if is_caught(&x) => x.ty,
        _ => return None,
    };
    let var = values.iter().find(|(v, e)| **v != caught && is_caught(e) && matches!(vars[**v].origin, Origin::Local(_))).map_or(caught, |(v, _)| *v);
    let when = when.map(|mut w| {
        fn put(e: &mut Expr, is_caught: &dyn Fn(&Expr) -> bool, var: VarId) {
            if is_caught(e) {
                e.kind = Kind::Var(var);
                return;
            }
            e.parts_mut().into_iter().for_each(|p| put(p, is_caught, var));
        }
        put(&mut w, &is_caught, var);
        clean(&mut w);
        w
    });
    Some(Filter { ty, var: Some(var), when: when.filter(|w| w.kind != Kind::Int(1)) })
}

impl Level {
    /// Finds the order, the parents and the loops.
    fn analyse(&mut self, start: u32) {
        let order = self.visit(start);
        self.order = order.iter().enumerate().map(|(i, n)| (*n, i)).collect();
        self.exits.retain(|n, _| self.order.contains_key(n));
        let mut before: BTreeMap<u32, BTreeSet<u32>> = order.iter().map(|n| (*n, BTreeSet::new())).collect();
        for (n, exits) in &self.exits {
            for t in exits {
                before.get_mut(t).unwrap().insert(*n);
            }
        }
        self.find_parents(&order, &before, start);
        let mut again = Vec::new();
        for n in &order {
            for t in self.exits[n].clone() {
                if self.is_below(*n, t) {
                    self.add_loop(t, *n, &before);
                    again.push((*n, t));
                }
            }
        }
        // Only now: a loop inside another one is found by its own way back.
        for (n, t) in again {
            before.get_mut(&t).unwrap().remove(&n);
        }
        for (n, p) in &self.parents {
            self.children.entry(*p).or_default().push(*n);
        }
        self.before = before;
    }

    /// Every block, after those that lead to it unless they are in a loop.
    fn visit(&self, start: u32) -> Vec<u32> {
        let mut out = Vec::new();
        let mut seen = BTreeSet::from([start]);
        let mut stack = vec![(start, 0)];
        while let Some((n, next)) = stack.last_mut() {
            // The last exits are visited first, so that the first ones come first.
            match self.exits[n].iter().rev().nth(*next) {
                Some(t) => {
                    *next += 1;
                    if seen.insert(*t) {
                        stack.push((*t, 0));
                    }
                }
                None => {
                    out.push(*n);
                    stack.pop();
                }
            }
        }
        out.reverse();
        out
    }

    fn find_parents(&mut self, order: &[u32], before: &BTreeMap<u32, BTreeSet<u32>>, start: u32) {
        let mut parents: BTreeMap<u32, u32> = BTreeMap::from([(start, start)]);
        loop {
            let mut changed = false;
            for n in &order[1..] {
                let mut best: Option<u32> = None;
                for p in before[n].iter().filter(|p| parents.contains_key(p)) {
                    best = Some(best.map_or(*p, |b| self.meet(&parents, b, *p)));
                }
                if let Some(b) = best {
                    changed |= parents.insert(*n, b) != Some(b);
                }
            }
            if !changed {
                break;
            }
        }
        parents.remove(&start);
        self.parents = parents;
    }

    fn meet(&self, parents: &BTreeMap<u32, u32>, mut a: u32, mut b: u32) -> u32 {
        while a != b {
            if self.order[&a] > self.order[&b] { a = parents[&a] } else { b = parents[&b] }
        }
        a
    }

    /// Whether all the paths to a block go through another one.
    fn is_below(&self, mut n: u32, above: u32) -> bool {
        while n != above {
            match self.parents.get(&n) {
                Some(p) => n = *p,
                None => return false,
            }
        }
        true
    }

    fn add_loop(&mut self, start: u32, end: u32, before: &BTreeMap<u32, BTreeSet<u32>>) {
        let mut waiting = vec![end];
        let mut found = std::mem::take(self.loops.entry(start).or_default());
        found.insert(start);
        while let Some(n) = waiting.pop() {
            if found.insert(n) {
                waiting.extend(&before[&n]);
            }
        }
        self.loops.insert(start, found);
    }

    /// Blocks outside of a loop that its exit and its inside both lead to.
    fn shared(&self, start: u32, exit: u32, body: &BTreeSet<u32>) -> Vec<u32> {
        let mut seen = BTreeSet::from([exit]);
        let mut waiting = vec![exit];
        while let Some(n) = waiting.pop() {
            waiting.extend(self.exits[&n].iter().filter(|t| !body.contains(t) && self.is_below(**t, start)).filter(|t| seen.insert(**t)));
        }
        // Those that only the exit leads to are written with it.
        seen.into_iter().filter(|n| !self.is_below(*n, exit) && self.parents.get(n).is_some_and(|p| body.contains(p))).collect()
    }

    /// The blocks to write after another one, in order.
    fn following(&self, at: u32, wanted: impl Fn(u32) -> bool) -> Vec<u32> {
        let inline = |c: &u32| {
            let only = self.before[c].len() == 1 && self.before[c].contains(&at);
            only && !self.tries.contains_key(&at)
        };
        let children = self.children.get(&at).into_iter().flatten().copied();
        let mut out: Vec<u32> = children.filter(|c| !self.moved.contains(c) && !inline(c) && wanted(*c)).collect();
        out.sort_by_key(|c| self.order[c]);
        out
    }
}
