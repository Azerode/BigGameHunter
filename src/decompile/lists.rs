//! Recognises what a program does with the lists of its library, which compilers
//! copy into it: making an empty one, adding to it, moving it and giving its
//! memory back. The source has one word for each, so there is one call.

use super::build::NamedSlot;
use super::copied::{apart, values_in, without_casts};
use super::graph::{remove_unreachable, reverse_postorder};
use super::ir::*;
use super::signature::Param;
use super::Context;
use crate::ctype::CType;
use crate::packs::ListCalls;
use crate::symbols::Record;
use std::collections::{BTreeMap, BTreeSet};

/// The most blocks that one addition takes.
const LARGEST: usize = 12;

/// How often to look for additions.
const ROUNDS: usize = 4;

/// The largest alignment of an element.
const MOST_ALIGNED: u64 = 64;

/// What each part of a list is, after its first letters in the structure.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Part {
    Capacity,
    Address,
    Length,
}

const PARTS: [Part; 3] = [Part::Capacity, Part::Address, Part::Length];

/// The address of a list: a variable or the stack, and a distance.
pub type Place = (Expr, i64);

pub struct Finder<'f> {
    pub func: &'f Func,
    pub cx: &'f Context<'f>,
    locals: &'f [NamedSlot],
    /// The structures that parameters lead to.
    params: &'f BTreeMap<VarId, String>,
    /// Those of the lists that a call makes larger.
    grown: Vec<(Place, String)>,
    pub values: BTreeMap<VarId, &'f Expr>,
    /// Where each variable gets its value, and the number of the statement.
    pub set: BTreeMap<VarId, (BlockId, usize)>,
    pub preds: Vec<Vec<BlockId>>,
}

/// Runs while each variable still has one value.
pub fn find(cx: &Context, locals: &[NamedSlot], params: &[Param], vars: &[Option<VarId>], func: &mut Func) {
    let Some(calls) = cx.program.pack.list_calls() else { return };
    let types = &cx.program.image.told.types;
    if types.short.is_empty() {
        return;
    }
    let lists = |t: &CType| if let CType::Record(r) = t { Some(r.clone()).filter(|r| types.short.contains_key(r)) } else { None };
    let received = params.iter().zip(vars).filter_map(|(p, v)| match cx.received(func.addr, p.place)? {
        CType::Pointer(t) => Some(((*v)?, lists(&t)?)),
        _ => None,
    });
    let received: BTreeMap<VarId, String> = received.collect();
    // Their places are not in the final form yet, so they are found again later.
    let grows = func.blocks.iter().flat_map(|b| &b.stmts).any(|s| matches!(s, Stmt::Eval(Expr::Call(c), _) if grown(cx, c).is_some()));
    if !grows && received.is_empty() && !locals.iter().any(|l| lists(&l.t).is_some()) {
        return;
    }
    let mut changed = false;
    changed |= each_block(cx, locals, &received, func, &|f, b| f.made(b, &calls));
    changed |= each_block(cx, locals, &received, func, &|f, b| f.moved(b));
    changed |= joined(cx, locals, &received, func);
    // After one addition, the next one has only one way before it.
    for _ in 0..ROUNDS {
        if !each_block(cx, locals, &received, func, &|f, b| f.added(b, &calls)) {
            break;
        }
        changed = true;
    }
    changed |= each_block(cx, locals, &received, func, &|f, b| f.freed(b, &calls));
    if changed {
        remove_unreachable(func);
        drop_dead(func);
        super::optimize::optimize(func, &cx.program.image);
    }
}

/// The structure of the list that a call makes larger.
pub fn grown(cx: &Context, c: &Call) -> Option<String> {
    let types = &cx.program.image.told.types;
    let by_target = if let Callee::Address(a) = c.callee { types.receives.get(&a) } else { None };
    match types.receives.get(&c.site).or(by_target)? {
        CType::Pointer(t) => if let CType::Record(r) = &**t { Some(r.clone()).filter(|r| types.short.contains_key(r)) } else { None },
        _ => None,
    }
}

/// Changes to a function.
#[derive(Default)]
struct Change {
    /// Statements that go away, then one to put after all those of a block that
    /// come before a position.
    gone: Vec<(BlockId, usize)>,
    put: Vec<(BlockId, usize, Stmt)>,
    /// The new end of a block.
    jump: Option<(BlockId, BlockId)>,
    /// Statements that write at some distance from what a call gives, instead of
    /// another address: the block, the position and the distance.
    moved: Vec<(BlockId, usize, i64)>,
    /// New values for the variables of a block that depend on where the code
    /// comes from.
    phis: Vec<(BlockId, VarId, Settled)>,
}

/// What a variable that depended on the way holds.
enum Settled {
    /// The same value on all ways.
    Same(Expr),
    /// A part of the list, once the call is done.
    Read(Expr),
}

impl Change {
    fn apply(self, func: &mut Func) {
        let mut put = self.put;
        let mut result = 0;
        if !self.moved.is_empty() {
            result = func.new_var(func.word, Origin::Temp);
            if let Some((_, _, s @ Stmt::Eval(..))) = put.first_mut() {
                let from = s.origins();
                if let Stmt::Eval(Expr::Call(c), _) = s {
                    c.size = func.word;
                    c.result = Some(CType::Void.pointer());
                    *s = Stmt::Assign(result, Expr::Call(c.clone()), from);
                }
            }
        }
        let call = put.first().map_or(0, |p| p.1);
        for (b, v, how) in self.phis {
            func.blocks[b].phis.retain(|p| p.var != v);
            let (at, e) = match how {
                Settled::Same(e) => (0, e),
                Settled::Read(e) => (call, e),
            };
            let from = Origins::at(func.blocks[b].addr);
            put.push((b, at, Stmt::Assign(v, e, from)));
        }
        let blocks: BTreeSet<BlockId> = self.gone.iter().map(|g| g.0).chain(put.iter().map(|p| p.0)).collect();
        for b in blocks {
            let old = std::mem::take(&mut func.blocks[b].stmts);
            let count = old.len();
            let mut new = Vec::with_capacity(count + 1);
            for (i, mut s) in old.into_iter().map(Some).chain([None]).enumerate() {
                if let (Some(Stmt::Store { addr, .. }), Some((_, _, distance))) = (&mut s, self.moved.iter().find(|m| (m.0, m.1) == (b, i))) {
                    let element = Expr::Var(result);
                    *addr = if *distance == 0 { element } else { Expr::bin(Bin::Add, func.word, element, Expr::int(*distance as u64, func.word)) };
                }
                new.extend(put.iter().filter(|p| p.0 == b && p.1 == i).map(|p| p.2.clone()));
                new.extend(s.filter(|_| !self.gone.contains(&(b, i))));
            }
            func.blocks[b].stmts = new;
        }
        if let Some((b, to)) = self.jump {
            func.blocks[b].term = Term::Jump(to);
        }
    }
}

