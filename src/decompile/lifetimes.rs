//! Places of the stack that hold several values one after the other.
//!
//! Compilers use the same place for one temporary after another, and give its
//! address to functions that only use it during the call. Each of these values
//! gets a place of its own here, so that those whose address is never used
//! become plain variables. Values that nothing reads disappear.

use super::ir::*;
use super::objects::{value_size, REFERENCE, VALUE};
use super::Context;
use std::collections::{BTreeMap, BTreeSet};

/// Distance between the new places of values that shared one.
const APART: i64 = 1 << 24;

/// What a statement does with a place, in order.
#[derive(Clone, Copy, PartialEq)]
enum Use {
    Read,
    /// The whole value changes.
    Write,
}

/// Places that only hold whole values, by their start.
struct Places(BTreeMap<i64, Extent>);

#[derive(Clone, Copy)]
struct Extent {
    size: i64,
    /// Every access begins at the start.
    single: bool,
}

impl Places {
    /// The start of the place that contains an address.
    fn of(&self, k: i64) -> Option<i64> {
        let (start, e) = self.0.range(..=k).next_back()?;
        (k < start + e.size).then_some(*start)
    }

    /// Whether writing some bytes at an address replaces the whole value there.
    fn replaces(&self, k: i64, size: u8) -> bool {
        self.0.get(&k).is_some_and(|e| e.single || i64::from(size) >= e.size)
    }

    fn find(cx: &Context, func: &Func) -> Places {
        let referred = references(func);
        let mut parts: Vec<(i64, i64)> = referred.iter().map(|(k, size)| (*k, *size)).collect();
        // Addresses that something else can use at any time or distance.
        let mut open: BTreeSet<i64> = BTreeSet::new();
        let mut look = |e: &Expr, parts: &mut Vec<(i64, i64)>| {
            uses(cx, e, &mut |k, at| match at {
                Some(size) => parts.push((k, size as i64)),
                None => drop(open.insert(k)),
            })
        };
        for b in &func.blocks {
            for s in &b.stmts {
                if !matches!(s, Stmt::Store { addr: Expr::Stack(_), value: Expr::Stack(k), .. } if referred.contains_key(k)) {
                    read_by(s).into_iter().for_each(|e| look(e, &mut parts));
                }
                if let Stmt::Store { addr: Expr::Stack(k), size, .. } = s {
                    parts.push((*k, i64::from(*size)));
                }
            }
            b.term.exprs().into_iter().for_each(|e| look(e, &mut parts));
        }
        parts.sort_unstable();
        let mut places: BTreeMap<i64, Extent> = BTreeMap::new();
        for (k, size) in parts.into_iter().filter(|p| p.0 < 0) {
            match places.last_entry() {
                Some(mut last) if k < last.key() + last.get().size => {
                    let start = *last.key();
                    let e = last.get_mut();
                    e.size = e.size.max(k + size - start);
                    e.single &= k == start;
                }
                _ => drop(places.insert(k, Extent { size, single: true })),
            }
        }
        // An address without a size can lead to all that comes after it.
        for k in open {
            places.retain(|start, e| start + e.size <= k);
        }
        // The code can use these at any time through their address.
        for (k, _) in referred {
            places.retain(|start, e| k < *start || start + e.size <= k);
        }
        Places(places)
    }
}

/// Places whose address is in a variant, with the size that its type tells.
fn references(func: &Func) -> BTreeMap<i64, i64> {
    let stores = || func.blocks.iter().flat_map(|b| &b.stmts).filter_map(|s| match s {
        Stmt::Store { addr: Expr::Stack(k), value, .. } => Some((*k, value)),
        _ => None,
    });
    let types: BTreeMap<i64, u16> = stores().filter_map(|(k, v)| Some((k, v.as_const()? as u16))).filter(|t| t.1 & REFERENCE != 0).collect();
    let mut found: BTreeMap<i64, i64> = BTreeMap::new();
    for (k, value) in stores() {
        if let (Expr::Stack(to), Some(t)) = (value, types.get(&(k - VALUE))) {
            let size = found.entry(*to).or_default();
            *size = value_size(t & !REFERENCE).max(*size);
        }
    }
    found
}

/// The expressions that a statement reads. The address that it writes to is not
/// one of them when it is fixed.
fn read_by(s: &Stmt) -> Vec<&Expr> {
    match s {
        Stmt::Store { addr: Expr::Stack(_), value, .. } => vec![value],
        s => s.exprs().collect(),
    }
}

