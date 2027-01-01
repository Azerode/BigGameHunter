//! `switch` on values far from each other. The compiler first compares the
//! variable with one in the middle, then looks for the value on each side.

use super::code::Body;
use super::lift::{regions, Block, End, Lifted};
use super::signature::Type;
use super::tree::*;
use std::collections::{BTreeMap, BTreeSet};

/// More blocks than any `switch` needs.
const MOST: usize = 4_000;

/// Values next to each other that are looked at one by one.
const NEAR: i64 = 64;

/// Largest distance between the values of one `switch`.
const WIDEST: i64 = 4_096;

/// The tests that start at one block.
struct Tests<'a> {
    blocks: &'a BTreeMap<u32, Block>,
    var: VarId,
    inside: BTreeSet<u32>,
    /// Numbers that the tests name.
    numbers: BTreeSet<i64>,
}

/// The variable that a test compares with numbers, and nothing else.
fn tested(e: &Expr, numbers: &mut BTreeSet<i64>) -> Option<VarId> {
    match &e.kind {
        Kind::Var(v) if !matches!(e.ty, Type::I8 | Type::U8 | Type::I | Type::U | Type::R4 | Type::R8) => Some(*v),
        Kind::Not(x) => tested(x, numbers),
        Kind::Truth(x) => {
            numbers.insert(0);
            tested(x, numbers)
        }
        Kind::Binary { op: Op::Sub, checked: false, left, right, .. } => {
            let (Kind::Var(v), Kind::Int(n)) = (&left.kind, &right.kind) else { return None };
            numbers.insert(*n);
            Some(*v)
        }
        Kind::Compare { left, right, .. } => {
            let Kind::Int(n) = right.kind else { return None };
            // `x - 5 <= 3` also names 8.
            let first = if let Kind::Binary { right, .. } = &left.kind { if let Kind::Int(f) = right.kind { f } else { 0 } } else { 0 };
            numbers.extend([n, n.wrapping_add(first)]);
            tested(left, numbers)
        }
        _ => None,
    }
}

fn eval(e: &Expr, value: i32) -> Option<i32> {
    Some(match &e.kind {
        Kind::Var(_) => value,
        Kind::Int(n) => *n as i32,
        Kind::Truth(x) => i32::from(eval(x, value)? != 0),
        Kind::Not(x) => i32::from(eval(x, value)? == 0),
        Kind::Binary { left, right, .. } => eval(left, value)?.wrapping_sub(eval(right, value)?),
        Kind::Compare { test, unsigned, left, right } => {
            let (a, b) = (eval(left, value)?, eval(right, value)?);
            let order = if *unsigned { (a as u32).cmp(&(b as u32)) } else { a.cmp(&b) };
            i32::from(match test {
                Test::Eq => order.is_eq(),
                Test::Ne => order.is_ne(),
                Test::Lt => order.is_lt(),
                Test::Le => order.is_le(),
                Test::Gt => order.is_gt(),
                Test::Ge => order.is_ge(),
            })
        }
        _ => return None,
    })
}

impl Tests<'_> {
    fn add(&mut self, at: u32, first: bool) -> bool {
        let Some(b) = self.blocks.get(&at).filter(|b| first || b.stmts.is_empty()) else { return false };
        let (End::Test(c, ..) | End::Switch(c, ..)) = &b.end else { return false };
        let mut numbers = BTreeSet::new();
        if tested(c, &mut numbers) != Some(self.var) {
            return false;
        }
        if let End::Switch(c, all, _) = &b.end {
            let first = if let Kind::Binary { .. } = c.kind { numbers.first().copied().unwrap_or(0) } else { 0 };
            numbers.extend([first, first + all.len() as i64]);
        }
        self.numbers.append(&mut numbers);
        self.inside.insert(at);
        true
    }

    /// Where a value leads.
    fn leads(&self, mut at: u32, value: i32) -> Option<u32> {
        for _ in 0..=self.inside.len() {
            if !self.inside.contains(&at) {
                return Some(at);
            }
            at = match &self.blocks[&at].end {
                End::Test(c, yes, no) => if eval(c, value)? != 0 { *yes } else { *no },
                End::Switch(c, all, other) => usize::try_from(eval(c, value)?).ok().and_then(|n| all.get(n)).copied().unwrap_or(*other),
                _ => return None,
            };
        }
        None
    }

    /// Whether one of the tests cuts the values in two parts, with more tests
    /// in each. An author would not write that.
    fn is_divided(&self) -> bool {
        self.inside.iter().any(|at| match &self.blocks[at].end {
            End::Test(Expr { kind: Kind::Compare { test, left, .. }, .. }, yes, no) => {
                let order = matches!(test, Test::Lt | Test::Le | Test::Gt | Test::Ge);
                order && matches!(left.kind, Kind::Var(_)) && self.inside.contains(yes) && self.inside.contains(no)
            }
            _ => false,
        })
    }
}