/// Looks at each block until nothing changes there.
fn each_block(cx: &Context, locals: &[NamedSlot], params: &BTreeMap<VarId, String>, func: &mut Func, look: &dyn Fn(&Finder, BlockId) -> Option<Change>) -> bool {
    let mut changed = false;
    let mut f: Option<Change> = None;
    let mut b = 0;
    let mut again = 0;
    while b < func.blocks.len() {
        let mut finder = Finder::new(cx, locals, params, func);
        while b < func.blocks.len() {
            f = look(&finder, b);
            if f.is_some() {
                break;
            }
            b += 1;
            again = 0;
        }
        finder.values.clear();
        let Some(change) = f.take() else { break };
        change.apply(func);
        // Blocks keep their numbers, but some are no longer reached.
        forget_unreachable(func);
        changed = true;
        again += 1;
        if again > 200 {
            b += 1;
            again = 0;
        }
    }
    changed
}

/// Puts together what the compiler wrote twice.
fn joined(cx: &Context, locals: &[NamedSlot], params: &BTreeMap<VarId, String>, func: &mut Func) -> bool {
    let mut changed = false;
    let mut b = 0;
    while b < func.blocks.len() {
        let finder = Finder::new(cx, locals, params, func);
        let branches = (b..func.blocks.len()).filter(|&b| matches!(func.blocks[b].term, Term::Branch(..)));
        let Some((at, twins)) = branches.into_iter().find_map(|b| Some((b, finder.twins(b)?))) else { break };
        drop(finder);
        twins.apply(func);
        forget_unreachable(func);
        changed = true;
        b = at + 1;
    }
    changed
}

/// Empties the blocks that nothing reaches, without another number for the rest.
fn forget_unreachable(func: &mut Func) {
    let reached: BTreeSet<BlockId> = reverse_postorder(func).into_iter().collect();
    for (b, block) in func.blocks.iter_mut().enumerate() {
        if reached.contains(&b) {
            block.phis.iter_mut().for_each(|p| p.args.retain(|a| reached.contains(&a.0)));
        } else {
            block.phis.clear();
            block.stmts.clear();
            block.term = Term::Stop;
        }
    }
}

/// Forgets the values that only serve to compute each other.
fn drop_dead(func: &mut Func) {
    let mut needs: BTreeMap<VarId, BTreeSet<VarId>> = BTreeMap::new();
    let mut live: Vec<VarId> = Vec::new();
    let vars = |e: &Expr, to: &mut dyn FnMut(VarId)| e.visit(&mut |e| if let Expr::Var(v) = e { to(*v) });
    for b in &func.blocks {
        for p in &b.phis {
            let of = needs.entry(p.var).or_default();
            p.args.iter().for_each(|a| vars(&a.1, &mut |v| _ = of.insert(v)));
        }
        for s in &b.stmts {
            match s {
                Stmt::Assign(x, e, _) if !e.has_call() => {
                    let of = needs.entry(*x).or_default();
                    vars(e, &mut |v| _ = of.insert(v));
                }
                _ => s.exprs().into_iter().for_each(|e| vars(e, &mut |v| live.push(v))),
            }
        }
        b.term.exprs().into_iter().for_each(|e| vars(e, &mut |v| live.push(v)));
    }
    let mut seen: BTreeSet<VarId> = BTreeSet::new();
    while let Some(v) = live.pop() {
        if seen.insert(v) {
            live.extend(needs.get(&v).into_iter().flatten());
        }
    }
    for b in &mut func.blocks {
        b.phis.retain(|p| seen.contains(&p.var));
        b.stmts.retain(|s| !matches!(s, Stmt::Assign(v, e, _) if !seen.contains(v) && !e.has_call()));
    }
}

