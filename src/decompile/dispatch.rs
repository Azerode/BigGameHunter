//! Interpreters jump to an address taken from a table, `goto *table[x]`, after
//! each instruction that they run. Compilers copy this jump at the end of many
//! cases. Joins the copies again, so that one `switch` stays in its loop.

use super::ir::*;
use super::switch;
use std::collections::{BTreeMap, BTreeSet};

/// A `switch` with fewer cases is not worth a longer way.
const FEWEST_CASES: usize = 8;

/// Joins the blocks that end with the same jump, in SSA form. Returns whether
/// there were some.
pub fn join(func: &mut Func) -> bool {
    let mut groups: BTreeMap<Vec<(i64, BlockId)>, Vec<BlockId>> = BTreeMap::new();
    for (id, b) in func.blocks.iter().enumerate() {
        if let Term::Switch(_, cases, default) = &b.term {
            if cases.len() >= FEWEST_CASES {
                let key = cases.iter().copied().chain([(i64::MIN, *default)]).collect();
                groups.entry(key).or_default().push(id);
            }
        }
    }
    groups.retain(|_, g| g.len() > 1);
    groups.values().for_each(|g| Joined::new(func, g).run());
    let preds = func.predecessors();
    for shared in 0..func.blocks.len() {
        let chosen = |v: &VarId| func.blocks[shared].phis.iter().any(|p| p.var == *v);
        let alone = matches!(&func.blocks[shared].term, Term::Switch(Expr::Var(v), cases, _) if cases.len() >= FEWEST_CASES && chosen(v));
        if alone && !preds[shared].contains(&shared) {
            Joined::existing(func, &preds[shared], shared).share();
        }
    }
    !groups.is_empty()
}

/// Where a variable gets its value, in SSA form.
enum Given {
    /// Block and position of the statement.
    Stmt(BlockId, usize),
    Phi(BlockId, usize),
}

/// A jump that several places share receives an address that each one has read
/// from the table. Gives it the index instead, as if each place had its own.
pub fn take_indexes(func: &mut Func) {
    for b in 0..func.blocks.len() {
        let Term::Switch(Expr::Var(v), cases, _) = &func.blocks[b].term else { continue };
        let (v, cases) = (*v, cases.clone());
        if let Some(new) = index_behind(func, v, &cases) {
            if let Term::Switch(e, ..) = &mut func.blocks[b].term {
                *e = Expr::Var(new);
            }
        }
    }
}

