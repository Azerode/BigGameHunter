//! Separates the objects of a library that share a place of the stack, one after
//! the other, with other variables. Each one then has its own name.

use super::build::{library_objects, NamedSlot, StackObject};
use super::ir::*;
use super::tries::called;
use super::Context;
use crate::ctype::CType;
use crate::image::Abi;
use crate::packs::TextObject;
use std::collections::BTreeMap;

/// Which objects a place can hold, as bits: one for each object, and the lowest
/// for everything that is not known.
type Held = u32;

const OTHER: Held = 1;

/// The most objects of one place.
const MOST: usize = 30;

/// How the code uses a place of the stack.
#[derive(Clone, Copy, PartialEq)]
enum Use {
    /// Reads or writes this many bytes.
    Read(u8),
    Written(u8),
    /// Only its address.
    Address,
}

struct Place<'a, 'c> {
    cx: &'a Context<'c>,
    text: Option<TextObject>,
    /// The part of the stack.
    whole: StackObject,
    objects: Vec<NamedSlot>,
}

/// One use of the place: where it is, and which object it shows, if it does.
struct Seen {
    at: i64,
    way: Use,
    shows: Option<Held>,
    /// The object does not exist before, or after.
    starts: bool,
    ends: bool,
}

/// Runs while each variable still has one value.
pub fn find(cx: &Context, objects: &mut Vec<StackObject>, locals: &mut Vec<NamedSlot>, func: &mut Func) {
    // Symbols say what the variables are.
    if cx.program.symbols.functions.contains_key(&func.addr) {
        return;
    }
    let mut known = library_objects(cx.program, func.addr);
    for o in given(cx, func) {
        let same = |k: &NamedSlot| k.start == o.start || o.start >= k.start && o.end <= k.end && k.end - k.start > o.end - o.start;
        if !known.iter().any(same) {
            known.push(o);
        }
    }
    known.sort_by_key(|k| k.start);
    if known.is_empty() || func.blocks.len() > 4000 {
        return;
    }
    let mut lowest = objects.iter().map(|o| o.start).min().unwrap_or(0).min(0);
    let mut changed = false;
    for i in 0..objects.len() {
        let whole = objects[i].clone();
        let inside: Vec<NamedSlot> = known.iter().filter(|k| k.start >= whole.start && k.end <= whole.end).cloned().collect();
        if inside.is_empty() || inside.len() > MOST {
            continue;
        }
        let place = Place { cx, text: cx.program.pack.text_object(&cx.program.image), whole, objects: inside };
        let Some(uses) = place.separated(func) else {
            // The first ones of the place that do not share it.
            for o in &place.objects {
                if !locals.iter().any(|l| l.start < o.end && o.start < l.end) {
                    locals.push(o.clone());
                    changed = true;
                }
            }
            continue;
        };
        let mut moved = vec![0i64; place.objects.len()];
        for (n, o) in place.objects.iter().enumerate() {
            if uses.iter().flatten().any(|h| *h == bit(n)) {
                // Each one goes to a part of the stack that nothing uses.
                lowest = (lowest - (o.end - o.start) - 4096) & !15;
                moved[n] = lowest - o.start;
                objects.push(StackObject { start: lowest, end: lowest + o.end - o.start });
                locals.push(NamedSlot { start: lowest, end: lowest + o.end - o.start, ..o.clone() });
                locals.retain(|l| l.start != o.start);
            }
        }
        place.rename(func, &uses, &moved);
        changed = true;
    }
    if changed {
        super::build::number(cx.program, locals);
    }
}

/// The objects whose address functions receive. One that comes with two types is
/// not known.
fn given(cx: &Context, func: &Func) -> Vec<NamedSlot> {
    let program = cx.program;
    let first = u8::from(program.image.abi == Abi::X86);
    let mut found: BTreeMap<i64, Option<CType>> = BTreeMap::new();
    let mut look = |e: &Expr| {
        let Expr::Call(c) = e else { return };
        for (i, a) in c.args.iter().enumerate() {
            let Expr::Stack(k) = a else { continue };
            let known = if let Callee::Address(f) = c.callee { program.library.params.get(&(f, i as u8 + first)) } else { None };
            let Some(CType::Pointer(t)) = c.declared(i).or(known) else { continue };
            if matches!(&**t, CType::Record(r) if program.library.names.contains_key(r)) {
                let entry = found.entry(*k).or_insert_with(|| Some((**t).clone()));
                *entry = entry.take().filter(|old| *old == **t);
            }
        }
    };
    let all = func.blocks.iter().flat_map(|b| b.stmts.iter().flat_map(Stmt::exprs).chain(b.term.exprs()));
    all.for_each(|e| e.visit(&mut look));
    let slot = |(start, t): (i64, Option<CType>)| {
        let t = t?;
        let CType::Record(name) = &t else { return None };
        let size = program.symbols.records.get(name).map_or(0, |r| r.size) as i64;
        let name = program.library.names[name].to_string();
        (size > 0).then_some(NamedSlot { start, end: start + size, name, t })
    };
    found.into_iter().filter_map(slot).collect()
}