impl<'f> Finder<'f> {
    fn new(cx: &'f Context<'f>, locals: &'f [NamedSlot], params: &'f BTreeMap<VarId, String>, func: &'f Func) -> Finder<'f> {
        let mut set = BTreeMap::new();
        for (b, block) in func.blocks.iter().enumerate() {
            for (i, s) in block.stmts.iter().enumerate() {
                if let Stmt::Assign(v, _, _) = s {
                    set.insert(*v, (b, i));
                }
            }
        }
        let mut f = Finder { func, cx, locals, params, grown: Vec::new(), values: values_in(func), set, preds: func.predecessors() };
        for s in func.blocks.iter().flat_map(|b| &b.stmts) {
            let Stmt::Eval(Expr::Call(c), _) = s else { continue };
            if let (Some(name), Some(a)) = (grown(cx, c), c.args.first()) {
                let place = f.place(a);
                if !f.grown.iter().any(|g| g.0 == place) {
                    f.grown.push((place, name));
                }
            }
        }
        f
    }

    fn value<'e>(&'e self, e: &'e Expr) -> &'e Expr {
        let mut e = e;
        for _ in 0..10 {
            let Expr::Var(v) = e else { break };
            let Some(value) = self.values.get(v) else { break };
            e = value;
        }
        e
    }

    pub fn place(&self, e: &Expr) -> Place {
        let (mut base, mut distance) = apart(e);
        for _ in 0..10 {
            let next = self.value(&base);
            if *next == base || !matches!(next, Expr::Stack(_) | Expr::Var(_) | Expr::Bin(..)) {
                break;
            }
            let (b, more) = apart(next);
            if b == base {
                break;
            }
            (base, distance) = (b, distance.wrapping_add(more));
        }
        (base, distance)
    }

    fn address(&self, (base, distance): &Place) -> Expr {
        match base {
            Expr::Stack(k) => Expr::Stack(k.wrapping_add(*distance)),
            _ if *distance == 0 => base.clone(),
            _ => Expr::bin(Bin::Add, self.func.word, base.clone(), Expr::int(*distance as u64, self.func.word)),
        }
    }

    /// The structure of the list at a place.
    fn list(&self, (base, distance): &Place) -> Option<&str> {
        let short = &self.cx.program.image.told.types.short;
        let known = match base {
            Expr::Stack(k) => {
                let l = self.locals.iter().find(|l| l.start == k + distance);
                l.and_then(|l| if let CType::Record(r) = &l.t { Some(r.as_str()).filter(|r| short.contains_key(*r)) } else { None })
            }
            Expr::Var(v) if *distance == 0 => self.params.get(v).map(String::as_str),
            _ => None,
        };
        known.or_else(|| self.grown.iter().find(|(p, _)| p.1 == *distance && p.0 == *base).map(|g| g.1.as_str()))
    }

    fn record(&self, name: &str) -> Option<&Record> {
        self.cx.program.symbols.records.get(name)
    }

    /// Where a list keeps a part. All lists keep them in the same order.
    fn offset(&self, part: Part) -> i64 {
        let types = &self.cx.program.image.told.types;
        let first = types.short.keys().find_map(|r| self.record(r)).and_then(|r| r.fields.first()).is_none_or(|f| f.name == "capacity");
        let word = i64::from(self.func.word);
        match part {
            Part::Capacity => if first { 0 } else { word },
            Part::Address => if first { word } else { 0 },
            Part::Length => 2 * word,
        }
    }

    fn size(&self) -> u8 {
        3 * self.func.word
    }

    /// The part of a known list that an expression reads.
    fn part_read(&self, e: &Expr) -> Option<(Place, Part)> {
        let Expr::Load { addr, size, float: false } = self.value(without_casts(e)) else { return None };
        (*size == self.func.word).then(|| self.part_at(addr))?
    }

    fn part_at(&self, addr: &Expr) -> Option<(Place, Part)> {
        let (base, distance) = self.place(addr);
        PARTS.into_iter().map(|p| ((base.clone(), distance.wrapping_sub(self.offset(p))), p)).find(|(place, _)| self.list(place).is_some())
    }

    fn reads(&self, e: &Expr, list: &Place, part: Part) -> bool {
        self.part_read(e).is_some_and(|(l, p)| l == *list && p == part)
    }

    /// Which part of a known list a statement writes, and the value.
    pub fn writes<'s>(&self, s: &'s Stmt) -> Option<(Place, Part, &'s Expr)> {
        let Stmt::Store { addr, size, float: false, value, .. } = s else { return None };
        let (place, part) = self.part_at(addr).filter(|_| *size == self.func.word)?;
        Some((place, part, value))
    }

    /// The type of the elements of a list.
    fn element(&self, list: &Place) -> Option<CType> {
        let record = self.record(self.list(list)?)?;
        record.fields.iter().find_map(|f| if let CType::Pointer(t) = &f.t { Some((**t).clone()) } else { None })
    }

    /// The call of a function on a list. The first parameter is the list.
    fn call(&self, name: &str, list: &Place, more: Vec<Expr>, site: u64, from: Origins) -> Option<Stmt> {
        let record = self.list(list)?;
        let kind = record.split('_').next().unwrap_or(record);
        let mut args = vec![self.address(list)];
        args.extend(more);
        let mut types = vec![CType::Record(record.into()).pointer()];
        let size = |t: &CType| t.size(self.func.word);
        match &args[1..] {
            [e] => types.extend(self.element(list).filter(|t| !matches!(e, Expr::Load { size: s, .. } if u64::from(*s) != size(t).into()))),
            [_, _] => types.extend([self.element(list)?.pointer(), CType::Int(self.func.word, false)]),
            _ => {}
        }
        let callee = Callee::Import(format!("{kind}_{name}"));
        Some(Stmt::Eval(Expr::Call(Box::new(Call { site, callee, args, types, guessed_from: usize::MAX, size: 0, float: false, result: None })), from))
    }

    /// Whether a statement only computes a value, without a look at memory.
    pub fn is_quiet(s: &Stmt) -> bool {
        matches!(s, Stmt::Assign(_, e, _) if !e.has_call())
    }

    /// The three parts of an empty list, written one after the other.
    fn made(&self, b: BlockId, calls: &ListCalls) -> Option<Change> {
        let stmts = &self.func.blocks[b].stmts;
        stmts.iter().enumerate().find_map(|(first, s)| {
            let (list, _, _) = self.writes(s)?;
            let mut written: Vec<(Part, usize)> = Vec::new();
            let mut from = Origins::default();
            for (i, s) in stmts.iter().enumerate().skip(first) {
                match self.writes(s).filter(|w| w.0 == list) {
                    Some((_, part, value)) => {
                        let c = self.value(value).as_const()?;
                        let empty = if part == Part::Address { c.is_power_of_two() && c <= MOST_ALIGNED } else { c == 0 };
                        if !empty || written.iter().any(|w| w.0 == part) {
                            return None;
                        }
                        written.push((part, i));
                        from.add(&s.origins());
                    }
                    None if self.beside(s, &list) => {}
                    None => return None,
                }
                if written.len() == PARTS.len() {
                    let site = from.addresses().first().copied().unwrap_or_default();
                    let gone = written.iter().map(|w| (b, w.1)).collect();
                    return Some(Change { gone, put: vec![(b, i, self.call(calls.new, &list, Vec::new(), site, from)?)], ..Change::default() });
                }
            }
            None
        })
    }

    /// Whether a statement has nothing to do with a place of three words.
    fn beside(&self, s: &Stmt, place: &Place) -> bool {
        match s {
            Stmt::Assign(_, e, _) => !e.has_call() && !e.any(&mut |e| matches!(e, Expr::Load { addr, size, .. } if !self.is_apart(addr, *size, place))),
            Stmt::Store { addr, size, value, .. } => !value.has_call() && self.is_apart(addr, *size, place),
            _ => false,
        }
    }

    /// Whether some bytes are not among the three words of a place.
    fn is_apart(&self, addr: &Expr, size: u8, (base, distance): &Place) -> bool {
        let (other, at) = self.place(addr);
        if other == *base {
            return at.saturating_add(size.into()) <= *distance || at >= distance.saturating_add(self.size().into());
        }
        // An object of the stack is not where the parameters lead.
        let stack = |e: &Expr| matches!(e, Expr::Stack(_));
        let param = |e: &Expr| matches!(e, Expr::Var(v) if self.func.vars[*v].param.is_some());
        stack(&other) && param(base) || param(&other) && stack(base)
    }

