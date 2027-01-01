//! Recognises the code of a library that the compiler copied into the program,
//! and writes the call that the source has: what frees the memory of a text is
//! the destructor of this text.

use super::build::StackObject;
use super::ir::*;
use super::tries::called;
use super::Context;
use crate::ctype::CType;
use crate::packs::{Memory, TextObject};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Finder<'a, 'c> {
    pub(super) cx: &'a Context<'c>,
    pub(super) text: TextObject,
    pub(super) word: u8,
    pub(super) objects: &'a mut Vec<StackObject>,
    /// Variables that always hold the same address.
    fixed: BTreeMap<VarId, Expr>,
    /// What each variable receives.
    pub(super) values: BTreeMap<VarId, Expr>,
}

/// The blocks of a comparison of two texts, that one call replaces.
struct Comparison {
    /// The one that compares the characters.
    bytes: BlockId,
    /// Those after it, when the characters are the same.
    others: Vec<BlockId>,
    /// Where the code goes on with the result, and the last block before it when
    /// the characters are the same.
    after: BlockId,
    last: BlockId,
    call: Call,
}

/// Runs while each variable still has one value.
pub fn find(cx: &Context, objects: &mut Vec<StackObject>, func: &mut Func) {
    let Some(text) = cx.program.pack.text_object(&cx.program.image) else { return };
    let mut f = Finder { cx, text, objects, word: func.word, fixed: fixed(func), values: values(func) };
    let mut changed = false;
    let preds = func.predecessors();
    if text.compare.is_some() {
        for b in 0..func.blocks.len() {
            changed |= f.compared(func, &preds, b);
        }
    }
    changed |= f.filled(func);
    for b in 0..func.blocks.len() {
        changed |= f.made(func, &preds, b);
    }
    for b in 0..func.blocks.len() {
        changed |= f.destroyed(func, &preds, b);
    }
    if changed {
        super::graph::remove_unreachable(func);
        drop_unused(func);
        super::optimize::optimize(func, &cx.program.image);
    }
}

/// The variables that receive one address, computed from others of the same kind
/// or from the stack.
fn fixed(func: &Func) -> BTreeMap<VarId, Expr> {
    let mut sets: BTreeMap<VarId, usize> = BTreeMap::new();
    let mut known: BTreeMap<VarId, Expr> = BTreeMap::new();
    for s in func.blocks.iter().flat_map(|b| &b.stmts) {
        if let Stmt::Assign(v, e, _) = s {
            *sets.entry(*v).or_default() += 1;
            known.insert(*v, e.clone());
        }
    }
    let once = |v: &VarId| match func.vars[*v].param {
        Some(_) => !sets.contains_key(v),
        None => sets.get(v) == Some(&1),
    };
    known.retain(|v, e| {
        let (base, _) = apart(e);
        once(v) && matches!(e, Expr::Stack(_) | Expr::Var(_) | Expr::Bin(..)) && match base { Expr::Var(b) => once(&b), Expr::Stack(_) => true, _ => false }
    });
    known
}

pub(super) fn without_casts(mut e: &Expr) -> &Expr {
    while let Expr::Cast(Cast::Zext | Cast::Sext | Cast::Trunc, _, _, x) = e {
        e = x;
    }
    e
}

/// The largest and the smallest number of four bytes, or the next one.
fn is_limit(e: &Expr) -> bool {
    matches!(e, Expr::Const(c, 8) if matches!(*c as i64, 0x7fff_ffff | 0x8000_0000 | -0x8000_0000 | -0x8000_0001))
}

pub fn values(func: &Func) -> BTreeMap<VarId, Expr> {
    let all = func.blocks.iter().flat_map(|b| &b.stmts);
    all.filter_map(|s| if let Stmt::Assign(v, e, _) = s { Some((*v, e.clone())) } else { None }).collect()
}

pub fn variables(e: &Expr, f: &mut dyn FnMut(VarId)) {
    e.visit(&mut |e| if let Expr::Var(v) = e { f(*v) });
}