/// Finds the addresses of the stack in an expression, with the number of bytes
/// that it uses there, when something tells it.
fn uses(cx: &Context, e: &Expr, found: &mut dyn FnMut(i64, Option<u64>)) {
    match e {
        Expr::Stack(k) => found(*k, None),
        Expr::Load { addr, size, .. } if matches!(**addr, Expr::Stack(_)) => {
            if let Expr::Stack(k) = **addr {
                found(k, Some((*size).into()));
            }
        }
        Expr::Call(c) => {
            for (i, a) in c.args.iter().enumerate() {
                match a {
                    Expr::Stack(k) => found(*k, cx.argument_extent(c, i)),
                    _ => uses(cx, a, found),
                }
            }
            if let Callee::Pointer(p) = &c.callee {
                uses(cx, p, found);
            }
        }
        _ => e.children().into_iter().for_each(|c| uses(cx, c, found)),
    }
}

/// What a statement does with the places, the reads first.
fn steps(cx: &Context, places: &Places, s: &Stmt) -> Vec<(i64, Use)> {
    let mut out = Vec::new();
    for e in read_by(s) {
        uses(cx, e, &mut |k, _| out.extend(places.of(k).map(|p| (p, Use::Read))));
    }
    if let Stmt::Store { addr: Expr::Stack(k), size, .. } = s {
        let change = if places.replaces(*k, *size) { Use::Write } else { Use::Read };
        out.extend(places.of(*k).map(|p| (p, change)));
    }
    out
}

/// Gives each value its own place. `handlers` are the blocks where an error
/// leads from anywhere: what they read stays where it is. Returns the places
/// that they read.
pub fn separate(cx: &Context, func: &mut Func, handlers: &BTreeSet<BlockId>) -> BTreeSet<i64> {
    // Lists of addresses that nothing reads any more hide other values.
    let (places, live, kept) = loop {
        let mut places = Places::find(cx, func);
        let mut live = live_places(cx, func, &places);
        let kept: BTreeSet<i64> = handlers.iter().flat_map(|h| live[*h].iter().copied()).collect();
        if !kept.is_empty() {
            places.0.retain(|k, _| !kept.contains(k));
            live = live_places(cx, func, &places);
        }
        if !remove_unread(cx, func, &places, &live) {
            break (places, live, kept);
        }
    };
    let mut values = Values { parents: Vec::new() };
    // The value that each place holds when a block starts.
    let mut inputs: Vec<Option<BTreeMap<i64, usize>>> = vec![None; func.blocks.len()];
    let first = live[0].iter().map(|k| (*k, values.fresh())).collect();
    inputs[0] = Some(first);
    let mut written: BTreeMap<(BlockId, usize), usize> = BTreeMap::new();
    let mut queue = vec![0];
    while let Some(b) = queue.pop() {
        let mut held = inputs[b].clone().unwrap_or_default();
        for (i, s) in func.blocks[b].stmts.iter().enumerate() {
            for (k, u) in steps(cx, &places, s) {
                if u == Use::Write {
                    held.insert(k, *written.entry((b, i)).or_insert_with(|| values.fresh()));
                }
            }
        }
        for t in func.blocks[b].term.targets() {
            let passed = held.iter().filter(|h| live[t].contains(h.0));
            match &mut inputs[t] {
                None => {
                    inputs[t] = Some(passed.map(|(k, v)| (*k, *v)).collect());
                    queue.push(t);
                }
                Some(old) => {
                    for (k, v) in passed {
                        match old.get(k) {
                            Some(other) => values.join(*other, *v),
                            None => {
                                old.insert(*k, *v);
                                queue.push(t);
                            }
                        }
                    }
                }
            }
        }
    }
    rename(cx, func, &places, &inputs, &written, &values);
    shorten_constants(cx, func);
    kept
}

/// Places whose value can be read later, at the start of each block.
fn live_places(cx: &Context, func: &Func, places: &Places) -> Vec<BTreeSet<i64>> {
    let mut live: Vec<BTreeSet<i64>> = vec![BTreeSet::new(); func.blocks.len()];
    let mut changed = true;
    while changed {
        changed = false;
        for b in (0..func.blocks.len()).rev() {
            let mut now = after(cx, func, places, &live, b);
            for s in func.blocks[b].stmts.iter().rev() {
                before(cx, places, s, &mut now);
            }
            if now != live[b] {
                live[b] = now;
                changed = true;
            }
        }
    }
    live
}

/// Places that are read after the last statement of a block.
fn after(cx: &Context, func: &Func, places: &Places, live: &[BTreeSet<i64>], b: BlockId) -> BTreeSet<i64> {
    let term = &func.blocks[b].term;
    let mut now: BTreeSet<i64> = term.targets().into_iter().flat_map(|t| live[t].iter().copied()).collect();
    term.exprs().into_iter().for_each(|e| uses(cx, e, &mut |k, _| now.extend(places.of(k))));
    now
}

fn before(cx: &Context, places: &Places, s: &Stmt, now: &mut BTreeSet<i64>) {
    for (k, u) in steps(cx, places, s).into_iter().rev() {
        match u {
            Use::Read => now.insert(k),
            Use::Write => now.remove(&k),
        };
    }
}