    /// The three words of a list, copied one by one.
    fn moved(&self, b: BlockId) -> Option<Change> {
        let stmts = &self.func.blocks[b].stmts;
        let word = self.func.word;
        let copied = |s: &Stmt| {
            let Stmt::Store { addr, size, float: false, value, .. } = s else { return None };
            let Expr::Load { addr: source, size: read, float: false } = self.value(value) else { return None };
            (*size == *read && (word..self.size()).contains(size)).then(|| (self.place(addr), self.place(source), *size))
        };
        stmts.iter().enumerate().find_map(|(first, s)| {
            let (to, from, _) = copied(s)?;
            let part = (0..PARTS.len() as i64).find(|n| {
                let back = |p: &Place| (p.0.clone(), p.1.wrapping_sub(n * i64::from(word)));
                self.list(&back(&from)).is_some() || self.list(&back(&to)).is_some()
            })?;
            let distance = part * i64::from(word);
            let (to, from) = ((to.0, to.1.wrapping_sub(distance)), (from.0, from.1.wrapping_sub(distance)));
            let mut found: Vec<(i64, usize)> = Vec::new();
            let mut bytes = BTreeSet::new();
            for (i, s) in stmts.iter().enumerate().skip(first) {
                let part = copied(s).and_then(|(t, f, size)| {
                    let n = t.1.wrapping_sub(to.1);
                    (t.0 == to.0 && f.0 == from.0 && f.1.wrapping_sub(from.1) == n && (0..=i64::from(self.size()) - i64::from(size)).contains(&n)).then_some((n, size))
                });
                match part {
                    Some((n, size)) if found.iter().all(|x| x.0 != n) => {
                        found.push((n, i));
                        bytes.extend(n..n + i64::from(size));
                    }
                    Some(_) => return None,
                    None if self.beside(s, &to) && !matches!(s, Stmt::Store { addr, size, .. } if !self.is_apart(addr, *size, &from)) => {}
                    None => return None,
                }
                if bytes.len() < self.size().into() {
                    continue;
                }
                // Nothing wrote there since the program read the parts.
                let begin = found.iter().map(|(_, i)| self.read_at(&stmts[*i], b, *i)).min()??;
                let safe = |s: &Stmt| Self::is_quiet(s) || matches!(s, Stmt::Store { addr, size, value, .. } if !value.has_call() && self.is_apart(addr, *size, &from));
                if !stmts[begin..first].iter().all(safe) || to == from {
                    return None;
                }
                let mut origins = Origins::default();
                found.iter().for_each(|(_, i)| origins.add(&stmts[*i].origins()));
                let record = self.list(&from).or_else(|| self.list(&to))?;
                let value = Expr::load(self.address(&from), self.size());
                let same = Call { site: 0, callee: Callee::Same, args: vec![value], types: Vec::new(), guessed_from: usize::MAX, size: self.size(), float: false, result: Some(CType::Record(record.into())) };
                let value = Expr::Call(Box::new(same));
                let store = Stmt::Store { addr: self.address(&to), size: self.size(), float: false, value, from: origins };
                return Some(Change { gone: found.iter().map(|f| (b, f.1)).collect(), put: vec![(b, i, store)], ..Change::default() });
            }
            None
        })
    }

    /// Where the value that a statement writes was read, in the same block.
    fn read_at(&self, s: &Stmt, b: BlockId, at: usize) -> Option<usize> {
        let Stmt::Store { value, .. } = s else { return None };
        let mut e = value;
        let mut last = at;
        for _ in 0..10 {
            let Expr::Var(v) = e else { break };
            let (block, i) = *self.set.get(v)?;
            if block != b {
                return None;
            }
            last = i;
            e = self.values[v];
        }
        Some(last)
    }

    /// `if (capacity != 0) free(address)`.
    fn freed(&self, b: BlockId, calls: &ListCalls) -> Option<Change> {
        let block = &self.func.blocks[b];
        let Term::Branch(Expr::Bin(op @ (Bin::Ne | Bin::Eq), _, x, y), yes, no) = &block.term else { return None };
        let (frees, after) = if *op == Bin::Ne { (*yes, *no) } else { (*no, *yes) };
        let x = if y.is_const(0) { x } else { return None };
        let (list, _) = self.part_read(x).filter(|p| p.1 == Part::Capacity)?;
        let inside = &self.func.blocks[frees];
        if self.preds[frees].len() != 1 || !self.joins(frees, after) {
            return None;
        }
        let (Stmt::Eval(Expr::Call(call), from), before) = inside.stmts.split_last()? else { return None };
        let types = &self.cx.program.image.told.types;
        let gives = matches!(call.callee, Callee::Address(a) if types.frees.contains(&a));
        let address = call.args.first()?;
        if !gives || !before.iter().all(Self::is_quiet) || !self.reads(address, &list, Part::Address) {
            return None;
        }
        if !self.unchanged(x, &list, b) || !self.unchanged(address, &list, b) {
            return None;
        }
        // Both ways give the same values to what follows.
        let given = |p: &Phi, from: BlockId| p.args.iter().find(|a| a.0 == from).map(|a| a.1.clone());
        let same = |p: &Phi| given(p, b).is_some() && given(p, b) == given(p, frees);
        if matches!(inside.term, Term::Jump(_)) && !self.func.blocks[after].phis.iter().all(same) {
            return None;
        }
        let from = from.clone().with(&block.from).with(&inside.from);
        let call = self.call(calls.free, &list, Vec::new(), call.site, from)?;
        Some(Change { put: vec![(b, block.stmts.len(), call)], jump: Some((b, after)), ..Change::default() })
    }

    /// Whether the code goes on in the same way after one block and at another.
    fn joins(&self, one: BlockId, after: BlockId) -> bool {
        let end = &self.func.blocks[after];
        match &self.func.blocks[one].term {
            Term::Jump(t) => *t == after,
            Term::Return(values) => {
                let nothing = values.iter().all(|e| matches!(e, Expr::Unknown(..) | Expr::Var(_)));
                end.stmts.is_empty() && matches!(&end.term, Term::Return(others) if others == values || nothing && others.iter().all(|e| matches!(e, Expr::Unknown(..))))
            }
            _ => false,
        }
    }

