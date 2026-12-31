//! Recognises a text made from characters, which compilers copy into the program:
//! it takes memory when there are many of them, and copies them. The source has
//! only one call.

use super::copied::{values, variables, without_casts, Finder};
use super::ir::*;
use super::tries::called;
use std::collections::BTreeSet;

/// The blocks that make one text.
struct Made {
    /// The one that checks how many characters there are.
    start: BlockId,
    /// Those that go away.
    gone: BTreeSet<BlockId>,
    /// Where they meet, and what is not needed there any more.
    after: BlockId,
    done: Vec<usize>,
    /// The values that they give: how many characters, or where they are.
    counts: Vec<VarId>,
    texts: Vec<VarId>,
    object: Expr,
    from: Expr,
    count: Expr,
    site: u64,
    /// The variable of the stack with the number.
    size: Expr,
}

impl Finder<'_, '_> {
    /// Changes one text. Afterwards, some blocks are not reached any more.
    pub(super) fn made(&mut self, func: &mut Func, preds: &[Vec<BlockId>], takes: BlockId) -> bool {
        let Some(m) = self.making(func, preds, takes) else { return false };
        if !self.is_whole(&m.object) {
            return false;
        }
        let call = self.library(self.text.maker, vec![m.object.clone(), m.from.clone(), m.count.clone()], m.site);
        let from = m.gone.iter().fold(Origins::default(), |all, b| {
            func.blocks[*b].stmts.iter().fold(all, |all, s| match s {
                Stmt::Assign(_, _, f) | Stmt::Eval(_, f) | Stmt::Store { from: f, .. } => all.with(f),
                Stmt::Asm(..) => all,
            })
        });
        let whole = Expr::Load { addr: Box::new(self.part(&m.object, self.text.text)), size: self.word, float: false };
        let given = m.counts.iter().map(|v| (*v, m.count.clone())).chain(m.texts.iter().map(|v| (*v, whole.clone())));
        let given: Vec<Stmt> = given.map(|(v, e)| Stmt::Assign(v, e, Origins::default())).collect();
        let start = &mut func.blocks[m.start];
        let end = start.stmts.len();
        self.forget_start(&mut start.stmts, end, &m.object);
        start.stmts.push(Stmt::Eval(call, from));
        start.term = Term::Jump(m.after);
        // Only the blocks that go away read the variable with the number.
        let is_size = |s: &Stmt| matches!(s, Stmt::Store { addr, .. } if *addr == m.size);
        let mut read = false;
        for (b, block) in func.blocks.iter().enumerate().filter(|b| !m.gone.contains(&b.0)) {
            let kept = block.stmts.iter().filter(|s| b != m.start || !is_size(s)).flat_map(Stmt::exprs);
            let given = block.phis.iter().filter(|_| b != m.after).flat_map(|p| &p.args).map(|a| &a.1);
            kept.chain(given).chain(block.term.exprs()).for_each(|e| e.visit(&mut |e| read |= *e == m.size));
        }
        if !read {
            func.blocks[m.start].stmts.retain(|s| !is_size(s));
        }
        let after = &mut func.blocks[m.after];
        for i in m.done.iter().rev() {
            after.stmts.remove(*i);
        }
        after.phis.retain(|p| !m.counts.contains(&p.var) && !m.texts.contains(&p.var));
        after.stmts.splice(0..0, given);
        self.values = values(func);
        true
    }

    /// Before it is made, a text already has the address of its own memory.
    fn forget_start(&self, stmts: &mut Vec<Stmt>, before: usize, object: &Expr) {
        let (small, text) = (self.part(object, self.text.small), self.part(object, self.text.text));
        let set = |s: &Stmt| matches!(s, Stmt::Store { addr, value, .. } if self.place(addr) == self.place(&text) && self.place(value) == self.place(&small));
        let Some(i) = stmts[..before].iter().rposition(set) else { return };
        let calls = |s: &Stmt| s.exprs().iter().any(|e| e.has_call()) || matches!(s, Stmt::Asm(..));
        if !stmts[i..before].iter().any(calls) {
            stmts.remove(i);
        }
    }