/// The variable with the index, when one of the values that an address can have
/// comes from a table.
fn index_behind(func: &mut Func, address: VarId, cases: &[(i64, BlockId)]) -> Option<VarId> {
    let mut given: BTreeMap<VarId, Given> = BTreeMap::new();
    for (id, b) in func.blocks.iter().enumerate() {
        given.extend(b.phis.iter().enumerate().map(|(n, p)| (p.var, Given::Phi(id, n))));
        given.extend(b.stmts.iter().enumerate().filter_map(|(n, s)| if let Stmt::Assign(v, ..) = s { Some((*v, Given::Stmt(id, n))) } else { None }));
    }
    let word = func.word;
    let index = |e: &Expr| match e {
        Expr::Addr(a) => cases.iter().find(|c| func.blocks[c.1].addr == *a).map(|c| Expr::int(c.0 as u64, word)),
        e => switch::index(e).map(|(_, i)| i),
    };
    // All the variables that lead there, and the index for those that are read.
    let mut seen = BTreeSet::from([address]);
    let mut queue = vec![address];
    let mut read: BTreeMap<VarId, Option<Expr>> = BTreeMap::new();
    let mut some = false;
    while let Some(v) = queue.pop() {
        match given.get(&v) {
            Some(Given::Phi(b, n)) => {
                for (_, a) in &func.blocks[*b].phis[*n].args {
                    match a {
                        Expr::Var(x) if seen.insert(*x) => queue.push(*x),
                        Expr::Var(_) => {}
                        a => some |= switch::index(a).is_some(),
                    }
                }
            }
            Some(Given::Stmt(b, n)) => {
                let Stmt::Assign(_, e, _) = &func.blocks[*b].stmts[*n] else { continue };
                if let Expr::Var(x) = e {
                    if seen.insert(*x) {
                        queue.push(*x);
                    }
                    continue;
                }
                some |= switch::index(e).is_some();
                read.insert(v, index(e));
            }
            None => _ = read.insert(v, None),
        }
    }
    if !some {
        return None;
    }
    let value = |e: Option<Expr>, size: u8| match e {
        Some(e) if size == word => e,
        Some(e) => Expr::cast(Cast::Zext, size, word, e),
        None => Expr::Unknown(word, 0),
    };
    let sized = |e: Option<Expr>| {
        let size = e.as_ref().map_or(word, |e| func.size_of(e));
        value(e, size)
    };
    let mut phis: Vec<(BlockId, VarId, Vec<(BlockId, Expr)>)> = Vec::new();
    let mut stmts: Vec<(BlockId, usize, VarId, Expr, Origins)> = Vec::new();
    for v in &seen {
        match given.get(v) {
            Some(Given::Phi(b, n)) => {
                let args = func.blocks[*b].phis[*n].args.iter().map(|(from, a)| (*from, if let Expr::Var(_) = a { a.clone() } else { sized(index(a)) }));
                phis.push((*b, *v, args.collect()));
            }
            Some(Given::Stmt(b, n)) => {
                let Stmt::Assign(_, e, from) = &func.blocks[*b].stmts[*n] else { continue };
                let e = read.get(v).map_or_else(|| e.clone(), |i| sized(i.clone()));
                stmts.push((*b, n + 1, *v, e, from.clone()));
            }
            None => stmts.push((0, 0, *v, Expr::Unknown(word, 0), Origins::default())),
        }
    }
    let new: BTreeMap<VarId, VarId> = seen.iter().map(|v| (*v, func.new_var(word, Origin::Temp))).collect();
    // Only what was one of these variables before, not what an index reads.
    let renamed = |e: Expr, whole: bool| match e {
        Expr::Var(x) if whole => Expr::Var(new.get(&x).copied().unwrap_or(x)),
        e => e,
    };
    stmts.sort_by_key(|s| std::cmp::Reverse((s.0, s.1)));
    for (b, at, v, e, from) in stmts {
        let copy = !read.contains_key(&v);
        func.blocks[b].stmts.insert(at, Stmt::Assign(new[&v], renamed(e, copy), from));
    }
    for (b, v, args) in phis {
        let old = func.blocks[b].phis.iter().find(|p| p.var == v).map(|p| p.args.clone()).unwrap_or_default();
        let mut out = Vec::new();
        for ((from, e), (_, before)) in args.into_iter().zip(old) {
            let e = match before {
                Expr::Var(_) => renamed(e, true),
                _ if matches!(e, Expr::Const(..) | Expr::Var(_)) => e,
                _ => {
                    let kept = func.new_var(word, Origin::Temp);
                    func.blocks[from].stmts.push(Stmt::Assign(kept, e, Origins::default()));
                    Expr::Var(kept)
                }
            };
            out.push((from, e));
        }
        func.blocks[b].phis.push(Phi { var: new[&v], args: out });
    }
    new.get(&address).copied()
}

struct Joined<'f> {
    func: &'f mut Func,
    /// The blocks that end with the jump.
    ways: &'f [BlockId],
    /// The block that they share from now on.
    shared: BlockId,
    /// The variables that receive a value from each way.
    taken: Vec<(Vec<Expr>, VarId)>,
    /// Those that the shared block computes itself, with their place.
    computed: BTreeMap<VarId, (usize, Stmt)>,
    /// Those that other values are computed from, and that stay as they are.
    fixed: BTreeSet<VarId>,
}

impl<'f> Joined<'f> {
    fn new(func: &'f mut Func, ways: &'f [BlockId]) -> Self {
        let (addr, term) = (func.blocks[ways[0]].addr, func.blocks[ways[0]].term.clone());
        let mut from = Origins::default();
        ways.iter().for_each(|w| from.add(&func.blocks[*w].from));
        func.blocks.push(Block { addr, phis: Vec::new(), stmts: Vec::new(), term, from });
        let shared = func.blocks.len() - 1;
        Joined { func, ways, shared, taken: Vec::new(), computed: BTreeMap::new(), fixed: BTreeSet::new() }
    }

    /// Blocks that already meet in one that ends with the jump.
    fn existing(func: &'f mut Func, ways: &'f [BlockId], shared: BlockId) -> Self {
        let values = |p: &Phi| ways.iter().filter_map(|w| p.args.iter().find(|a| a.0 == *w).map(|a| a.1.clone())).collect();
        let taken = func.blocks[shared].phis.iter().map(|p| (values(p), p.var)).collect();
        Joined { func, ways, shared, taken, computed: BTreeMap::new(), fixed: BTreeSet::new() }
    }