    /// Whether nothing changed a list between when the program read a part and
    /// the end of a block.
    fn unchanged(&self, part: &Expr, list: &Place, end: BlockId) -> bool {
        let mut read = None;
        let mut e = without_casts(part);
        while let Expr::Var(v) = e {
            let Some(at) = self.set.get(v) else { break };
            read = Some(*at);
            e = without_casts(self.values[v]);
        }
        let Some((start, at)) = read else { return true };
        let same = |s: &Stmt| !self.changes(s, list);
        let block = |b: BlockId| &self.func.blocks[b].stmts;
        // What gives the memory back also reads the address there.
        if start == end || self.preds[start] == [end] {
            return block(start)[at..].iter().all(same);
        }
        // The blocks between the two.
        let mut todo = vec![end];
        let mut seen = BTreeSet::new();
        while let Some(b) = todo.pop() {
            if b == start {
                continue;
            }
            if seen.insert(b) {
                if !block(b).iter().all(same) {
                    return false;
                }
                todo.extend(&self.preds[b]);
            }
        }
        block(start)[at..].iter().all(same)
    }

    /// Whether a statement can write a part of a list: a function can when it
    /// receives the place for its result.
    fn changes(&self, s: &Stmt, list: &Place) -> bool {
        let stored = matches!(s, Stmt::Store { addr, size, .. } if {
            let (base, _) = self.place(addr);
            base == list.0 && !self.is_apart(addr, *size, list)
        });
        let given = |e: &Expr| matches!(e, Expr::Call(c) if c.args.first().is_some_and(|a| self.place(a) == *list));
        stored || s.exprs().into_iter().any(|e| e.any(&mut |e| given(e)))
    }

    /// A check that there is a place left, a call that makes the list larger, the
    /// new elements, and the new length.
    fn added(&self, b: BlockId, calls: &ListCalls) -> Option<Change> {
        let block = &self.func.blocks[b];
        let Term::Branch(test, yes, no) = &block.term else { return None };
        let mut list = None;
        test.visit(&mut |e| {
            if let Some((l, Part::Capacity)) = Some(e).filter(|e| matches!(e, Expr::Var(_) | Expr::Load { .. })).and_then(|e| self.part_read_through(e)) {
                list = list.take().or(Some(l));
            }
        });
        let list = list?;
        [*yes, *no].into_iter().find_map(|slow| {
            let grow = self.grows(slow, &list).filter(|_| self.preds[slow] == [b])?;
            let (region, end) = self.region(b, slow, &list)?;
            self.replaced(b, slow, grow, &region, end, &list, calls)
        })
    }

    /// The part of a list, also when the variable depends on the way.
    fn part_read_through(&self, e: &Expr) -> Option<(Place, Part)> {
        self.part_read(e).or_else(|| {
            let Expr::Var(v) = self.value(e) else { return None };
            let phi = self.phi(*v)?;
            phi.args.iter().find_map(|a| self.part_read(&a.1))
        })
    }

    fn phi(&self, v: VarId) -> Option<&Phi> {
        self.func.blocks.iter().flat_map(|b| &b.phis).find(|p| p.var == v)
    }

    /// The call that makes a list larger, when a block does only that.
    fn grows(&self, b: BlockId, list: &Place) -> Option<&Stmt> {
        let mut others = self.func.blocks[b].stmts.iter().filter(|s| !Self::is_quiet(s));
        let one = others.next().filter(|_| others.next().is_none())?;
        let Stmt::Eval(Expr::Call(c), _) = one else { return None };
        (grown(self.cx, c).is_some() && c.args.first().is_some_and(|a| self.place(a) == *list)).then_some(one)
    }

    /// The blocks between the check and the one that writes the new length.
    fn region(&self, start: BlockId, slow: BlockId, list: &Place) -> Option<(BTreeSet<BlockId>, BlockId)> {
        let ends = |b: BlockId| self.func.blocks[b].stmts.iter().any(|s| self.writes(s).is_some_and(|(l, p, _)| l == *list && p == Part::Length));
        let mut region = BTreeSet::from([slow]);
        let mut todo = self.func.blocks[start].term.targets();
        todo.extend(self.func.blocks[slow].term.targets());
        let mut end = None;
        while let Some(b) = todo.pop() {
            if b == start || region.len() > LARGEST {
                return None;
            }
            if ends(b) {
                if end.is_some_and(|e| e != b) {
                    return None;
                }
                end = Some(b);
            } else if b == slow || region.insert(b) {
                let targets = self.func.blocks[b].term.targets();
                if !matches!(self.func.blocks[b].term, Term::Jump(_) | Term::Branch(..)) {
                    return None;
                }
                todo.extend(targets.into_iter().filter(|t| !region.contains(t)));
            }
        }
        let end = end?;
        let own = |b: BlockId| self.preds[b].iter().all(|p| *p == start || region.contains(p));
        (region.iter().all(|b| own(*b)) && own(end)).then_some((region, end))
    }