    /// The same work can be in a function of the program, that gets the first
    /// character and the end of them.
    pub(super) fn filled(&self, func: &mut Func) -> bool {
        let mut changed = false;
        for b in &mut func.blocks {
            for i in (0..b.stmts.len()).rev() {
                let Stmt::Eval(e @ Expr::Call(c), from) = &b.stmts[i] else { continue };
                let [object, first, end, ..] = &c.args[..] else { continue };
                if !called(self.cx, e).is_some_and(|n| n.starts_with(self.text.filler)) {
                    continue;
                }
                let Expr::Bin(Bin::Add, _, x, y) = self.value(end) else { continue };
                let same = |e: &Expr| self.value(e) == self.value(first);
                let count = if same(x) { y } else if same(y) { x } else { continue };
                let object = object.clone();
                let call = self.library(self.text.maker, vec![object.clone(), first.clone(), (**count).clone()], c.site);
                b.stmts[i] = Stmt::Eval(call, from.clone());
                self.forget_start(&mut b.stmts, i, &object);
                changed = true;
            }
        }
        changed
    }

    fn part(&self, object: &Expr, part: u64) -> Expr {
        match object {
            Expr::Stack(k) => Expr::Stack(k + part as i64),
            _ if part == 0 => object.clone(),
            _ => Expr::bin(Bin::Add, self.word, object.clone(), Expr::int(part, self.word)),
        }
    }