/// The same, without a copy.
pub fn values_in(func: &Func) -> BTreeMap<VarId, &Expr> {
    let all = func.blocks.iter().flat_map(|b| &b.stmts);
    all.filter_map(|s| if let Stmt::Assign(v, e, _) = s { Some((*v, e)) } else { None }).collect()
}

/// Whether a block only computes values.
pub(super) fn is_quiet(b: &Block) -> bool {
    b.phis.is_empty() && b.stmts.iter().all(|s| matches!(s, Stmt::Assign(_, e, _) if !e.has_call()))
}

/// An address without what is added to it.
pub fn apart(e: &Expr) -> (Expr, i64) {
    match e {
        Expr::Stack(k) => (Expr::Stack(0), *k),
        Expr::Bin(Bin::Add, size, x, c) => match c.as_const() {
            Some(c) => {
                let (base, distance) = apart(x);
                (base, distance.wrapping_add(sign_extend(c, *size)))
            }
            None => (e.clone(), 0),
        },
        _ => (e.clone(), 0),
    }
}

fn together(base: &Expr, distance: i64, word: u8) -> Expr {
    match base {
        Expr::Stack(k) => Expr::Stack(k + distance),
        _ if distance == 0 => base.clone(),
        _ => Expr::bin(Bin::Add, word, base.clone(), Expr::int(distance as u64, word)),
    }
}

/// Forgets the values that nothing reads any more.
pub fn drop_unused(func: &mut Func) {
    loop {
        let uses = func.use_counts();
        let mut dropped = false;
        for b in &mut func.blocks {
            b.stmts.retain(|s| {
                let useless = matches!(s, Stmt::Assign(v, e, _) if uses[*v] == 0 && func.vars[*v].param.is_none() && !e.has_call());
                dropped |= useless;
                !useless
            });
        }
        if !dropped {
            break;
        }
    }
}

impl Finder<'_, '_> {
    /// Where an address is, from a variable or the stack.
    pub(super) fn place(&self, e: &Expr) -> (Expr, i64) {
        let (mut base, mut distance) = apart(e);
        for _ in 0..10 {
            let Expr::Var(v) = &base else { break };
            let Some(from) = self.fixed.get(v) else { break };
            let (next, more) = apart(from);
            (base, distance) = (next, distance + more);
        }
        (base, distance)
    }

    /// The object, when an address is that of a part of it.
    fn object(&self, e: &Expr, part: u64) -> Expr {
        let (base, distance) = apart(e);
        if distance == 0 && !matches!(base, Expr::Stack(_)) {
            // The variable holds the address of the part.
            let (base, distance) = self.place(e);
            return together(&base, distance - part as i64, self.word);
        }
        together(&base, distance - part as i64, self.word)
    }

    /// Whether an object is all in one place of the stack. The program may never
    /// use the end of a text: the place has it from now on.
    pub(super) fn is_whole(&mut self, object: &Expr) -> bool {
        let Expr::Stack(k) = object else { return true };
        let end = k + self.text.size as i64;
        if self.objects.iter().any(|o| o.start > *k && o.start < end) {
            return false;
        }
        let used = k + (self.text.capacity + u64::from(self.word)) as i64;
        let Some(place) = self.objects.iter_mut().find(|o| o.start <= *k && used <= o.end) else { return false };
        place.end = place.end.max(end);
        true
    }

    fn is_at(&self, e: &Expr, object: &Expr, part: u64) -> bool {
        let (base, distance) = self.place(object);
        self.place(e) == (base, distance + part as i64)
    }

    pub(super) fn reads(&self, e: &Expr, object: &Expr, part: u64) -> bool {
        matches!(e, Expr::Load { addr, float: false, .. } if self.is_at(addr, object, part))
    }

    pub(super) fn value<'e>(&'e self, e: &'e Expr) -> &'e Expr {
        let mut e = e;
        for _ in 0..10 {
            match e {
                Expr::Var(v) => match self.values.get(v) {
                    Some(value) => e = value,
                    None => break,
                },
                _ => break,
            }
        }
        e
    }