fn bit(n: usize) -> Held {
    2 << n
}

impl Place<'_, '_> {
    /// For each statement, the object of each use in turn, when every use has one
    /// and when at least two of them share memory.
    fn separated(&self, func: &Func) -> Option<Vec<Vec<Held>>> {
        let mut seen: Vec<Vec<Vec<Seen>>> = Vec::new();
        // Values that depend on the way are set at the end of the block before.
        let mut given: Vec<Vec<Seen>> = func.blocks.iter().map(|b| b.term.exprs().into_iter().flat_map(|e| self.uses(e)).collect()).collect();
        for (from, value) in func.blocks.iter().flat_map(|b| &b.phis).flat_map(|p| &p.args) {
            given[*from].extend(self.uses(value));
        }
        for (b, given) in func.blocks.iter().zip(given) {
            let mut all: Vec<Vec<Seen>> = b.stmts.iter().map(|s| self.statement(s)).collect();
            all.push(given);
            seen.push(all);
        }
        let shown = seen.iter().flatten().flatten().filter_map(|s| s.shows).fold(0, |a, b| a | b);
        if !self.conflicts(shown, &seen) {
            return None;
        }
        // What the place holds before and after each block.
        let step = |state: &mut Held, s: &Seen, forward: bool| {
            if let Some(shows) = s.shows {
                *state = if forward && s.ends || !forward && s.starts { 0 } else { shows };
            }
        };
        let count = func.blocks.len();
        let preds = func.predecessors();
        let (mut before, mut after) = (vec![0; count], vec![0; count]);
        let mut changed = true;
        while changed {
            changed = false;
            for b in 0..count {
                let mut state = preds[b].iter().map(|p| self.leaves(before[*p], &seen[*p], &step)).fold(0, |a, b| a | b);
                state |= before[b];
                changed |= state != before[b];
                before[b] = state;
            }
            for b in (0..count).rev() {
                let mut state = func.blocks[b].term.targets().iter().map(|t| self.enters(after[*t], &seen[*t], &step)).fold(0, |a, b| a | b);
                state |= after[b];
                changed |= state != after[b];
                after[b] = state;
            }
        }
        let mut out = Vec::new();
        for (b, all) in seen.iter().enumerate() {
            // From the end, what comes next for each use.
            let mut next = after[b];
            let mut following: Vec<Vec<Held>> = Vec::new();
            for s in all.iter().rev() {
                let mut own = Vec::new();
                for u in s.iter().rev() {
                    own.push(next);
                    step(&mut next, u, false);
                }
                own.reverse();
                following.push(own);
            }
            following.reverse();
            let mut last = before[b];
            for (s, following) in all.iter().zip(following) {
                let mut given = Vec::new();
                for (u, next) in s.iter().zip(following) {
                    given.push(match u.shows {
                        Some(shows) => shows,
                        None => self.choose(u, last, next)?,
                    });
                    step(&mut last, u, true);
                }
                out.push(given);
            }
        }
        Some(out)
    }

    fn leaves(&self, mut state: Held, seen: &[Vec<Seen>], step: &dyn Fn(&mut Held, &Seen, bool)) -> Held {
        seen.iter().flatten().for_each(|s| step(&mut state, s, true));
        state
    }

    fn enters(&self, mut state: Held, seen: &[Vec<Seen>], step: &dyn Fn(&mut Held, &Seen, bool)) -> Held {
        seen.iter().rev().flat_map(|s| s.iter().rev()).for_each(|s| step(&mut state, s, false));
        state
    }