    fn making(&self, func: &Func, preds: &[Vec<BlockId>], takes: BlockId) -> Option<Made> {
        let (object, size, site) = func.blocks[takes].stmts.iter().find_map(|s| {
            let Stmt::Assign(_, e @ Expr::Call(c), _) = s else { return None };
            let known = called(self.cx, e)? == self.text.taker;
            let [object, size @ Expr::Stack(_), ..] = &c.args[..] else { return None };
            known.then(|| (object.clone(), size.clone(), c.site))
        })?;
        let [start] = preds[takes][..] else { return None };
        let Term::Branch(Expr::Bin(op, _, x, y), yes, no) = &func.blocks[start].term else { return None };
        let count = if x.as_const().is_some() { y } else { x };
        let fits = [x, y].iter().any(|e| matches!(e.as_const(), Some(15 | 16)));
        // How many characters there are is also in a variable of the stack.
        let sets = |s: &Stmt| matches!(s, Stmt::Store { addr, value, .. } if *addr == size && self.value(value) == self.value(count));
        if !op.is_compare() || !fits || !func.blocks[start].stmts.iter().any(sets) {
            return None;
        }
        // Every way from there meets where the text gets its length.
        let length = self.part(&object, self.text.length);
        let sets_length = |b: BlockId| func.blocks[b].stmts.iter().position(|s| matches!(s, Stmt::Store { addr, .. } if self.place(addr) == self.place(&length)));
        let mut gone = BTreeSet::new();
        let mut next = vec![*yes, *no];
        let mut after = None;
        while let Some(b) = next.pop() {
            if sets_length(b).is_some() {
                if after.is_some_and(|a| a != b) {
                    return None;
                }
                after = Some(b);
                continue;
            }
            if b == start || gone.len() > 8 {
                return None;
            }
            if gone.insert(b) {
                next.extend(func.blocks[b].term.targets());
            }
        }
        let after = after?;
        let inside = |b: &BlockId| *b == start || gone.contains(b);
        if !gone.contains(&takes) || !gone.iter().chain([&after]).all(|b| preds[*b].iter().all(inside)) {
            return None;
        }
        // What each value there is.
        let mut counts = Vec::new();
        let mut texts = Vec::new();
        let small = self.part(&object, self.text.small);
        let other = loop {
            let before = counts.len() + texts.len();
            let mut other = false;
            let is_count = |e: &Expr, counts: &[VarId]| {
                let e = without_casts(e);
                *e == **count || self.value(e) == self.value(count) || matches!(self.value(e), Expr::Load { addr, .. } if **addr == size) || matches!(e, Expr::Var(v) if counts.contains(v))
            };
            let is_text = |e: &Expr, texts: &[VarId]| {
                self.place(e) == self.place(&small) || self.reads(self.value(e), &object, self.text.text) || matches!(e, Expr::Var(v) if texts.contains(v)) || called(self.cx, self.value(e)).is_some_and(|n| n == self.text.taker)
            };
            for p in gone.iter().chain([&after]).flat_map(|b| &func.blocks[*b].phis) {
                if counts.contains(&p.var) || texts.contains(&p.var) {
                    continue;
                }
                // Some ways know the number.
                let number = |e: &Expr| e.as_const().is_some_and(|c| c <= 16) || is_count(e, &counts);
                if p.args.iter().all(|a| number(&a.1)) {
                    counts.push(p.var);
                } else if p.args.iter().all(|a| is_text(&a.1, &texts)) {
                    texts.push(p.var);
                } else {
                    other = true;
                }
            }
            if counts.len() + texts.len() == before {
                break other;
            }
        };
        if other {
            return None;
        }
        let is_count = |e: &Expr| {
            let e = without_casts(e);
            *e == **count || self.value(e) == self.value(count) || matches!(self.value(e), Expr::Load { addr, .. } if **addr == size) || matches!(e, Expr::Var(v) if counts.contains(v))
        };
        let is_text = |e: &Expr| {
            self.place(e) == self.place(&small) || self.reads(self.value(e), &object, self.text.text) || matches!(e, Expr::Var(v) if texts.contains(v)) || called(self.cx, self.value(e)).is_some_and(|n| n == self.text.taker)
        };
        // They only copy the characters and set the parts of the object.
        let mut from = None;
        for s in gone.iter().flat_map(|b| &func.blocks[*b].stmts) {
            let copy = match s {
                Stmt::Eval(e, _) | Stmt::Assign(_, e, _) => match e {
                    Expr::Call(c) => match called(self.cx, e)?.as_str() {
                        "memcpy" if is_text(c.args.first()?) && is_count(c.args.get(2)?) => Some(c.args[1].clone()),
                        n if n == self.text.taker => None,
                        _ => return None,
                    },
                    _ if e.has_call() => return None,
                    _ => None,
                },
                Stmt::Store { addr, size: 1, value, .. } if is_text(addr) => match self.value(without_casts(value)) {
                    Expr::Load { addr, .. } => Some((**addr).clone()),
                    _ => return None,
                },
                Stmt::Store { addr, .. } => {
                    let to = self.place(addr);
                    let parts = [self.text.text, self.text.capacity];
                    if !parts.iter().any(|p| to == self.place(&self.part(&object, *p))) {
                        return None;
                    }
                    None
                }
                Stmt::Asm(..) => return None,
            };
            if let Some(copy) = copy {
                if from.as_ref().is_some_and(|f| *f != copy) {
                    return None;
                }
                from = Some(copy);
            }
        }
        let from = from?;
        // Where the text goes on: its length, then the zero after its characters.
        let sets_length = sets_length(after)?;
        let stmts = &func.blocks[after].stmts;
        let ends = stmts.iter().position(|s| match s {
            Stmt::Store { addr: Expr::Bin(Bin::Add, _, a, b), size: 1, value, .. } if value.is_const(0) => is_text(a) && is_count(b) || is_text(b) && is_count(a),
            _ => false,
        })?;
        let mut done = vec![sets_length, ends];
        done.sort_unstable();
        // Nothing else needs what these blocks compute.
        let mut own: BTreeSet<VarId> = BTreeSet::new();
        for b in &gone {
            own.extend(func.blocks[*b].phis.iter().map(|p| p.var));
            own.extend(func.blocks[*b].stmts.iter().filter_map(|s| if let Stmt::Assign(v, ..) = s { Some(*v) } else { None }));
        }
        let mut needed = false;
        let mut need = |e: &Expr| variables(e, &mut |v| needed |= own.contains(&v));
        for (b, block) in func.blocks.iter().enumerate().filter(|b| !gone.contains(&b.0)) {
            block.phis.iter().filter(|_| b != after).flat_map(|p| &p.args).for_each(|a| need(&a.1));
            let kept = block.stmts.iter().enumerate().filter(|(i, _)| b != after || !done.contains(i));
            kept.flat_map(|s| s.1.exprs()).chain(block.term.exprs()).for_each(&mut need);
        }
        need(&from);
        (!needed).then(|| Made { start, gone, after, done, counts, texts, object, from, count: (**count).clone(), site, size })
    }
}