    #[allow(clippy::too_many_arguments)]
    fn replaced(&self, start: BlockId, slow: BlockId, grow: &Stmt, region: &BTreeSet<BlockId>, end: BlockId, list: &Place, calls: &ListCalls) -> Option<Change> {
        let stmts = &self.func.blocks[end].stmts;
        let (at, length) = stmts.iter().enumerate().find_map(|(i, s)| self.writes(s).filter(|w| w.0 == *list && w.1 == Part::Length).map(|w| (i, w.2)))?;
        let mut from = grow.origins().with(&self.func.blocks[start].from).with(&stmts[at].origins());
        // What the code puts in its place, in the blocks before and in the last.
        let mut puts: Vec<(BlockId, usize, Put)> = Vec::new();
        for b in region.iter().filter(|b| **b != slow) {
            for (i, s) in self.func.blocks[*b].stmts.iter().enumerate().filter(|(_, s)| !Self::is_quiet(s)) {
                puts.push((*b, i, self.put(s, list, region)?));
            }
        }
        let mut last = at;
        for (i, s) in stmts.iter().enumerate() {
            if i == at || Self::is_quiet(s) {
                continue;
            }
            match self.put(s, list, region) {
                Some(p) => {
                    puts.push((end, i, p));
                    last = last.max(i);
                }
                None if i < at || puts.is_empty() => return None,
                None => break,
            }
        }
        if puts.iter().all(|p| p.0 == end) && !matches!(&puts[..], [(_, _, Put { what: What::Several(..), .. })]) {
            if let Some(change) = self.in_parts(start, grow, region, end, list, calls, at, &puts) {
                return Some(change);
            }
        }
        // Each way does the same thing.
        let (_, _, first) = puts.first()?;
        if puts.iter().any(|p| p.2 != *first) || puts.len() > 1 && puts.iter().any(|p| p.0 == end) {
            return None;
        }
        let (name, more) = match &first.what {
            What::One(value, size) if self.is_after(length, first, None, (*size).into(), list, region, (end, at)) => (calls.push, vec![value.clone()]),
            What::Several(source, count) if self.is_after(length, first, Some(count), 1, list, region, (end, at)) => (calls.append, vec![source.clone(), count.clone()]),
            _ => return None,
        };
        // The values exist before the check, or in the last block.
        let early = |v: VarId| self.set.get(&v).is_some_and(|(b, _)| region.contains(b)) || region.iter().chain([&end]).any(|b| self.func.blocks[*b].phis.iter().any(|p| p.var == v));
        if more.iter().any(|e| e.any(&mut |e| matches!(e, Expr::Var(v) if early(*v)))) {
            return None;
        }
        for p in &puts {
            from.add(&self.func.blocks[p.0].stmts[p.1].origins());
        }
        let Stmt::Eval(Expr::Call(old), _) = grow else { return None };
        let call = self.call(name, list, more, old.site, from)?;
        let mut change = Change { put: vec![(end, last + 1, call)], jump: Some((start, end)), ..Change::default() };
        change.gone = puts.iter().filter(|p| p.0 == end).map(|p| (end, p.1)).chain([(end, at)]).collect();
        self.settle(&mut change, list, region, end, last)?;
        Some(change)
    }

    /// Gives the variables of the last block their value, now that there is one
    /// way to it.
    fn settle(&self, change: &mut Change, list: &Place, region: &BTreeSet<BlockId>, end: BlockId, last: usize) -> Option<()> {
        let stmts = &self.func.blocks[end].stmts;
        for p in &self.func.blocks[end].phis {
            let settled = self.settled(p, list, region)?;
            // Something before the call uses the old part.
            let reads = |e: &Expr| e.any(&mut |e| *e == Expr::Var(p.var));
            let gone = |i: usize| change.gone.contains(&(end, i));
            let used = |i: usize, s: &Stmt| match s {
                Stmt::Store { value, .. } if change.moved.iter().any(|m| m.1 == i) => reads(value),
                _ => s.exprs().into_iter().any(reads),
            };
            if matches!(settled, Settled::Read(_)) && stmts[..=last].iter().enumerate().any(|(i, s)| !gone(i) && used(i, s) && !self.is_dead(s, end, change)) {
                return None;
            }
            change.phis.push((end, p.var, settled));
        }
        // What the block itself reads was already there after the call.
        let call = change.put.first()?.1;
        for (i, s) in stmts[..call].iter().enumerate() {
            let Stmt::Assign(v, e, _) = s else { continue };
            let looks = e.any(&mut |e| matches!(e, Expr::Load { addr, .. } if self.part_at(addr).is_some_and(|(l, p)| l == *list && p != Part::Length)));
            if !looks || self.is_dead(s, end, change) {
                continue;
            }
            let reads = |e: &Expr| e.any(&mut |e| *e == Expr::Var(*v));
            let used = stmts[i..call].iter().enumerate().any(|(n, s)| !change.gone.contains(&(end, i + n)) && s.exprs().into_iter().any(reads));
            if used || !matches!(e, Expr::Load { .. }) {
                return None;
            }
            change.gone.push((end, i));
            change.put.push((end, call, s.clone()));
        }
        Some(())
    }

    /// An element that takes several values, or a text that the code writes piece
    /// by piece.
    #[allow(clippy::too_many_arguments)]
    fn in_parts(&self, start: BlockId, grow: &Stmt, region: &BTreeSet<BlockId>, end: BlockId, list: &Place, calls: &ListCalls, at: usize, puts: &[(BlockId, usize, Put)]) -> Option<Change> {
        let stmts = &self.func.blocks[end].stmts;
        let (_, _, length) = self.writes(&stmts[at])?;
        let first = &puts.first()?.2;
        let index = first.index.as_ref()?;
        let mut parts: Vec<(i64, &Expr, u8)> = Vec::new();
        for (_, _, p) in puts {
            let What::One(value, size) = &p.what else { return None };
            if p.index != first.index || p.scale != first.scale {
                return None;
            }
            parts.push((p.distance, value, *size));
        }
        // How many elements come before those that the code puts.
        let (new, old) = (self.place(without_casts(length)), self.place(index));
        if self.before(&new.0, list, region, (end, at)) != self.before(&old.0, list, region, (end, at)) {
            return None;
        }
        let more = new.1.wrapping_sub(old.1);
        parts.sort_by_key(|p| p.0);
        let from = puts.iter().fold(grow.origins().with(&self.func.blocks[start].from).with(&stmts[at].origins()), |from, p| from.with(&stmts[p.1].origins()));
        let Stmt::Eval(Expr::Call(call), _) = grow else { return None };
        let begin = puts.iter().map(|p| p.1).min()?;
        let last = puts.iter().map(|p| p.1).chain([at]).max()?;
        let mut change = Change { jump: Some((start, end)), ..Change::default() };
        if first.scale == 1 {
            let mut bytes: Vec<u8> = Vec::new();
            for (distance, value, size) in &parts {
                if *distance != parts[0].0.wrapping_add(bytes.len() as i64) {
                    return None;
                }
                bytes.extend(&self.value(value).as_const()?.to_le_bytes()[..usize::from(*size).min(8)]);
            }
            let count = bytes.len() as i64;
            let text = String::from_utf8(bytes).ok().filter(|t| count > 1 && parts[0].0.wrapping_add(count) == more && !t.contains('\0'))?;
            let args = vec![Expr::Text(text.into()), Expr::int(count as u64, self.func.word)];
            change.gone = puts.iter().map(|p| (end, p.1)).chain([(end, at)]).collect();
            change.put.push((end, last + 1, self.call(calls.append, list, args, call.site, from)?));
        } else {
            // The length is another one from the start.
            if stmts[begin..last].iter().any(|s| self.looks_at(s, list)) {
                return None;
            }
            let element = more.wrapping_sub(1).checked_mul(first.scale)?;
            let after = element.checked_add(first.scale)?;
            let inside = |p: &(i64, &Expr, u8)| p.0 >= element && p.0.saturating_add(p.2.into()) <= after;
            if parts.len() < 2 && i64::from(parts[0].2) == first.scale || !parts.iter().all(inside) {
                return None;
            }
            change.gone.push((end, at));
            change.moved = puts.iter().map(|p| (end, p.1, p.2.distance - element)).collect();
            change.put.push((end, begin, self.call(calls.add, list, Vec::new(), call.site, from)?));
        }
        self.settle(&mut change, list, region, end, last)?;
        Some(change)
    }

