//! Recognises the code of a library that the compiler copied into the program,
//! and writes the call that the source has: what frees the memory of a text is
//! the destructor of this text.

use super::build::StackObject;
use super::ir::*;
use super::tries::called;
use super::Context;
use crate::packs::{Memory, TextObject};
use std::collections::BTreeMap;

struct Finder<'a, 'c> {
    cx: &'a Context<'c>,
    text: TextObject,
    word: u8,
    objects: &'a [StackObject],
    /// Variables that always hold the same address.
    fixed: BTreeMap<VarId, Expr>,
}

/// Runs once the variables are final.
pub fn find(cx: &Context, objects: &[StackObject], func: &mut Func) {
    let Some(text) = cx.program.pack.text_object(&cx.program.image) else { return };
    let mut f = Finder { cx, text, objects, word: func.word, fixed: fixed(func) };
    let mut changed = false;
    let preds = func.predecessors();
    for b in 0..func.blocks.len() {
        changed |= f.destroyed(func, &preds, b);
    }
    if changed {
        f.fixed.clear();
        super::graph::remove_unreachable(func);
        drop_unused(func);
        super::optimize::merge_blocks(func);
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

/// An address without what is added to it.
fn apart(e: &Expr) -> (Expr, i64) {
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
fn drop_unused(func: &mut Func) {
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
    fn place(&self, e: &Expr) -> (Expr, i64) {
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

    fn is_whole(&self, object: &Expr) -> bool {
        let Expr::Stack(k) = object else { return true };
        self.objects.iter().any(|o| o.start <= *k && k + self.text.size as i64 <= o.end)
    }

    fn is_at(&self, e: &Expr, object: &Expr, part: u64) -> bool {
        let (base, distance) = self.place(object);
        self.place(e) == (base, distance + part as i64)
    }

    fn reads(&self, e: &Expr, object: &Expr, part: u64) -> bool {
        matches!(e, Expr::Load { addr, float: false, .. } if self.is_at(addr, object, part))
    }

    /// `if (text.text != text.small) operator_delete(text.text, text.capacity + 1);`
    fn destroyed(&self, func: &mut Func, preds: &[Vec<BlockId>], b: BlockId) -> bool {
        let Term::Branch(Expr::Bin(op @ (Bin::Ne | Bin::Eq), _, x, y), yes, no) = &func.blocks[b].term else { return false };
        let (frees, after) = if *op == Bin::Ne { (*yes, *no) } else { (*no, *yes) };
        if preds[frees].len() != 1 || !matches!(func.blocks[frees].term, Term::Jump(t) if t == after) {
            return false;
        }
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
        let from = from.clone().with(&func.blocks[b].from).with(&func.blocks[frees].from);
        let site = call.site;
        let block = &mut func.blocks[b];
        block.stmts.push(Stmt::Eval(self.library(self.text.destructor, vec![object], site), from));
        block.term = Term::Jump(after);
        true
    }

    /// A call of a function of the library that has no result.
    fn library(&self, symbol: &str, args: Vec<Expr>, site: u64) -> Expr {
        Expr::Call(Box::new(Call { site, callee: Callee::Import(symbol.into()), args, types: Vec::new(), guessed_from: usize::MAX, size: 0, float: false, result: None }))
    }
}
