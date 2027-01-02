//! Names of the source for the values that registers hold. The symbols say
//! where each variable is, from an instruction to another.

use super::build::frame_start;
use super::ir::*;
use super::Context;
use crate::symbols::{Place, Spot};
use std::collections::{BTreeMap, BTreeSet};

/// One variable at one place, for some instructions.
#[derive(Debug, Clone, Copy)]
struct Range {
    start: u64,
    end: u64,
    variable: u32,
    /// Zero for the variables of the function itself.
    inner: u8,
}

/// What the symbols of a function say, by place.
#[derive(Default)]
pub struct Sources {
    registers: BTreeMap<VarId, Vec<Range>>,
    stack: BTreeMap<i64, Vec<Range>>,
}

impl Sources {
    pub fn of(cx: &Context, addr: u64, frame: [Option<i64>; 3]) -> Sources {
        let mut out = Sources::default();
        let Some(f) = cx.program.symbols.functions.get(&addr) else { return out };
        // A block that is written twice has the same variables twice. They are one,
        // unless both are needed at the same time.
        let mut first: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        let mut same: Vec<usize> = Vec::new();
        for (i, m) in f.moving.iter().enumerate() {
            let known = first.entry(&m.name).or_default();
            let twin = known.iter().copied().find(|n| (f.moving[*n].inner, &f.moving[*n].t) == (m.inner, &m.t));
            if twin.is_none() {
                known.push(i);
            }
            same.push(twin.unwrap_or(i));
        }
        for p in &f.places {
            let Place { variable, at, start, end } = *p;
            let Some(&variable) = same.get(variable) else { continue };
            let inner = f.moving[variable].inner;
            let range = Range { start, end, variable: variable as u32, inner };
            match at {
                Spot::Register(n) => {
                    let own = cx.program.image.abi.is_arm64() && usize::from(n) < VECTOR;
                    let n = if own { crate::arm64::location(n) } else { n };
                    out.registers.entry(n.into()).or_default().push(range);
                }
                Spot::Frame(base, offset) => {
                    if let Some(base) = frame_start(cx, base, frame) {
                        out.stack.entry(base.wrapping_add(offset)).or_default().push(range);
                    }
                }
            }
        }
        out
    }

    /// The same, by variable of a function that is about to get one for each value.
    pub fn spots(&self, func: &Func) -> Spots {
        let mut out: BTreeMap<VarId, Ranges> = BTreeMap::new();
        for (v, ranges) in &self.registers {
            out.insert(*v, Ranges::new(ranges));
        }
        for (v, var) in func.vars.iter().enumerate().filter(|_| !self.stack.is_empty()) {
            if let Origin::StackSlot(k) = var.origin {
                if let Some(ranges) = self.stack.get(&k) {
                    out.insert(v, Ranges::new(ranges));
                }
            }
        }
        Spots(out)
    }
}

/// The ranges of one place, in order.
struct Ranges(Vec<Range>);

/// Ranges that start before an instruction, and that are looked at to find the
/// ones that reach it.
const BACK: usize = 64;

impl Ranges {
    fn new(ranges: &[Range]) -> Ranges {
        let mut all = ranges.to_vec();
        all.sort_by_key(|r| (r.start, r.inner, r.variable));
        Ranges(all)
    }

    /// The variable that is there before an instruction runs, among those that
    /// came after `since`.
    fn at(&self, addr: u64, since: Option<u64>) -> Option<Range> {
        let end = self.0.partition_point(|r| r.start <= addr);
        let near = self.0[..end].iter().rev().take(BACK);
        near.filter(|r| r.end > addr && since.is_none_or(|s| r.start > s)).min_by_key(|r| (r.inner, r.start, r.variable)).copied()
    }
}

/// The places of a function that the symbols describe, by variable.
pub struct Spots(BTreeMap<VarId, Ranges>);

impl Spots {
    /// Names what the function received.
    pub fn received(&self, func: &mut Func, entries: &BTreeMap<VarId, VarId>) {
        for (place, v) in entries {
            let known = self.0.get(place).and_then(|s| s.at(func.addr, None)).map(|r| r.variable);
            // A parameter that is always at the same place is no variable of the
            // list, but it is not one of the others either.
            let known = known.or((!self.0.is_empty()).then(|| u32::MAX - *place as u32));
            func.vars[*v].source = known.map(|variable| Named { variable, own: true });
        }
    }

    /// Gives a name to the value that a place has now. The function itself says
    /// more than the ones copied inside it.
    fn name(&self, func: &mut Func, place: VarId, new: Option<Range>, current: &Current) {
        let Some(new) = new else { return };
        let Some(&v) = current.get(&place).and_then(|s| s.last()) else { return };
        let new = Named { variable: new.variable, own: new.inner == 0 };
        if func.vars[v].source.is_none_or(|old| new.own && !old.own) {
            func.vars[v].source = Some(new);
        }
    }
}

type Current = BTreeMap<VarId, Vec<VarId>>;

/// Follows the instructions of one block.
pub struct Walk<'a> {
    spots: &'a Spots,
    last: u64,
    /// Places written since the last instruction.
    written: Vec<VarId>,
}

impl Walk<'_> {
    pub fn start<'a>(spots: &'a Spots, func: &mut Func, addr: u64, current: &Current) -> Walk<'a> {
        for (place, ranges) in &spots.0 {
            spots.name(func, *place, ranges.at(addr, None), current);
        }
        Walk { spots, last: addr, written: Vec::new() }
    }

    pub fn wrote(&mut self, place: VarId) {
        if self.spots.0.contains_key(&place) {
            self.written.push(place);
        }
    }

    /// Everything before this instruction has run.
    pub fn reach(&mut self, func: &mut Func, addr: u64, current: &Current) {
        if addr == self.last || self.spots.0.is_empty() {
            return;
        }
        for place in std::mem::take(&mut self.written) {
            self.spots.name(func, place, self.spots.0[&place].at(addr, None), current);
        }
        if addr > self.last {
            for (place, ranges) in &self.spots.0 {
                self.spots.name(func, *place, ranges.at(addr, Some(self.last)), current);
            }
        }
        self.last = addr;
    }
}

/// A value that is copied to the register of a variable is that variable, except
/// what the function received.
pub fn follow_copies(func: &mut Func, entries: &BTreeMap<VarId, VarId>) {
    let mut from: BTreeMap<VarId, VarId> = BTreeMap::new();
    for s in func.blocks.iter().flat_map(|b| &b.stmts) {
        let Stmt::Assign(v, e, _) = s else { continue };
        let mut e = e;
        while let Expr::Cast(Cast::Zext | Cast::Trunc, _, _, inner) = e {
            e = inner;
        }
        if let Expr::Var(w) = *e {
            from.insert(*v, w);
        }
    }
    let received: BTreeSet<VarId> = entries.values().copied().collect();
    from.retain(|_, w| !received.contains(w));
    for v in 0..func.vars.len() {
        let Some(source) = func.vars[v].source else { continue };
        let mut at = v;
        for _ in 0..16 {
            match from.get(&at) {
                Some(&w) if func.vars[w].source.is_none() => at = w,
                _ => break,
            }
            func.vars[at].source = Some(source);
        }
    }
}