/// Returns whether there was something to remove.
fn remove_unread(cx: &Context, func: &mut Func, places: &Places, live: &[BTreeSet<i64>]) -> bool {
    let mut removed = false;
    for b in 0..func.blocks.len() {
        let mut now = after(cx, func, places, live, b);
        let stmts = std::mem::take(&mut func.blocks[b].stmts);
        let mut kept = Vec::with_capacity(stmts.len());
        for s in stmts.into_iter().rev() {
            let place = match &s {
                Stmt::Store { addr: Expr::Stack(k), value, .. } if !value.has_call() => places.of(*k),
                _ => None,
            };
            if place.is_some_and(|p| !now.contains(&p)) {
                removed = true;
                continue;
            }
            before(cx, places, &s, &mut now);
            kept.push(s);
        }
        kept.reverse();
        func.blocks[b].stmts = kept;
    }
    removed
}

/// The compiler clears four bytes for a value that takes two.
fn shorten_constants(cx: &Context, func: &mut Func) {
    let mut sizes: BTreeMap<i64, u64> = BTreeMap::new();
    let constant = |s: &Stmt| matches!(s, Stmt::Store { value: Expr::Const(..), .. });
    for b in &func.blocks {
        let mut look = |e: &Expr| {
            uses(cx, e, &mut |k, size| {
                let largest = sizes.entry(k).or_default();
                *largest = size.unwrap_or(u64::MAX).max(*largest);
            })
        };
        b.stmts.iter().flat_map(read_by).for_each(&mut look);
        b.term.exprs().into_iter().for_each(&mut look);
        for s in b.stmts.iter().filter(|s| !constant(s)) {
            if let Stmt::Store { addr: Expr::Stack(k), size, .. } = s {
                let largest = sizes.entry(*k).or_default();
                *largest = u64::from(*size).max(*largest);
            }
        }
    }
    for s in func.blocks.iter_mut().flat_map(|b| &mut b.stmts) {
        let Stmt::Store { addr: Expr::Stack(k), size: size @ 4, value: Expr::Const(c, bytes), .. } = s else { continue };
        if let Some(needed @ (1 | 2)) = sizes.get(k) {
            *size = *needed as u8;
            (*c, *bytes) = (*c & mask(*size), *size);
        }
    }
}

/// Values, where some turn out to be the same one.
struct Values {
    parents: Vec<usize>,
}

impl Values {
    fn fresh(&mut self) -> usize {
        self.parents.push(self.parents.len());
        self.parents.len() - 1
    }

    fn root(&self, mut v: usize) -> usize {
        while self.parents[v] != v {
            v = self.parents[v];
        }
        v
    }

    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.root(a), self.root(b));
        self.parents[a.max(b)] = a.min(b);
    }
}

type Held = BTreeMap<i64, usize>;

fn rename(cx: &Context, func: &mut Func, places: &Places, inputs: &[Option<Held>], written: &BTreeMap<(BlockId, usize), usize>, values: &Values) {
    // The first value of each place stays there.
    let mut numbers: BTreeMap<(i64, usize), i64> = BTreeMap::new();
    let mut counts: BTreeMap<i64, i64> = BTreeMap::new();
    let mut moved = |k: i64, held: &Held| {
        let Some((p, v)) = places.of(k).and_then(|p| Some((p, values.root(*held.get(&p)?)))) else { return k };
        let count = counts.entry(p).or_default();
        let number = *numbers.entry((p, v)).or_insert_with(|| {
            *count += 1;
            *count - 1
        });
        k - number * APART
    };
    let change = |e: &mut Expr, held: &Held, moved: &mut dyn FnMut(i64, &Held) -> i64| {
        e.visit_mut(&mut |e| {
            if let Expr::Stack(k) = e {
                *k = moved(*k, held);
            }
        })
    };
    for b in 0..func.blocks.len() {
        let mut held = inputs[b].clone().unwrap_or_default();
        for i in 0..func.blocks[b].stmts.len() {
            let s = &mut func.blocks[b].stmts[i];
            let writes: Vec<i64> = steps(cx, places, s).into_iter().filter(|u| u.1 == Use::Write).map(|u| u.0).collect();
            match s {
                Stmt::Store { addr: Expr::Stack(k), value, .. } => {
                    change(value, &held, &mut moved);
                    held.extend(writes.iter().map(|p| (*p, written.get(&(b, i)).copied().unwrap_or(0))));
                    *k = moved(*k, &held);
                }
                s => s.exprs_mut().into_iter().for_each(|e| change(e, &held, &mut moved)),
            }
        }
        func.blocks[b].term.exprs_mut().into_iter().for_each(|e| change(e, &held, &mut moved));
    }
}