    /// Whether two of the objects share memory, or one with something else.
    fn conflicts(&self, shown: Held, seen: &[Vec<Vec<Seen>>]) -> bool {
        let used = |n: usize| shown & bit(n) != 0;
        let all = || self.objects.iter().enumerate().filter(|o| used(o.0));
        let twice = all().any(|(i, a)| all().any(|(j, b)| i < j && a.start < b.end && b.start < a.end));
        let within = |at: i64| all().any(|(_, o)| (o.start..o.end).contains(&at));
        twice || seen.iter().flatten().flatten().any(|s| s.shows == Some(OTHER) && within(s.at))
    }

    /// The object of a use that shows nothing by itself.
    fn choose(&self, u: &Seen, last: Held, next: Held) -> Option<Held> {
        let can = self.holding(u.at, u.way);
        let fits = |h: Held| h.count_ones() == 1 && h & can != 0;
        // What is written is for later, and what is read was there.
        let order = if matches!(u.way, Use::Written(_)) { [next, last] } else { [last, next] };
        let clear = can.count_ones() == 1 || order.iter().all(|h| h.count_ones() < 2);
        order.into_iter().find(|h| fits(*h)).or(clear.then_some(OTHER))
    }

    /// The objects that have a place.
    fn holding(&self, at: i64, way: Use) -> Held {
        let size = if let Use::Read(n) | Use::Written(n) = way { i64::from(n) } else { 0 };
        let has = |o: &NamedSlot| at >= o.start && at + size <= o.end;
        self.objects.iter().enumerate().filter(|o| has(o.1)).fold(OTHER, |all, (n, _)| all | bit(n))
    }

    /// The object that starts at a place.
    fn starting(&self, at: i64) -> Option<usize> {
        self.objects.iter().position(|o| o.start == at)
    }

    fn is_text(&self, n: usize) -> bool {
        matches!((&self.objects[n].t, &self.text), (CType::Record(r), Some(t)) if t.record.trim_start_matches("struct ") == r || r == t.record)
    }

    fn statement(&self, s: &Stmt) -> Vec<Seen> {
        match s {
            Stmt::Assign(_, e, _) | Stmt::Eval(e, _) => self.uses(e),
            Stmt::Asm(..) => Vec::new(),
            Stmt::Store { addr, size, value, .. } => {
                let mut out = self.uses(value);
                let Expr::Stack(k) = addr else {
                    out.extend(self.uses(addr));
                    return out;
                };
                if self.has(*k) {
                    let mut seen = self.seen(*k, Use::Written(*size));
                    if let (Some(n), Some(t)) = (self.starting(*k).filter(|n| self.is_text(*n)), &self.text) {
                        if *value == Expr::Stack(k + t.small as i64) {
                            (seen.shows, seen.starts) = (Some(bit(n)), true);
                            out.iter_mut().for_each(|s| s.shows = Some(bit(n)));
                        } else if matches!(value, Expr::Addr(_) | Expr::Const(..)) {
                            // A text always has an address of its own there.
                            seen.shows = Some(OTHER);
                        }
                    }
                    // The lists of a program have no address of the program, nor of the
                    // stack.
                    let short = &self.cx.program.image.told.types.short;
                    let list = |o: &NamedSlot| (o.start..o.end).contains(k) && matches!(&o.t, CType::Record(r) if short.contains_key(r));
                    if matches!(value, Expr::Addr(_) | Expr::Stack(_)) && self.objects.iter().any(list) {
                        seen.shows = Some(OTHER);
                    }
                    out.push(seen);
                }
                out
            }
        }
    }

    fn has(&self, k: i64) -> bool {
        (self.whole.start..self.whole.end).contains(&k)
    }

    fn seen(&self, at: i64, way: Use) -> Seen {
        let shows = Some(OTHER).filter(|_| self.holding(at, way) == OTHER);
        Seen { at, way, shows, starts: false, ends: false }
    }

    /// The uses inside an expression, in the order of `rename`.
    fn uses(&self, e: &Expr) -> Vec<Seen> {
        let mut out = Vec::new();
        self.gather(e, &mut out);
        out
    }