    /// Whether only statements that go away read the value of one.
    fn is_dead(&self, s: &Stmt, b: BlockId, change: &Change) -> bool {
        let Stmt::Assign(v, e, _) = s else { return false };
        let used = |e: &Expr| e.any(&mut |e| *e == Expr::Var(*v));
        let elsewhere = self.func.blocks.iter().enumerate().any(|(n, block)| {
            let kept = |i: usize| n != b || !change.gone.contains(&(n, i));
            let read = |i: usize, s: &Stmt| match s {
                Stmt::Store { value, .. } if n == b && change.moved.iter().any(|m| m.1 == i) => used(value),
                _ => s.exprs().into_iter().any(used),
            };
            block.stmts.iter().enumerate().any(|(i, s)| kept(i) && read(i, s)) || block.term.exprs().into_iter().any(used) || block.phis.iter().any(|p| p.args.iter().any(|a| used(&a.1)))
        });
        !e.has_call() && !elsewhere
    }

    fn looks_at(&self, s: &Stmt, list: &Place) -> bool {
        let reads = |e: &Expr| matches!(e, Expr::Load { addr, .. } if self.part_at(addr).is_some_and(|(l, p)| l == *list && p == Part::Length));
        s.exprs().into_iter().any(|e| e.any(&mut |e| reads(e)))
    }

    /// Whether a new length is what comes after the elements that the code puts:
    /// one, or as many as `count`. `end` is where the code writes it.
    #[allow(clippy::too_many_arguments)]
    fn is_after(&self, length: &Expr, put: &Put, count: Option<&Expr>, size: u64, list: &Place, region: &BTreeSet<BlockId>, end: (BlockId, usize)) -> bool {
        let size = size as i64;
        if put.index.is_some() && put.scale != size {
            return false;
        }
        // Where the elements go, as a number of elements.
        let (index, at) = (put.index.as_ref(), put.distance);
        if at % size != 0 {
            return false;
        }
        let same = |new: &Place, more: i64| match (index, new.0.as_const()) {
            (None, Some(c)) => (c as i64).wrapping_add(new.1) == at / size + more,
            (Some(i), _) => {
                let i = self.place(i);
                self.before(&new.0, list, region, end) == self.before(&i.0, list, region, end) && new.1 == at / size + i.1 + more
            }
            _ => false,
        };
        let length = without_casts(length);
        match count.map(|c| (c, without_casts(c).as_const())) {
            None => same(&self.place(length), 1),
            Some((_, Some(c))) => same(&self.place(length), c as i64),
            Some((count, None)) => match without_casts(self.value(length)) {
                Expr::Bin(Bin::Add, _, a, b) => self.same(a, count) && same(&self.place(b), 0) || self.same(b, count) && same(&self.place(a), 0),
                // The list was empty.
                _ => index.is_none() && at == 0 && self.same(length, count),
            },
        }
    }

    /// The length before the check, for a variable that can also be the length
    /// that the code read again after the call.
    fn before(&self, e: &Expr, list: &Place, region: &BTreeSet<BlockId>, end: (BlockId, usize)) -> Old {
        let mut leaves = Vec::new();
        self.leaves(self.value(without_casts(e)), region, &mut BTreeSet::new(), &mut leaves);
        let after = |at: &(BlockId, usize)| region.contains(&at.0) || at.0 == end.0 && at.1 < end.1;
        let again = |l: &Expr| self.reads(l, list, Part::Length) && match l {
            Expr::Var(v) => self.set.get(v).is_some_and(after),
            _ => true,
        };
        let count = leaves.len();
        leaves.retain(|l| !again(l));
        let known = match leaves.first() {
            Some(first) if leaves.iter().all(|l| self.same(l, first)) => Some(self.value(first).clone()),
            Some(_) => Some(e.clone()),
            None => None,
        };
        Old { again: leaves.len() < count, known }
    }

    fn same(&self, a: &Expr, b: &Expr) -> bool {
        let of = |e: &Expr| self.value(without_casts(e)).clone();
        a == b || of(a) == of(b)
    }

    /// The value of a variable of the last block, once there is one way.
    fn settled(&self, p: &Phi, list: &Place, region: &BTreeSet<BlockId>) -> Option<Settled> {
        let mut leaves = Vec::new();
        self.leaves(&Expr::Var(p.var), region, &mut BTreeSet::new(), &mut leaves);
        let first = leaves.first()?;
        if leaves.iter().all(|l| l == first) {
            return Some(Settled::Same(first.clone()));
        }
        let word = self.func.word;
        // Only a list that has just grown gives its address again.
        let again = |l: &&Expr| matches!(l, Expr::Var(v) if self.set.get(v).is_some_and(|s| region.contains(&s.0)));
        let part = leaves.iter().filter(again).find_map(|l| self.part_read(l).filter(|p| p.0 == *list).map(|p| p.1));
        let Some(part) = part else {
            // The code reads something else again, because the call could change it.
            let mut read = leaves.iter().filter(again).map(|l| if let Expr::Load { addr, size, float } = self.value(l) { Some((self.place(addr), *size, *float)) } else { None });
            let (place, size, float) = read.next()??;
            let outside = !matches!(&place.0, Expr::Var(v) if self.set.get(v).is_some_and(|s| region.contains(&s.0)) || self.phi(*v).is_some()) && matches!(place.0, Expr::Var(_) | Expr::Stack(_));
            if !outside || !read.all(|r| r.as_ref() == Some(&(place.clone(), size, float))) {
                return None;
            }
            return Some(Settled::Read(Expr::Load { addr: Box::new(self.address(&place)), size, float }));
        };
        if part == Part::Length {
            let mut before = leaves.iter().filter(|l| !again(l));
            let first = before.next()?;
            return before.all(|l| l == first).then(|| Settled::Same(first.clone()));
        }
        let at = (list.0.clone(), list.1.wrapping_add(self.offset(part)));
        Some(Settled::Read(Expr::load(self.address(&at), word)))
    }