    fn run(mut self) {
        self.join_targets();
        let values = self.ways.iter().map(|w| match &self.func.blocks[*w].term {
            Term::Switch(e, ..) => e.clone(),
            _ => unreachable!("only blocks with a switch are joined"),
        });
        let values: Vec<Expr> = values.collect();
        let index = self.same(&values).unwrap_or_else(|| self.one(values));
        if let Term::Switch(e, ..) = &mut self.func.blocks[self.shared].term {
            *e = index;
        }
        for w in self.ways {
            self.func.blocks[*w].term = Term::Jump(self.shared);
        }
        self.share();
    }

    /// Moves what the ways have in common to the block that they share.
    fn share(mut self) {
        self.share_statements();
        let phis = self.taken.iter().filter(|t| !self.computed.contains_key(&t.1)).map(|(values, var)| Phi { var: *var, args: self.ways.iter().copied().zip(values.iter().cloned()).collect() });
        self.func.blocks[self.shared].phis = phis.collect();
        let mut stmts: Vec<(usize, Stmt)> = self.computed.into_values().collect();
        stmts.sort_by_key(|s| s.0);
        self.func.blocks[self.shared].stmts.splice(0..0, stmts.into_iter().map(|s| s.1));
    }

    /// The cases receive their values from the new block.
    fn join_targets(&mut self) {
        for t in self.func.blocks[self.shared].term.targets() {
            for p in 0..self.func.blocks[t].phis.len() {
                let args = &self.func.blocks[t].phis[p].args;
                let values: Option<Vec<Expr>> = self.ways.iter().map(|w| args.iter().find(|a| a.0 == *w).map(|a| a.1.clone())).collect();
                let Some(values) = values else { continue };
                let value = self.one(values);
                let (ways, shared) = (self.ways, self.shared);
                let args = &mut self.func.blocks[t].phis[p].args;
                args.retain(|a| !ways.contains(&a.0));
                args.push((shared, value));
            }
        }
    }

    /// One expression for the value that each way gives.
    fn one(&mut self, mut values: Vec<Expr>) -> Expr {
        if values.iter().all(|v| *v == values[0]) {
            return values.swap_remove(0);
        }
        if let Some((_, v)) = self.taken.iter().find(|t| t.0 == values) {
            return Expr::Var(*v);
        }
        let like = values.iter().find_map(|v| if let Expr::Var(v) = v { Some(self.func.vars[*v].clone()) } else { None });
        let new = self.func.new_var(self.func.size_of(&values[0]), Origin::Temp);
        if let Some(like) = like {
            self.func.vars[new] = Var { param: None, ..like };
        }
        self.taken.push((values, new));
        Expr::Var(new)
    }

    /// The same expression with the values that differ taken from each way. None
    /// when they have nothing in common.
    fn same(&mut self, values: &[Expr]) -> Option<Expr> {
        let first = &values[0];
        if values.iter().all(|v| v == first) && !matches!(first, Expr::Var(_)) {
            return Some(first.clone());
        }
        let shape = |e: &Expr| {
            let mut e = e.clone();
            e.children_mut().into_iter().for_each(|c| *c = Expr::Const(0, 0));
            e
        };
        let (own, count) = (shape(first), first.children().into_iter().count());
        if count == 0 || values.iter().any(|v| v.children().into_iter().count() != count || shape(v) != own) {
            return None;
        }
        let mut out = own;
        for n in 0..count {
            let parts: Vec<Expr> = values.iter().filter_map(|v| v.children().into_iter().nth(n).cloned()).collect();
            let size = self.func.size_of(&parts[0]);
            let part = match self.same(&parts) {
                Some(e) => e,
                None if parts.iter().any(|p| self.func.size_of(p) != size) => return None,
                None if parts.iter().all(|p| matches!(p, Expr::Var(_))) => self.one(parts),
                None => self.place(parts)?,
            };
            if let Some(c) = out.children_mut().into_iter().nth(n) {
                *c = part;
            }
        }
        Some(out)
    }

    /// A variable for an address that the ways do not compute in the same manner.
    fn place(&mut self, values: Vec<Expr>) -> Option<Expr> {
        let simple = |v: &Expr| match v {
            Expr::Var(_) => true,
            Expr::Bin(Bin::Add, size, x, c) => *size == self.func.word && matches!(**x, Expr::Var(_)) && c.as_const().is_some(),
            _ => false,
        };
        if !values.iter().all(simple) {
            return None;
        }
        if let Some(e) = self.near(&values, None) {
            return Some(e);
        }
        let mut kept = Vec::new();
        for (w, value) in self.ways.iter().zip(values) {
            kept.push(match value {
                Expr::Var(_) => value,
                value => {
                    let new = self.func.new_var(self.func.word, Origin::Temp);
                    self.func.blocks[*w].stmts.push(Stmt::Assign(new, value, Origins::default()));
                    Expr::Var(new)
                }
            });
        }
        let Expr::Var(new) = self.one(kept) else { return None };
        self.fixed.insert(new);
        Some(Expr::Var(new))
    }