/// What replaces the tests that start at a block.
fn find(body: &Body, blocks: &BTreeMap<u32, Block>, at: u32) -> Option<End> {
    let End::Test(c, ..) = &blocks[&at].end else { return None };
    let var = tested(c, &mut BTreeSet::new())?;
    let mut t = Tests { blocks, var, inside: BTreeSet::new(), numbers: BTreeSet::new() };
    t.add(at, true);
    let place = regions(body, at);
    let mut waiting = blocks[&at].end.exits();
    while let Some(next) = waiting.pop() {
        if t.inside.len() < MOST && !t.inside.contains(&next) && regions(body, next) == place && t.add(next, false) {
            waiting.extend(blocks[&next].end.exits());
        }
    }
    if !t.is_divided() || t.numbers.iter().any(|n| i32::try_from(*n).is_err()) {
        return None;
    }
    // Between two numbers that the tests name, all the values are the same.
    let (least, most) = (i64::from(i32::MIN), i64::from(i32::MAX));
    let mut points: BTreeSet<i64> = t.numbers.iter().chain(&[0]).flat_map(|n| [n - 1, *n, n + 1]).filter(|n| (least..=most).contains(n)).collect();
    let pairs: Vec<(i64, i64)> = points.iter().copied().zip(points.iter().copied().skip(1)).collect();
    let mut others = vec![least, most];
    for (a, b) in pairs {
        if b - a <= NEAR { points.extend(a + 1..b) } else { others.push(a + 1) }
    }
    let other = t.leads(at, least as i32)?;
    for n in others {
        (t.leads(at, n as i32)? == other).then_some(())?;
    }
    let mut cases: BTreeMap<i64, u32> = BTreeMap::new();
    for n in points {
        let to = t.leads(at, n as i32)?;
        if to != other {
            cases.insert(n, to);
        }
    }
    let (first, last) = (*cases.keys().next()?, *cases.keys().next_back()?);
    if cases.len() < 3 || last - first > WIDEST {
        return None;
    }
    let first = if first >= 0 && last <= WIDEST { 0 } else { first };
    let to = (first..=last).map(|n| cases.get(&n).copied().unwrap_or(other)).collect();
    let mut what = None;
    c.walk(&mut |e| {
        if matches!(e.kind, Kind::Var(_)) {
            what = Some(e.clone());
        }
    });
    let what = Expr { at: c.at, ..what? };
    let e = if first == 0 { what } else { Expr::new(Kind::Binary { op: Op::Sub, unsigned: false, checked: false, left: what.boxed(), right: Expr::int(first, c.at).boxed() }, Type::I4, c.at) };
    Some(End::Switch(e, to, other))
}

/// Puts back each `switch` on values far from each other. Whether there was one.
pub fn restore(body: &Body, lifted: &mut Lifted) -> bool {
    let mut changed = false;
    let places: Vec<u32> = lifted.blocks.keys().copied().collect();
    for at in places {
        if let Some(end) = find(body, &lifted.blocks, at) {
            lifted.blocks.get_mut(&at).unwrap().end = end;
            changed = true;
        }
    }
    changed
}