    /// The object whose part an expression reads.
    fn owner(&self, e: &Expr, part: u64) -> Option<Expr> {
        let Expr::Load { addr, size, float: false } = self.value(e) else { return None };
        (*size == self.word).then(|| self.object(addr, part))
    }

    /// Compares the shortest length of the two, then the lengths, which must fit
    /// in the result.
    fn compared(&mut self, func: &mut Func, preds: &[Vec<BlockId>], start: BlockId) -> bool {
        let Some(c) = self.comparison(func, preds, start) else { return false };
        // Nothing else needs what these blocks compute.
        let mut gone: BTreeSet<VarId> = BTreeSet::new();
        for b in &c.others {
            gone.extend(func.blocks[*b].stmts.iter().filter_map(|s| if let Stmt::Assign(v, ..) = s { Some(*v) } else { None }));
        }
        let removed = |b: BlockId| b == c.bytes || c.others.contains(&b);
        let mut needed = false;
        for (b, block) in func.blocks.iter().enumerate().filter(|b| !removed(b.0)) {
            let given = block.phis.iter().flat_map(|p| &p.args).filter(|a| !removed(a.0)).map(|a| &a.1);
            let all = block.stmts.iter().flat_map(Stmt::exprs).chain(block.term.exprs()).chain(given);
            all.for_each(|e| variables(e, &mut |v| needed |= b != start && gone.contains(&v)));
        }
        // Only the result differs between the two ways.
        let given = |p: &Phi, from: BlockId| p.args.iter().find(|a| a.0 == from).map(|a| a.1.clone());
        let differ = func.blocks[c.after].phis.iter().filter(|p| given(p, c.last).is_some() && given(p, c.bytes) != given(p, c.last)).count();
        let joins = func.blocks[c.last].term.targets().contains(&c.after);
        if needed || differ != usize::from(joins) {
            return false;
        }
        let bytes = func.blocks[c.bytes].clone();
        let block = &mut func.blocks[start];
        for mut s in bytes.stmts {
            for e in s.exprs_mut() {
                e.visit_mut(&mut |e| if let Expr::Call(old) = e { **old = c.call.clone() });
            }
            block.stmts.push(s);
        }
        block.term = Term::Jump(c.after);
        block.from.add(&bytes.from);
        for (b, block) in func.blocks.iter_mut().enumerate() {
            for p in &mut block.phis {
                let of = p.args.iter().find(|a| a.0 == c.bytes).cloned();
                p.args.retain(|a| !removed(a.0));
                p.args.extend(of.filter(|_| b == c.after).map(|a| (start, a.1)));
            }
        }
        self.values = values(func);
        true
    }