    fn gather(&self, e: &Expr, out: &mut Vec<Seen>) {
        match e {
            Expr::Load { addr, size, .. } if matches!(**addr, Expr::Stack(_)) => {
                let Expr::Stack(k) = **addr else { return };
                if self.has(k) {
                    out.push(self.seen(k, Use::Read(*size)));
                }
            }
            Expr::Stack(k) => {
                if self.has(*k) {
                    out.push(self.seen(*k, Use::Address));
                }
            }
            Expr::Call(c) => {
                let name = called(self.cx, e);
                let role = |n: usize| self.is_text(n).then_some(()).and(self.text.as_ref()).zip(name.as_deref());
                for (i, a) in c.args.iter().enumerate() {
                    match a {
                        Expr::Stack(k) if self.has(*k) => {
                            let mut seen = self.seen(*k, Use::Address);
                            if let Some(n) = self.starting(*k) {
                                seen.shows = self.shown(c, i, n, name.as_deref());
                                if let Some((t, name)) = role(n).filter(|_| i == 0) {
                                    seen.ends = name == t.destructor;
                                    seen.starts = name == t.maker;
                                }
                            }
                            out.push(seen);
                        }
                        _ => self.gather(a, out),
                    }
                }
                if let Callee::Pointer(p) = &c.callee {
                    self.gather(p, out);
                }
            }
            _ => e.children().into_iter().for_each(|x| self.gather(x, out)),
        }
    }

    /// What an argument that is the address of a known object shows.
    fn shown(&self, c: &Call, argument: usize, n: usize, name: Option<&str>) -> Option<Held> {
        let own = Some(bit(n));
        if let Some(CType::Pointer(t)) = c.declared(argument).filter(|t| matches!(t, CType::Pointer(t) if matches!(**t, CType::Record(_)))) {
            return if **t == self.objects[n].t { own } else { Some(OTHER) };
        }
        let pack = self.cx.program.pack;
        if matches!(&self.objects[n].t, CType::Record(r) if self.cx.program.image.told.types.short.contains_key(r)) {
            // Functions that receive a list say it, when they are known.
            let first = u8::from(self.cx.program.image.abi == Abi::X86);
            let known = if let Callee::Address(f) = c.callee { self.cx.program.library.params.get(&(f, argument as u8 + first)) } else { None };
            return own.filter(|_| matches!(known, Some(CType::Pointer(t)) if **t == self.objects[n].t));
        }
        let Some(name) = name.filter(|_| argument == 0) else { return own };
        let method = pack.declared_types(name).is_some_and(|d| d.class.is_some());
        let known = pack.library_types(name, &self.cx.program.image).0;
        match known {
            Some(CType::Pointer(t)) if *t == self.objects[n].t => own,
            Some(CType::Pointer(_)) => Some(OTHER),
            // The object of a method of another class, or a result that has its
            // place there.
            _ if pack.made_by(name).is_some() => Some(OTHER),
            _ if method => None,
            _ => own,
        }
    }

    fn rename(&self, func: &mut Func, uses: &[Vec<Held>], moved: &[i64]) {
        let mut all = uses.iter();
        let mut last = Vec::new();
        for b in &mut func.blocks {
            for s in &mut b.stmts {
                let mut given = all.next().into_iter().flatten().copied();
                match s {
                    Stmt::Assign(_, e, _) | Stmt::Eval(e, _) => self.change(e, &mut given, moved),
                    Stmt::Asm(..) => {}
                    Stmt::Store { addr, value, .. } => {
                        self.change(value, &mut given, moved);
                        self.change(addr, &mut given, moved);
                    }
                }
            }
            let mut given = all.next().into_iter().flatten().copied();
            b.term.exprs_mut().into_iter().for_each(|e| self.change(e, &mut given, moved));
            last.push(given);
        }
        for (from, value) in func.blocks.iter_mut().flat_map(|b| &mut b.phis).flat_map(|p| &mut p.args) {
            self.change(value, &mut last[*from], moved);
        }
    }

    fn change(&self, e: &mut Expr, given: &mut dyn Iterator<Item = Held>, moved: &[i64]) {
        match e {
            Expr::Stack(k) if self.has(*k) => {
                let held = given.next().unwrap_or(OTHER);
                if held > OTHER {
                    *k += moved[held.trailing_zeros() as usize - 1];
                }
            }
            Expr::Call(c) => {
                c.args.iter_mut().for_each(|a| self.change(a, given, moved));
                if let Callee::Pointer(p) = &mut c.callee {
                    self.change(p, given, moved);
                }
            }
            _ => e.children_mut().into_iter().for_each(|x| self.change(x, given, moved)),
        }
    }
}