    /// The values that an expression can have, by the way through some blocks.
    fn leaves(&self, e: &Expr, region: &BTreeSet<BlockId>, seen: &mut BTreeSet<VarId>, out: &mut Vec<Expr>) {
        if let Expr::Var(v) = e {
            let held = self.func.blocks.iter().enumerate().find_map(|(b, block)| block.phis.iter().find(|p| p.var == *v).map(|p| (b, p)));
            if let Some((b, p)) = held {
                // The first one is in the last block.
                if seen.is_empty() || region.contains(&b) {
                    if seen.insert(*v) {
                        p.args.iter().for_each(|a| self.leaves(&a.1, region, seen, out));
                    }
                    return;
                }
            }
        }
        out.push(e.clone());
    }

    /// Whether an expression is the address of the elements of a list, after the
    /// check.
    fn is_array(&self, e: &Expr, list: &Place, region: &BTreeSet<BlockId>) -> bool {
        if self.reads(e, list, Part::Address) {
            return true;
        }
        let Expr::Var(_) = self.value(e) else { return false };
        let mut leaves = Vec::new();
        self.leaves(self.value(e), region, &mut BTreeSet::new(), &mut leaves);
        // Before the check, the variable can come from the first elements.
        leaves.iter().any(|l| self.reads(l, list, Part::Address) && matches!(l, Expr::Var(v) if self.set.get(v).is_some_and(|s| region.contains(&s.0))))
    }

    /// The new element, or several, when a statement puts it after the others.
    fn put(&self, s: &Stmt, list: &Place, region: &BTreeSet<BlockId>) -> Option<Put> {
        match s {
            Stmt::Store { addr, size, value, .. } => self.after_last(addr, What::One(value.clone(), *size), list, region),
            Stmt::Eval(e @ Expr::Call(c), _) | Stmt::Assign(_, e @ Expr::Call(c), _) => {
                let copies = super::tries::called(self.cx, e).is_some_and(|n| matches!(n.as_str(), "memcpy" | "memmove"));
                let [to, source, size] = &c.args[..] else { return None };
                // Only for bytes: the size has another unit for the others.
                self.after_last(to, What::Several(source.clone(), size.clone()), list, region).filter(|p| copies && (p.scale == 1 || p.index.is_none()))
            }
            _ => None,
        }
    }

    /// What goes to an address that is some distance after the first element.
    fn after_last(&self, addr: &Expr, what: What, list: &Place, region: &BTreeSet<BlockId>) -> Option<Put> {
        let mut terms = Vec::new();
        let mut distance = 0;
        self.terms(addr, &mut terms, &mut distance, &|e| self.has_array(e, list, region, 0));
        let array = terms.iter().position(|t| self.is_array(t, list, region))?;
        terms.remove(array);
        let put = |index: Option<Expr>, scale: i64, more: i64| Put { index, scale, distance: distance.wrapping_add(more), what };
        let Some(index) = terms.pop() else { return Some(put(None, 0, 0)) };
        if !terms.is_empty() {
            return None;
        }
        // `(length + 1) * 4` is `length * 4 + 4`.
        let (mut base, mut scale, mut more) = (index, 1i64, 0i64);
        for _ in 0..4 {
            let (x, by) = match self.deep(&base) {
                Expr::Bin(Bin::Mul, _, x, s) if s.as_const().is_some() => (x, s.as_const()? as i64),
                Expr::Bin(Bin::Shl, _, x, n) if n.as_const().is_some_and(|n| n < 32) => (x, 1 << n.as_const()?),
                _ => break,
            };
            scale = scale.wrapping_mul(by);
            base = (**x).clone();
            let (next, distance) = self.place(without_casts(&base));
            more = more.wrapping_add(distance.wrapping_mul(scale));
            base = next;
        }
        if scale == 1 {
            (base, more) = self.place(without_casts(&base));
        }
        Some(put(Some(base), scale, more))
    }

    /// The parts of the sum of an array and something, without the numbers.
    fn terms(&self, e: &Expr, out: &mut Vec<Expr>, distance: &mut i64, has_array: &dyn Fn(&Expr) -> bool) {
        match self.deep(e) {
            Expr::Bin(Bin::Add, _, a, b) if has_array(a) || has_array(b) || b.as_const().is_some() => {
                self.terms(a, out, distance, has_array);
                self.terms(b, out, distance, has_array);
            }
            Expr::Const(c, size) => *distance = distance.wrapping_add(sign_extend(*c, *size)),
            _ => out.push(e.clone()),
        }
    }

    fn has_array(&self, e: &Expr, list: &Place, region: &BTreeSet<BlockId>, depth: usize) -> bool {
        self.is_array(e, list, region) || match self.deep(e) {
            Expr::Bin(Bin::Add, _, a, b) if depth < 4 => self.has_array(a, list, region, depth + 1) || self.has_array(b, list, region, depth + 1),
            _ => false,
        }
    }

    /// What a variable holds, when it is computed.
    fn deep<'e>(&'e self, e: &'e Expr) -> &'e Expr {
        let v = self.value(e);
        if matches!(v, Expr::Bin(..)) { v } else { e }
    }
}

/// The length of a list before an addition.
struct Old {
    /// The code read it again after the call that makes the list larger.
    again: bool,
    /// Its value when it did not.
    known: Option<Expr>,
}

impl PartialEq for Old {
    fn eq(&self, other: &Old) -> bool {
        self.again && other.again || self.known.is_some() && self.known == other.known
    }
}

/// One or several elements that the code puts at the end of a list.
#[derive(PartialEq)]
struct Put {
    /// It goes this number of elements after the first one, of this size, and
    /// this many bytes further.
    index: Option<Expr>,
    scale: i64,
    distance: i64,
    what: What,
}

#[derive(PartialEq)]
enum What {
    /// The value, and its size.
    One(Expr, u8),
    /// Where they are, and how many.
    Several(Expr, Expr),
}