    fn comparison(&self, func: &Func, preds: &[Vec<BlockId>], start: BlockId) -> Option<Comparison> {
        let is_zero = |e: &Expr| match e {
            Expr::Bin(op @ (Bin::Eq | Bin::Ne), _, x, z) if z.is_const(0) => Some((*op == Bin::Eq, (**x).clone())),
            _ => None,
        };
        let split = |b: BlockId| {
            let Term::Branch(c, yes, no) = &func.blocks[b].term else { return None };
            let (zero, x) = is_zero(c)?;
            Some(if zero { (x, *yes, *no) } else { (x, *no, *yes) })
        };
        let (_, equal, bytes) = split(start)?;
        if preds[bytes] != [start] || !func.blocks[bytes].phis.is_empty() {
            return None;
        }
        let (result, same, after) = split(bytes)?;
        if same != equal || preds[equal].iter().any(|p| *p != start && *p != bytes) {
            return None;
        }
        // Its own block only calls `memcmp`.
        let mut calls = func.blocks[bytes].stmts.iter().flat_map(Stmt::exprs).filter(|e| e.has_call());
        let Expr::Call(call) = calls.next().filter(|_| calls.next().is_none())? else { return None };
        if called(self.cx, &Expr::Call(call.clone()))? != "memcmp" || !func.blocks[bytes].stmts.iter().all(|s| matches!(s, Stmt::Assign(..))) {
            return None;
        }
        let Expr::Var(result) = without_casts(&result) else { return None };
        if !matches!(without_casts(self.value(&Expr::Var(*result))), Expr::Call(_)) {
            return None;
        }
        let [first, second, _] = &call.args[..] else { return None };
        let objects = [self.owner(first, self.text.text)?, self.owner(second, self.text.text)?];
        // Then the difference of the lengths.
        let mut others = vec![equal];
        let mut last = equal;
        let mut lengths = false;
        // Each way can also compute what it needs from the result by itself, before
        // they meet.
        let returns = |b: BlockId| is_quiet(&func.blocks[b]) && matches!(func.blocks[b].term, Term::Return(_));
        let meet = if preds[after] == [bytes] && is_quiet(&func.blocks[after]) { if let Term::Jump(t) = func.blocks[after].term { Some(t) } else { None } } else { None };
        // What a way returns, when it only returns: always the same number, or not.
        let given_back = |b: BlockId| {
            let same = |e: &Expr| self.value(without_casts(e)).as_const().is_some();
            match &func.blocks[b].term {
                _ if !returns(after) || !is_quiet(&func.blocks[b]) => None,
                Term::Return(values) => Some(values.iter().all(same)),
                Term::Jump(t) if func.blocks[*t].stmts.is_empty() => {
                    let Term::Return(values) = &func.blocks[*t].term else { return None };
                    let phis = &func.blocks[*t].phis;
                    let given = |v: &Expr| phis.iter().find(|p| *v == Expr::Var(p.var)).and_then(|p| p.args.iter().find(|a| a.0 == b));
                    Some(values.iter().all(|v| same(given(v).map_or(v, |a| &a.1))))
                }
                _ => None,
            }
        };
        let ends = |t: BlockId| t == after || Some(t) == meet;
        for _ in 0..4 {
            let block = &func.blocks[last];
            if !is_quiet(block) {
                return None;
            }
            for e in block.stmts.iter().flat_map(Stmt::exprs).chain(block.term.exprs()) {
                e.visit(&mut |e| if let Expr::Bin(Bin::Sub, _, x, y) = e { lengths |= self.is_length(x, &objects[0]) && self.is_length(y, &objects[1]) });
            }
            let next = match &block.term {
                _ if lengths && given_back(last) == Some(false) => break,
                Term::Jump(t) => *t,
                // A length that does not fit gives the largest result.
                Term::Branch(Expr::Bin(op, _, x, y), yes, no) if op.is_compare() && [x, y].iter().any(|e| is_limit(e)) => {
                    let goes_on = |t: BlockId| t == after || preds[t] == [last] && is_quiet(&func.blocks[t]) && match &func.blocks[t].term {
                        Term::Jump(next) if ends(*next) => true,
                        Term::Jump(_) | Term::Return(_) => given_back(t) == Some(false),
                        Term::Branch(Expr::Bin(op, _, x, y), ..) => op.is_compare() && [x, y].iter().any(|e| is_limit(e)),
                        _ => false,
                    };
                    match (goes_on(*yes), goes_on(*no)) {
                        (true, false) => *yes,
                        (false, true) => *no,
                        _ => return None,
                    }
                }
                _ => return None,
            };
            if ends(next) {
                break;
            }
            others.push(next);
            last = next;
        }
        let into = |b: BlockId| func.blocks[b].term.targets().into_iter().any(ends) || given_back(b) == Some(false);
        if !lengths || !into(last) || !objects.iter().all(|o| !matches!(o, Expr::Stack(_)) || self.objects.iter().any(|p| matches!(o, Expr::Stack(k) if p.start <= *k && k + self.text.size as i64 <= p.end))) {
            return None;
        }
        let compare = self.text.compare?;
        let call = Call { callee: Callee::Import(compare.into()), args: objects.into(), types: self.types(compare), guessed_from: usize::MAX, ..(**call).clone() };
        Some(Comparison { bytes, others, after, last, call })
    }

    fn is_length(&self, e: &Expr, object: &Expr) -> bool {
        self.reads(self.value(without_casts(e)), object, self.text.length)
    }