    /// The values as a distance from a variable that each way already gives, when
    /// this distance is the same everywhere.
    fn near(&mut self, values: &[Expr], own: Option<VarId>) -> Option<Expr> {
        let sums: Vec<(Expr, u64)> = self.ways.iter().zip(values).map(|(w, v)| self.sum(*w, v)).collect();
        let (base, distance) = self.taken.iter().filter(|t| Some(t.1) != own && !self.computed.contains_key(&t.1)).find_map(|(known, var)| {
            let mut distances = self.ways.iter().zip(known).zip(&sums).map(|((w, k), (base, at))| {
                let (from, start) = self.sum(*w, k);
                (from == *base).then(|| at.wrapping_sub(start))
            });
            let first = distances.next()??;
            distances.all(|d| d == Some(first)).then_some((*var, first))
        })?;
        self.fixed.insert(base);
        let base = Expr::Var(base);
        Some(if distance == 0 { base } else { Expr::bin(Bin::Add, self.func.word, base, Expr::int(distance, self.func.word)) })
    }

    /// What a value of a way starts from, and the constant that is added.
    fn sum(&self, way: BlockId, value: &Expr) -> (Expr, u64) {
        let (mut value, mut total) = (value.clone(), 0u64);
        loop {
            let next = match &value {
                Expr::Bin(Bin::Add, size, x, c) if *size == self.func.word && c.as_const().is_some() => {
                    total = total.wrapping_add(c.as_const().unwrap_or(0));
                    (**x).clone()
                }
                Expr::Var(v) => {
                    let given = self.func.blocks[way].stmts.iter().find_map(|s| match s {
                        Stmt::Assign(x, e @ (Expr::Bin(Bin::Add, ..) | Expr::Var(_)), _) if x == v => Some(e.clone()),
                        _ => None,
                    });
                    match given {
                        Some(e) => e,
                        None => return (value, total & mask(self.func.word)),
                    }
                }
                _ => return (value, total & mask(self.func.word)),
            };
            value = next;
        }
    }

    /// What each way computes just before the jump, in the same manner, is
    /// written once after they meet.
    fn share_statements(&mut self) {
        // What a shared statement reads is added at the end, and can make another
        // one possible.
        loop {
            let before = self.computed.len();
            let mut n = 0;
            while let Some((values, var)) = self.taken.get(n).cloned() {
                n += 1;
                if self.computed.contains_key(&var) || self.fixed.contains(&var) {
                    continue;
                }
                if let Some((place, e, from)) = self.same_computation(&values, var) {
                    self.computed.insert(var, (place, Stmt::Assign(var, e, from)));
                }
            }
            if self.computed.len() == before {
                break;
            }
        }
    }

    /// The expression that gives a value in each way, its place in the first one
    /// and where it comes from.
    fn same_computation(&mut self, values: &[Expr], var: VarId) -> Option<(usize, Expr, Origins)> {
        let mut found: Vec<Expr> = Vec::new();
        let mut from = Origins::default();
        let mut first = None;
        for (w, value) in self.ways.iter().zip(values) {
            let Expr::Var(v) = value else { return None };
            let stmts = &self.func.blocks[*w].stmts;
            let at = stmts.iter().rposition(|s| matches!(s, Stmt::Assign(x, ..) if x == v))?;
            let Stmt::Assign(_, e, origins) = &stmts[at] else { return None };
            let moves = !e.has_call() && (!e.reads_memory() || !stmts[at + 1..].iter().any(Stmt::has_effect));
            if !moves {
                return None;
            }
            first.get_or_insert(at);
            found.push(e.clone());
            from.add(origins);
        }
        let (known, fixed) = (self.taken.len(), self.fixed.clone());
        let e = self.same(&found).or_else(|| {
            self.taken.truncate(known);
            self.fixed = fixed;
            // Only once something else is shared: it moves a pointer on.
            self.near(values, Some(var)).filter(|e| matches!(e, Expr::Bin(..)))
        })?;
        Some((first?, e, from))
    }
}