    /// `if (text.text != text.small) operator_delete(text.text, text.capacity + 1);`
    fn destroyed(&mut self, func: &mut Func, preds: &[Vec<BlockId>], b: BlockId) -> bool {
        let Term::Branch(Expr::Bin(op @ (Bin::Ne | Bin::Eq), _, x, y), yes, no) = &func.blocks[b].term else { return false };
        let (frees, after) = if *op == Bin::Ne { (*yes, *no) } else { (*no, *yes) };
        let end = &func.blocks[after];
        let joins = match &func.blocks[frees].term {
            Term::Jump(t) => *t == after,
            // Both ways can also return the same thing, or nothing.
            Term::Return(values) => {
                let nothing = values.iter().all(|e| matches!(e, Expr::Unknown(..) | Expr::Var(_)));
                end.stmts.is_empty() && matches!(&end.term, Term::Return(others) if others == values || nothing && others.iter().all(|e| matches!(e, Expr::Unknown(..))))
            }
            _ => false,
        };
        if preds[frees].len() != 1 || !joins {
            return false;
        }
        let returns = matches!(func.blocks[frees].term, Term::Return(_));
        let stmts = &func.blocks[frees].stmts;
        let Some((Stmt::Eval(Expr::Call(call), from), before)) = stmts.split_last() else { return false };
        let gives = called(self.cx, &Expr::Call(call.clone())).is_some_and(|n| self.cx.program.pack.memory(&n) == Some(Memory::Give));
        if !gives || !before.iter().all(|s| matches!(s, Stmt::Assign(_, e, _) if !e.has_call())) {
            return false;
        }
        let value = |e: &Expr| {
            let Expr::Var(v) = e else { return e.clone() };
            let set = before.iter().rev().find_map(|s| if let Stmt::Assign(x, e, _) = s { Some(e).filter(|_| x == v) } else { None });
            set.unwrap_or(e).clone()
        };
        let found = [(x, y), (y, x)].into_iter().find_map(|(text, small)| {
            let object = self.object(small, self.text.small);
            let first = value(call.args.first()?);
            if first != **text && !self.reads(&first, &object, self.text.text) {
                return None;
            }
            // How much memory it has says that this is a text.
            let size = value(call.args.get(1)?);
            let Expr::Bin(Bin::Add, _, capacity, one) = &size else { return None };
            (one.is_const(1) && self.reads(&value(capacity), &object, self.text.capacity)).then_some(object)
        });
        // The parts of some objects are variables of their own.
        let Some(object) = found.filter(|o| self.is_whole(o)) else { return false };
        // Both ways give the same values to what follows.
        let given = |p: &Phi, from: BlockId| p.args.iter().find(|a| a.0 == from).map(|a| a.1.clone());
        if !returns && func.blocks[after].phis.iter().any(|p| given(p, b).is_none() || given(p, b) != given(p, frees)) {
            return false;
        }
        let from = from.clone().with(&func.blocks[b].from).with(&func.blocks[frees].from);
        let site = call.site;
        let block = &mut func.blocks[b];
        block.stmts.push(Stmt::Eval(self.library(self.text.destructor, vec![object], site), from));
        block.term = Term::Jump(after);
        func.blocks[after].phis.iter_mut().for_each(|p| p.args.retain(|a| a.0 != frees));
        true
    }

    /// What functions of the library receive.
    fn types(&self, symbol: &str) -> Vec<CType> {
        self.cx.library(symbol).and_then(|s| s.prototype).map(|p| p.params).unwrap_or_default()
    }

    /// A call of a function of the library that has no result.
    pub(super) fn library(&self, symbol: &str, args: Vec<Expr>, site: u64) -> Expr {
        let types = if symbol == self.text.maker {
            let object = self.types(self.text.destructor).into_iter().take(1);
            object.chain([CType::Char.pointer(), CType::Int(self.word, false)]).collect()
        } else {
            self.types(symbol)
        };
        Expr::Call(Box::new(Call { site, callee: Callee::Import(symbol.into()), args, types, guessed_from: usize::MAX, size: 0, float: false, result: None }))
    }
}
