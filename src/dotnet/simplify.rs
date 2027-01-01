//! Puts values back where they are used, and joins blocks that only compute
//! one condition or one value. A value never moves over something that could
//! change it, or that it could change.

use super::code::{Body, Protection};
use super::lift::{promoted, regions, End, Lifted, AGAIN};
use super::signature::Type;
use super::tables::number;
use super::tree::*;
use super::{Assembly, Member};
use std::collections::{BTreeMap, BTreeSet};

/// What computing an expression reads and changes.
#[derive(Default, Clone)]
struct Effects {
    reads: BTreeSet<VarId>,
    writes: BTreeSet<VarId>,
    /// Objects, arrays, and variables whose address is known elsewhere.
    reads_memory: bool,
    writes_memory: bool,
}

impl Effects {
    fn add(&mut self, other: &Effects) {
        self.reads.extend(&other.reads);
        self.writes.extend(&other.writes);
        self.reads_memory |= other.reads_memory;
        self.writes_memory |= other.writes_memory;
    }

    /// Whether computing one before the other or after gives the same.
    fn independent(&self, other: &Effects) -> bool {
        let one_way = |a: &Effects, b: &Effects| (!a.writes_memory || !b.reads_memory && !b.writes_memory) && a.writes.is_disjoint(&b.reads) && a.writes.is_disjoint(&b.writes);
        one_way(self, other) && one_way(other, self)
    }

    fn changes_nothing(&self) -> bool {
        self.writes.is_empty() && !self.writes_memory
    }
}

/// Where the only use of a variable is.
enum Place {
    Absent,
    Found,
    /// It is there, but the value cannot move to it.
    Blocked,
}

pub struct Simplifier<'a, 'b> {
    pub(super) a: &'a Assembly<'b>,
    pub(super) vars: Vec<Var>,
    pub(super) uses: Vec<u32>,
    pub(super) defs: Vec<u32>,
}

/// Larger arrays are not written with their content.
const LARGEST_ARRAY: i64 = 1 << 20;

pub fn simplify(a: &Assembly, body: &Body, returns: &Type, lifted: &mut Lifted) {
    let count = lifted.vars.len();
    let mut s = Simplifier { a, vars: std::mem::take(&mut lifted.vars), uses: vec![0; count], defs: vec![0; count] };
    lifted.blocks.values_mut().flat_map(|b| &mut b.stmts).for_each(|e| s.made_in_place(e));
    s.recount(lifted);
    s.copies(lifted);
    s.addresses(lifted);
    s.alone(lifted);
    let regions: BTreeMap<u32, Vec<usize>> = lifted.blocks.keys().map(|at| (*at, regions(body, *at))).collect();
    s.split(body, lifted, &regions);
    s.named(lifted);
    s.temporaries();
    s.empty(lifted);
    s.numbers(lifted);
    for b in lifted.blocks.values_mut() {
        s.tidy(&mut b.stmts, Some(&mut b.end));
    }
    thread(body, lifted, &regions);
    s.drop_unreachable(lifted);
    let texts = super::texts::restore(body, lifted);
    if super::values::restore(body, lifted) | texts {
        s.drop_unreachable(lifted);
        s.recount(lifted);
    }
    loop {
        while s.join_blocks(lifted, &regions) {}
        let before = lifted.blocks.values().map(|b| b.stmts.len()).sum::<usize>();
        s.copies(lifted);
        s.addresses(lifted);
        let fewer = lifted.blocks.values().map(|b| b.stmts.len()).sum::<usize>() < before;
        let passing = s.passing(lifted, &regions);
        if !s.structures(lifted, &regions) && !fewer && !passing {
            break;
        }
        s.tidy_all(lifted);
    }
    // A number alone does nothing.
    for b in lifted.blocks.values_mut() {
        b.stmts.retain(|e| !matches!(e.kind, Kind::Int(_) | Kind::Null | Kind::Default));
    }
    // Some blocks are only empty by now.
    thread(body, lifted, &regions);
    s.drop_unreachable(lifted);
    s.share_returns(lifted);
    while s.join_blocks(lifted, &regions) || *returns == Type::Bool && s.join_answers(lifted, &regions) {}
    for e in lifted.blocks.values_mut().flat_map(|b| b.stmts.iter_mut().chain(b.end.expr_mut())) {
        combined(a, e);
        s.compound(e);
    }
    s.copied_with(lifted);
    s.returned(lifted);
    while *returns == Type::Bool && s.join_answers(lifted, &regions) {}
    s.kept(lifted);
    lifted.vars = s.vars;
}

/// Jumps to a block that only jumps go straight to the place where it leads.
fn thread(body: &Body, lifted: &mut Lifted, regions: &BTreeMap<u32, Vec<usize>>) {
    let empty: BTreeMap<u32, u32> = lifted
        .blocks
        .iter()
        .filter_map(|(at, b)| match b.end {
            End::Goto(t) if b.stmts.is_empty() && at & AGAIN == 0 && t != *at => Some((*at, t)),
            _ => None,
        })
        .collect();
    for (at, b) in &mut lifted.blocks {
        // Going back to the start of a protected range from inside it, through
        // a block outside, is not the same as staying in it.
        let starts_again = |by: u32, to: u32| regions[at].iter().any(|p| p % 3 == 0 && body.clauses[p / 3].body.0 == to && !regions[&by].contains(p));
        // The way into a protected range is its start.
        let enters = |by: u32| regions[&by].iter().any(|p| !regions[at].contains(p));
        let last = |mut t: u32| {
            for _ in 0..50 {
                match empty.get(&t).filter(|to| !starts_again(t, **to) && !enters(t)) {
                    Some(to) => t = *to,
                    None => break,
                }
            }
            t
        };
        match &mut b.end {
            End::Goto(t) => *t = last(*t),
            End::Test(_, t, f) => (*t, *f) = (last(*t), last(*f)),
            End::Switch(_, all, other) => {
                all.iter_mut().for_each(|t| *t = last(*t));
                *other = last(*other);
            }
            _ => {}
        }
    }
}

/// A value once it is in a variable of this type.
pub(super) fn as_kept(ty: &Type, value: Expr) -> Expr {
    let number = |t: &Type| t.is_primitive() || matches!(t, Type::Named(..));
    let at = value.at;
    match value.kind {
        // Only enumerations take numbers without a conversion.
        _ if matches!(ty, Type::Named(..)) && value.ty.is_primitive() => Expr::new(Kind::Convert { unsigned: false, checked: false, from: value.boxed() }, ty.clone(), at),
        _ if value.ty == *ty || !ty.is_primitive() || !number(&value.ty) => value,
        Kind::Int(n) => Expr::new(Kind::Int(n), ty.clone(), at),
        _ => Expr::new(Kind::Convert { unsigned: false, checked: false, from: value.boxed() }, ty.clone(), at),
    }
}

/// Whether a statement only puts one variable in another.
fn only_keeps(e: &Expr, v: VarId) -> bool {
    let Kind::Assign(place, value) = &e.kind else { return false };
    let mut value = value;
    while let Kind::Convert { from, .. } = &value.kind {
        value = from;
    }
    matches!(place.kind, Kind::Var(_)) && value.kind == Kind::Var(v)
}

/// Characters are numbers of 2 bytes.
fn alike(a: &Type, b: &Type) -> bool {
    a == b || matches!((a, b), (Type::U2, Type::Char) | (Type::Char, Type::U2))
}

/// The same expression, whatever the instructions it comes from.
fn plain(e: &Expr) -> Expr {
    let mut out = e.clone();
    fn clear(e: &mut Expr) {
        e.at = 0;
        // Reading and writing a property are different methods.
        if let Kind::Property(p) = &mut e.kind {
            p.method.name = String::new();
            p.method.own = None;
            p.method.signature.params.clear();
            p.method.signature.returns = Type::Void;
            p.method.signature.fixed = 0;
            p.method.signature.marks.clear();
        }
        if let Kind::Assign(place, _) | Kind::Compound { target: place, .. } | Kind::Step { target: place, .. } = &mut e.kind {
            place.at = 0;
        }
        e.parts_mut().into_iter().for_each(clear);
    }
    clear(&mut out);
    out
}

pub fn same(a: &Expr, b: &Expr) -> bool {
    std::mem::discriminant(&a.kind) == std::mem::discriminant(&b.kind) && plain(a) == plain(b)
}

/// The slot that a statement fills, and its value.
pub(super) fn filled(e: &Expr) -> Option<(VarId, &Expr)> {
    match &e.kind {
        Kind::Assign(place, value) => match place.kind {
            Kind::Var(v) => Some((v, value)),
            _ => None,
        },
        _ => None,
    }
}

fn into_value(e: Expr) -> Expr {
    match e.kind {
        Kind::Assign(_, value) => *value,
        _ => e,
    }
}

impl Simplifier<'_, '_> {
    /// Counts the uses of variables, or takes them away.
    fn count(&mut self, e: &Expr, by: i32) {
        let mut found = Vec::new();
        count_into(e, &mut found);
        for (v, written) in found {
            let n = if written { &mut self.defs[v] } else { &mut self.uses[v] };
            *n = n.wrapping_add_signed(by);
        }
    }

    pub(super) fn is_slot(&self, v: VarId) -> bool {
        self.vars[v].origin == Origin::Slot
    }

    /// Whether a variable keeps the same value everywhere it is used.
    fn is_fixed(&self, v: VarId) -> bool {
        !self.vars[v].shared
            && match self.vars[v].origin {
                Origin::Slot => self.defs[v] == 1,
                Origin::Local(_) => false,
                _ => self.defs[v] == 0,
            }
    }

    /// Replaces slots that only repeat another variable.
    fn copies(&mut self, lifted: &mut Lifted) {
        fn last(same: &BTreeMap<VarId, VarId>, mut v: VarId) -> VarId {
            while let Some(next) = same.get(&v) {
                v = *next;
            }
            v
        }
        let mut same: BTreeMap<VarId, VarId> = BTreeMap::new();
        for e in lifted.blocks.values().flat_map(|b| &b.stmts) {
            if let Some((v, Expr { kind: Kind::Var(from), .. })) = filled(e) {
                if self.is_slot(v) && self.defs[v] == 1 && self.is_fixed(*from) && last(&same, *from) != v {
                    // Damaged code can turn in circles.
                    same.insert(v, *from);
                }
            }
        }
        if same.is_empty() {
            return;
        }
        for b in lifted.blocks.values_mut() {
            b.stmts.retain(|e| filled(e).is_none_or(|(v, _)| !same.contains_key(&v)));
            for e in b.stmts.iter_mut().chain(b.end.expr_mut()) {
                rename(e, &|v| last(&same, v));
            }
        }
        self.recount(lifted);
    }

    /// The address of a variable is the same everywhere: slots that only keep
    /// one are not needed.
    fn addresses(&mut self, lifted: &mut Lifted) {
        let mut known: BTreeMap<VarId, Expr> = BTreeMap::new();
        for e in lifted.blocks.values().flat_map(|b| &b.stmts) {
            if let Some((v, value @ Expr { kind: Kind::Address(place), .. })) = filled(e) {
                if self.is_slot(v) && self.defs[v] == 1 && matches!(place.kind, Kind::Var(_)) {
                    known.insert(v, value.clone());
                }
            }
        }
        if known.is_empty() {
            return;
        }
        fn replace(e: &mut Expr, known: &BTreeMap<VarId, Expr>) {
            e.parts_mut().into_iter().for_each(|p| replace(p, known));
            if let Some(value) = if let Kind::Var(v) = &e.kind { known.get(v) } else { None } {
                *e = value.clone();
            }
        }
        for b in lifted.blocks.values_mut() {
            b.stmts.retain(|e| filled(e).is_none_or(|(v, _)| !known.contains_key(&v)));
            for e in b.stmts.iter_mut().chain(b.end.expr_mut()) {
                replace(e, &known);
                clean(e);
            }
        }
        self.recount(lifted);
    }

    /// A structure that its constructor fills where it is: `v = new T()`.
    fn made_in_place(&self, e: &mut Expr) {
        let Kind::Call(c) = &mut e.kind else { return };
        let Some(Expr { kind: Kind::Var(v), ty, .. }) = &c.object else { return };
        let (v, ty) = (*v, ty.clone());
        let var = &self.vars[v];
        if c.method.name != ".ctor" || !matches!(var.origin, Origin::Local(_)) || var.ty != c.method.owner || c.args.iter().any(|a| uses_var(a, v)) {
            return;
        }
        let new = Expr::new(Kind::New(c.method.clone().into(), std::mem::take(&mut c.args)), ty.clone(), e.at);
        *e = Expr::new(Kind::Assign(Expr::new(Kind::Var(v), ty.clone(), e.at).boxed(), new.boxed()), ty, e.at);
    }

    /// The code takes the address of some variables only to fill them: nobody
    /// else knows them.
    fn alone(&mut self, lifted: &Lifted) {
        fn known(e: &Expr, out: &mut BTreeSet<VarId>) {
            let mut place = match &e.kind {
                Kind::Address(p) | Kind::Given(p) | Kind::Field(Some(p), _) => Some(&**p),
                Kind::Call(c) => c.object.as_ref(),
                Kind::Property(p) => p.object.as_ref(),
                _ => None,
            };
            while let Some(p) = place {
                place = match &p.kind {
                    Kind::Var(v) => {
                        out.insert(*v);
                        None
                    }
                    Kind::Field(Some(o), _) | Kind::Address(o) | Kind::Deref(o) | Kind::Convert { from: o, .. } | Kind::Cast(o) => Some(o),
                    _ => None,
                };
            }
        }
        let mut all = BTreeSet::new();
        for e in lifted.blocks.values().flat_map(|b| b.stmts.iter().chain(b.end.expr())) {
            e.walk(&mut |e| {
                known(e, &mut all);
                if let Kind::Assign(place, _) | Kind::Compound { target: place, .. } | Kind::Step { target: place, .. } = &e.kind {
                    known(place, &mut all);
                }
            });
        }
        for (v, var) in self.vars.iter_mut().enumerate() {
            // Those of the function around this one are not here.
            let is_here = self.defs[v] + self.uses[v] > 0;
            var.shared &= !is_here || var.captured || !matches!(var.origin, Origin::Local(_)) || all.contains(&v);
        }
    }

    /// An empty structure is made in a variable, because no instruction makes
    /// one directly.
    fn empty(&mut self, lifted: &Lifted) {
        for (v, value) in lifted.blocks.values().flat_map(|b| &b.stmts).filter_map(filled) {
            let var = &mut self.vars[v];
            if value.kind == Kind::Default && !var.shared && !var.captured && self.defs[v] == 1 && self.uses[v] == 1 && matches!(var.origin, Origin::Local(_)) && var.name.is_none() {
                var.origin = Origin::Slot;
            }
        }
    }

    /// Counts again how many times each variable is read and written.
    pub(super) fn recount(&mut self, lifted: &Lifted) {
        self.uses = vec![0; self.vars.len()];
        self.defs = vec![0; self.vars.len()];
        lifted.caught.values().for_each(|v| self.defs[*v] += 1);
        for b in lifted.blocks.values() {
            b.stmts.iter().chain(b.end.expr()).for_each(|e| self.count(e, 1));
        }
    }

    /// The local variables that `split` can follow everywhere.
    fn followed(&self, body: &Body, lifted: &Lifted, regions: &BTreeMap<u32, Vec<usize>>) -> BTreeSet<VarId> {
        let number = |t: &Type| t.is_primitive() || matches!(t, Type::Named(super::signature::TypeId::Own(i), _) if self.a.is_enum(*i));
        let mut out: BTreeSet<VarId> = (0..self.vars.len())
            .filter(|v| {
                let var = &self.vars[*v];
                matches!(var.origin, Origin::Local(_)) && !var.pinned && !var.captured && self.defs[*v] > 1 && (!var.shared || number(&var.ty))
            })
            .collect();
        lifted.caught.values().for_each(|v| _ = out.remove(v));
        for (at, b) in &lifted.blocks {
            let last = regions[at].iter().any(|p| p % 3 == 1 && matches!(body.clauses[p / 3].kind, Protection::Finally | Protection::Fault));
            for e in b.stmts.iter().chain(b.end.expr()) {
                let mut all = Vec::new();
                count_into(e, &mut all);
                let whole = filled(e).map(|f| f.0);
                // What a `finally` writes goes to places that no jump shows.
                all.iter().filter(|(v, write)| *write && (last || whole != Some(*v))).for_each(|(v, _)| _ = out.remove(v));
                // Methods of numbers do not change them, but others could.
                e.walk(&mut |e| {
                    if let Kind::Address(p) = &e.kind {
                        if let Kind::Var(v) = p.kind {
                            out.remove(&v);
                        }
                    }
                });
            }
        }
        out
    }

    /// Compilers use one variable for several things that have nothing to do
    /// with each other. Each gets a variable of its own.
    fn split(&mut self, body: &Body, lifted: &mut Lifted, regions: &BTreeMap<u32, Vec<usize>>) {
        let vars: Vec<VarId> = self.followed(body, lifted, regions).into_iter().collect();
        let keys: Vec<u32> = lifted.blocks.keys().copied().collect();
        if vars.is_empty() || vars.len().saturating_mul(keys.len()) > 4_000_000 {
            return;
        }
        let index: BTreeMap<VarId, usize> = vars.iter().enumerate().map(|(i, v)| (*v, i)).collect();
        let place: BTreeMap<u32, usize> = keys.iter().enumerate().map(|(i, k)| (*k, i)).collect();
        // For every block: what it reads first, what it writes, where it leads.
        let count = vars.len();
        let mut reads = vec![vec![false; count]; keys.len()];
        let mut writes = vec![vec![false; count]; keys.len()];
        let mut next: Vec<Vec<usize>> = Vec::new();
        let mut answers: Vec<Vec<usize>> = Vec::new();
        for (n, (at, b)) in lifted.blocks.iter().enumerate() {
            for e in b.stmts.iter().chain(b.end.expr()) {
                let mut all = Vec::new();
                count_into(e, &mut all);
                for i in all.iter().filter(|f| !f.1).filter_map(|f| index.get(&f.0)) {
                    reads[n][*i] |= !writes[n][*i];
                }
                if let Some(i) = filled(e).and_then(|f| index.get(&f.0)) {
                    writes[n][*i] = true;
                }
            }
            next.push(b.end.exits().iter().filter_map(|t| place.get(t).copied()).collect());
            // An exception can go from any instruction to those that answer it.
            let protected = regions[at].iter().filter(|p| *p % 3 == 0).map(|p| &body.clauses[p / 3]);
            answers.push(
                protected
                    .flat_map(|c| [Some(c.handler.0), if let Protection::Filter(f, _) = c.kind { Some(f) } else { None }])
                    .flatten()
                    .filter_map(|h| place.get(&h).copied())
                    .collect(),
            );
        }
        // Which variables are still read after the start of each block.
        let mut live = reads.clone();
        let mut again = true;
        while again {
            again = false;
            for n in (0..keys.len()).rev() {
                for i in 0..count {
                    if !live[n][i] && (!writes[n][i] && next[n].iter().any(|t| live[*t][i]) || answers[n].iter().any(|t| live[*t][i])) {
                        live[n][i] = true;
                        again = true;
                    }
                }
            }
        }
        // Values that can be in the variable at the same place belong together.
        let mut groups: Vec<usize> = (0..keys.len() * count).collect();
        fn top(groups: &mut [usize], mut n: usize) -> usize {
            while groups[n] != n {
                groups[n] = groups[groups[n]];
                n = groups[n];
            }
            n
        }
        fn join(groups: &mut [usize], a: usize, b: usize) {
            let (a, b) = (top(groups, a), top(groups, b));
            groups[a.max(b)] = a.min(b);
        }
        let mut values: Vec<Vec<(usize, usize)>> = Vec::new();
        for (n, b) in lifted.blocks.values().enumerate() {
            let mut now: Vec<usize> = (0..count).map(|i| n * count + i).collect();
            let mut own = Vec::new();
            for i in b.stmts.iter().filter_map(|e| index.get(&filled(e)?.0)) {
                now[*i] = groups.len();
                groups.push(now[*i]);
                own.push((*i, now[*i]));
            }
            for t in &next[n] {
                (0..count).filter(|i| live[*t][*i]).for_each(|i| join(&mut groups, now[i], t * count + i));
            }
            for t in &answers[n] {
                for i in (0..count).filter(|i| live[*t][*i]) {
                    join(&mut groups, n * count + i, t * count + i);
                    own.iter().filter(|o| o.0 == i).for_each(|o| join(&mut groups, o.1, t * count + i));
                }
            }
            values.push(own);
        }
        // The first group keeps the variable.
        let mut names: BTreeMap<usize, VarId> = BTreeMap::new();
        let mut kept: BTreeSet<VarId> = BTreeSet::new();
        for (n, b) in lifted.blocks.values_mut().enumerate() {
            let mut now: Vec<usize> = (0..count).map(|i| n * count + i).collect();
            let mut own = values[n].iter();
            for e in b.stmts.iter_mut().chain(b.end.expr_mut()) {
                let mut named = |group: usize, i: usize, all_vars: &mut Vec<Var>| {
                    *names.entry(top(&mut groups, group)).or_insert_with(|| {
                        if kept.insert(vars[i]) {
                            return vars[i];
                        }
                        all_vars.push(all_vars[vars[i]].clone());
                        all_vars.len() - 1
                    })
                };
                let written = filled(e).and_then(|f| index.get(&f.0)).copied();
                let mut all = Vec::new();
                count_into(e, &mut all);
                let mut to: BTreeMap<VarId, VarId> = BTreeMap::new();
                for (v, _) in all.iter().filter(|f| !f.1) {
                    if let Some(i) = index.get(v) {
                        to.insert(*v, named(now[*i], *i, &mut self.vars));
                    }
                }
                if let Some(i) = written {
                    now[i] = own.next().map_or(now[i], |o| o.1);
                    let name = named(now[i], i, &mut self.vars);
                    let Kind::Assign(place, value) = &mut e.kind else { unreachable!() };
                    rename(value, &|v| to.get(&v).copied().unwrap_or(v));
                    place.kind = Kind::Var(name);
                } else {
                    rename(e, &|v| to.get(&v).copied().unwrap_or(v));
                }
            }
        }
        self.recount(lifted);
    }

    /// Gives to each variable the name that symbols say it has where the code
    /// uses it.
    fn named(&mut self, lifted: &Lifted) {
        let mut times: BTreeMap<VarId, BTreeMap<usize, usize>> = BTreeMap::new();
        for e in lifted.blocks.values().flat_map(|b| b.stmts.iter().chain(b.end.expr())) {
            e.walk(&mut |e| {
                let Kind::Var(v) = e.kind else { return };
                // The smallest part around it is the one that counts.
                let around = self.vars[v].names.iter().enumerate().filter(|(_, n)| (n.start..n.end).contains(&e.at));
                if let Some((n, _)) = around.min_by_key(|(_, n)| n.end - n.start) {
                    *times.entry(v).or_default().entry(n).or_default() += 1;
                }
            });
        }
        for (v, times) in times {
            let most = times.iter().max_by_key(|(n, count)| (**count, std::cmp::Reverse(**n))).map(|(n, _)| *n);
            self.vars[v].name = most.map(|n| self.vars[v].names[n].name.clone());
        }
    }

    /// A local variable that nobody named: the compiler may have added it.
    fn is_nameless(&self, v: VarId) -> bool {
        matches!(self.vars[v].origin, Origin::Local(_)) && self.vars[v].name.is_none()
    }

    /// Variables that the compiler added are like the values on its stack.
    fn temporaries(&mut self) {
        for (v, var) in self.vars.iter_mut().enumerate() {
            if var.temporary && !var.shared && self.defs[v] == 1 && matches!(var.origin, Origin::Local(_)) {
                var.origin = Origin::Slot;
            }
        }
    }

    /// `kept = a; v = await b; use(kept, v)` is `use(a, await b)`: the compiler
    /// only keeps the first value because the second one takes time.
    fn awaited(&mut self, out: &[Expr], last: &Expr) {
        let Some((v, Expr { kind: Kind::Await(_), .. })) = out.last().and_then(filled) else { return };
        let once = !self.vars[v].shared && self.defs[v] == 1 && self.uses[v] == 1 && self.is_nameless(v);
        let mut all = Vec::new();
        count_into(last, &mut all);
        if once && all.iter().any(|(w, _)| *w == v) && all.iter().any(|(w, _)| self.vars[*w].temporary && *w != v) {
            self.vars[v].origin = Origin::Slot;
        }
    }

    /// To call a method of a number, compilers first put it in a variable.
    fn numbers(&mut self, lifted: &mut Lifted) {
        let mut objects = BTreeSet::new();
        for e in lifted.blocks.values().flat_map(|b| b.stmts.iter().chain(b.end.expr())) {
            e.walk(&mut |e| {
                let object = match &e.kind {
                    Kind::Call(c) => c.object.as_ref(),
                    Kind::Property(p) => p.object.as_ref(),
                    _ => None,
                };
                if let Some(Expr { kind: Kind::Var(v), .. }) = object {
                    objects.insert(*v);
                }
            });
        }
        objects.retain(|v| {
            let var = &self.vars[*v];
            var.shared && !var.captured && self.is_nameless(*v) && self.uses[*v] == 1 && self.defs[*v] == 1 && self.a.is_value(&var.ty) != Some(false)
        });
        for e in lifted.blocks.values_mut().flat_map(|b| &mut b.stmts) {
            let Kind::Assign(place, value) = &mut e.kind else { continue };
            let Some(v) = (if let Kind::Var(v) = place.kind { Some(v) } else { None }).filter(|v| objects.contains(v)) else { continue };
            // A structure must stay in a variable that its method can change,
            // unless nobody else could see the change.
            let is_new = match &value.kind {
                Kind::Call(_) | Kind::Property(_) => true,
                Kind::Var(from) => self.vars[*from].origin == Origin::Slot && self.defs[*from] == 1 && self.uses[*from] == 1,
                _ => false,
            };
            let var = &mut self.vars[v];
            if is_new || var.ty.is_primitive() || matches!(var.ty, Type::Named(super::signature::TypeId::Own(i), _) if self.a.is_enum(i)) {
                (var.origin, var.shared) = (Origin::Slot, false);
                **value = as_kept(&var.ty, std::mem::replace(value, Expr::int(0, 0)));
            }
        }
    }

    /// Two blocks that only return a boolean, one of them known, are one
    /// condition.
    fn join_answers(&mut self, lifted: &mut Lifted, regions: &BTreeMap<u32, Vec<usize>>) -> bool {
        let mut before: BTreeMap<u32, u32> = lifted.starts.iter().map(|s| (*s, 1)).collect();
        lifted.blocks.values().flat_map(|b| b.end.exits()).for_each(|t| *before.entry(t).or_default() += 1);
        let answer = |t: u32| match lifted.blocks.get(&t) {
            Some(b) if b.stmts.is_empty() => match &b.end {
                End::Return(Some(e), at) => Some((e.clone(), *at)),
                _ => None,
            },
            _ => None,
        };
        let constant = |e: &Expr| matches!(e.kind, Kind::Int(0 | 1));
        let found = lifted.blocks.iter().rev().find_map(|(at, b)| {
            let End::Test(c, t, f) = &b.end else { return None };
            let (yes, no) = (answer(*t)?, answer(*f)?);
            let fits = |t: u32, e: &Expr| constant(e) || before[&t] == 1 && regions[&t] == regions[at] && e.ty == Type::Bool;
            (fits(*t, &yes.0) && fits(*f, &no.0) && (constant(&yes.0) || constant(&no.0))).then(|| (*at, c.clone(), (*t, yes.0), (*f, no.0), yes.1))
        });
        let Some((at, c, (t, yes), (f, no), place)) = found else { return false };
        // A constant that others return too is written once more.
        for (t, e) in [(t, &yes), (f, &no)] {
            if before[&t] == 1 && regions[&t] == regions[&at] {
                lifted.blocks.remove(&t);
            } else {
                self.count(e, 1);
            }
        }
        let value = if yes.kind == no.kind { yes } else { self.choice(c, yes, no, &Type::Bool) };
        let b = lifted.blocks.get_mut(&at).unwrap();
        b.end = End::Return(Some(value), place);
        self.tidy(&mut b.stmts, Some(&mut b.end));
        true
    }

    /// A value as the variable that is no longer there kept it.
    fn stored(&self, v: VarId, value: Expr) -> Expr {
        if matches!(self.vars[v].origin, Origin::Local(_)) { as_kept(&self.vars[v].ty, value) } else { value }
    }

    fn effects(&self, e: &Expr) -> Effects {
        let mut out = Effects::default();
        // The place of a variable is known without looking into it.
        if matches!(&e.kind, Kind::Address(p) if matches!(p.kind, Kind::Var(_))) {
            return out;
        }
        for p in e.parts() {
            out.add(&self.effects(p));
        }
        self.own_effects(e, &mut out);
        out
    }

    /// The effects of the last step of an expression, once its parts are known.
    fn own_effects(&self, e: &Expr, out: &mut Effects) {
        let write = |place: &Expr, out: &mut Effects| match place.kind {
            Kind::Var(v) if !self.vars[v].shared => drop(out.writes.insert(v)),
            _ => out.writes_memory = true,
        };
        match &e.kind {
            Kind::Var(v) if self.vars[*v].shared => out.reads_memory = true,
            Kind::Var(v) if self.is_fixed(*v) => {}
            Kind::Var(v) => drop(out.reads.insert(*v)),
            Kind::Field(_, f) => {
                // Nothing changes a field that only its constructor can set, but
                // the constructor itself is not worth the difference.
                let _ = f;
                out.reads_memory = true;
            }
            Kind::Element(..) | Kind::Deref(_) | Kind::Length(_) | Kind::Cast(_) => out.reads_memory = true,
            Kind::Address(place) if !matches!(place.kind, Kind::Var(_)) => {}
            // A function that is made here runs later.
            Kind::New(_, args) if matches!(args[..], [Expr { kind: Kind::Lambda(_), .. }]) => {}
            Kind::Opens(_) => out.writes_memory = true,
            Kind::Property(_) | Kind::Call(_) | Kind::CallPointer(..) | Kind::New(..) | Kind::StackAlloc(_) | Kind::Await(_) | Kind::Yield(_) | Kind::Filled(..) | Kind::Interpolated(_) => (out.reads_memory, out.writes_memory) = (true, true),
            Kind::Helper(name, _) if name.starts_with("__") => {}
            Kind::Helper(..) | Kind::Lost(_) => (out.reads_memory, out.writes_memory) = (true, true),
            Kind::Binary { op, checked, .. } if *checked || matches!(op, Op::Div | Op::Rem) => out.reads_memory = true,
            Kind::Convert { checked: true, .. } => out.reads_memory = true,
            Kind::Assign(place, _) => write(place, out),
            Kind::Compound { target, .. } | Kind::Step { target, .. } => {
                write(target, out);
                self.own_effects(target, out);
            }
            _ => {}
        }
    }

    /// Looks for the use of a variable, and whether a value with these effects
    /// can move there.
    fn find(&self, e: &Expr, wanted: VarId, moving: &Effects, before: &mut Effects) -> Place {
        if e.kind == Kind::Var(wanted) {
            return if moving.independent(before) { Place::Found } else { Place::Blocked };
        }
        // The old value of a place is read before the one that is combined with it.
        if let Kind::Compound { target, value, .. } = &e.kind {
            for p in target.parts() {
                match self.find(p, wanted, moving, before) {
                    Place::Absent => {}
                    found => return found,
                }
            }
            before.add(&self.effects(target));
            return self.find(value, wanted, moving, before);
        }
        let lazy = matches!(e.kind, Kind::Both(..) | Kind::Either(..) | Kind::OrElse(..) | Kind::Unless(..) | Kind::Choose(_));
        // The address of a structure is known before the values that its method
        // takes, but the method reads it later.
        let is_struct = |v: VarId| v != wanted && self.a.is_value(&self.vars[v].ty) == Some(true);
        let in_place = |p: &Expr| match &p.kind {
            Kind::Var(v) => is_struct(*v),
            // The object that a method of a structure works on.
            Kind::Deref(a) => matches!(a.kind, Kind::Var(v) if self.vars[v].origin == Origin::This && v != wanted),
            _ => false,
        };
        let by_address = match &e.kind {
            Kind::Call(c) => c.object.as_ref().is_some_and(in_place),
            Kind::Property(p) => p.object.as_ref().is_some_and(in_place),
            Kind::Address(p) | Kind::Given(p) => in_place(p),
            Kind::Assign(place, _) => match &place.kind {
                Kind::Property(p) => p.object.as_ref().is_some_and(in_place),
                Kind::Field(Some(o), _) => in_place(o),
                _ => false,
            },
            _ => false,
        };
        for (i, p) in e.parts().into_iter().enumerate() {
            if i == 0 && by_address {
                continue;
            }
            match self.find(p, wanted, moving, before) {
                Place::Absent => {}
                // What runs only sometimes cannot receive something that must run.
                Place::Found if lazy && i > 0 && (!moving.changes_nothing() || moving.reads_memory) => return Place::Blocked,
                found => return found,
            }
        }
        self.own_effects(e, before);
        Place::Absent
    }

    fn tidy_all(&mut self, lifted: &mut Lifted) {
        for b in lifted.blocks.values_mut() {
            self.tidy(&mut b.stmts, Some(&mut b.end));
        }
    }

    /// Simplifies a list of statements and the end of its block.
    fn tidy(&mut self, stmts: &mut Vec<Expr>, end: Option<&mut End>) {
        let mut out: Vec<Expr> = Vec::with_capacity(stmts.len());
        for mut e in std::mem::take(stmts) {
            clean(&mut e);
            out.push(e);
            while self.settle(&mut out) {}
        }
        if let Some(end) = end {
            let decides = matches!(end, End::Test(..) | End::Switch(..));
            if let Some(e) = end.expr_mut() {
                clean(e);
                while self.bring(&mut out, e) || decides && self.bring_condition(&mut out, e) {
                    clean(e);
                }
            }
        }
        // What nothing reads only stays for its effects.
        let mut i = 0;
        while i < out.len() {
            let unused = filled(&out[i]).is_some_and(|(v, _)| self.is_slot(v) && self.uses[v] == 0);
            if unused {
                let (v, _) = filled(&out[i]).unwrap();
                self.defs[v] = self.defs[v].saturating_sub(1);
                let value = into_value(out.remove(i));
                for kept in self.useful(value) {
                    out.insert(i, kept);
                    i += 1;
                }
                continue;
            }
            i += 1;
        }
        *stmts = out;
    }

    /// The parts of an unused value that do something.
    fn useful(&mut self, e: Expr) -> Vec<Expr> {
        let effects = self.effects(&e);
        let acts = matches!(e.kind, Kind::Unless(..) | Kind::Call(_) | Kind::CallPointer(..) | Kind::New(..) | Kind::Assign(..) | Kind::Compound { .. } | Kind::Step { .. } | Kind::Helper(..));
        if acts || !effects.changes_nothing() || matches!(e.kind, Kind::Cast(_) | Kind::Element(..)) {
            return vec![e];
        }
        self.count(&e, -1);
        Vec::new()
    }

    /// Tries to simplify the last statements. Whether something changed.
    fn settle(&mut self, out: &mut Vec<Expr>) -> bool {
        let Some(mut last) = out.pop() else { return false };
        self.awaited(out, &last);
        let mut changed = self.bring(out, &mut last);
        clean(&mut last);
        changed |= self.compound(&mut last);
        let absorbed = self.step(out, &mut last) || self.chain(out, &mut last) || self.fill_array(out, &last) || self.complete(out, &last);
        if !absorbed {
            out.push(last);
        }
        changed || absorbed && !out.is_empty()
    }

    /// Moves one value into the expression that uses it.
    fn bring(&mut self, out: &mut Vec<Expr>, target: &mut Expr) -> bool {
        let mut between = Effects::default();
        for i in (out.len().saturating_sub(40)..out.len()).rev() {
            if let Some((v, value)) = filled(&out[i]) {
                if self.is_slot(v) && self.defs[v] == 1 && self.uses[v] == 1 && (!matches!(value.kind, Kind::StackAlloc(_)) || only_keeps(target, v)) {
                    let moving = self.effects(value);
                    if moving.independent(&between) && matches!(self.find(target, v, &moving, &mut Effects::default()), Place::Found) {
                        let value = self.stored(v, into_value(out.remove(i)));
                        put(target, v, value);
                        (self.uses[v], self.defs[v]) = (0, 0);
                        return true;
                    }
                }
            }
            between.add(&self.effects(&out[i]));
        }
        false
    }

    /// Compilers keep a condition in a variable just before they look at it,
    /// when they do not optimise.
    fn bring_condition(&mut self, out: &mut Vec<Expr>, target: &mut Expr) -> bool {
        let Some((v, _)) = out.last().and_then(filled) else { return false };
        let once = self.is_nameless(v) && !self.vars[v].shared && self.defs[v] == 1 && self.uses[v] == 1;
        let bare = match &target.kind {
            Kind::Truth(e) | Kind::Not(e) => &e.kind,
            kind => kind,
        };
        if !once || *bare != Kind::Var(v) {
            return false;
        }
        let value = self.stored(v, into_value(out.pop().unwrap()));
        put(target, v, value);
        (self.uses[v], self.defs[v]) = (0, 0);
        true
    }

    /// `place = place + value` is `place += value`.
    fn compound(&mut self, e: &mut Expr) -> bool {
        let Kind::Assign(place, value) = &e.kind else { return false };
        if matches!(place.kind, Kind::Var(v) if self.is_slot(v)) || matches!(place.ty, Type::Pointer(_)) {
            return false;
        }
        let small = place.ty.size().is_some_and(|s| s < 4) && place.ty != Type::Bool;
        let inner = match &value.kind {
            Kind::Convert { checked: false, from, .. } if small && alike(&value.ty, &place.ty) => from,
            _ => value,
        };
        let Kind::Binary { op, unsigned, checked, left, right } = &inner.kind else { return false };
        let shift = matches!(op, Op::Shl | Op::Shr);
        let depends = matches!(op, Op::Div | Op::Rem | Op::Shr);
        let fits = shift || small && (!matches!(op, Op::Div | Op::Rem) || right.is_constant() || right.ty == place.ty) || right.is_constant() && !right.ty.is_float() || promoted(&right.ty) == promoted(&place.ty);
        if !fits || depends && *unsigned != promoted(&place.ty).is_unsigned() || *checked || !same(place, left) || !place.parts().iter().all(|p| self.effects(p).changes_nothing()) {
            return false;
        }
        let (op, checked) = (*op, *checked);
        let one = matches!(right.kind, Kind::Int(1)) && matches!(op, Op::Add | Op::Sub) && place.ty.is_primitive() && !checked;
        let (left, right) = (left.clone(), right.clone());
        self.count(&left, -1);
        let Kind::Assign(target, _) = std::mem::replace(&mut e.kind, Kind::Null) else { unreachable!() };
        e.kind = if one { Kind::Step { up: op == Op::Add, after: true, target } } else { Kind::Compound { op, checked, target, value: right } };
        true
    }

    /// `s = place; place = s + 1` is `s = place++`, also when nothing else
    /// reads `s`, and `s = place + 1;
    /// place = s` is `s = ++place`.
    fn step(&mut self, out: &mut [Expr], last: &mut Expr) -> bool {
        let Some(before) = out.last_mut() else { return false };
        let (Some((v, first)), Kind::Assign(place, second)) = (filled(before), &last.kind) else { return false };
        let temporary = !self.vars[v].shared && self.defs[v] == 1 && matches!(self.uses[v], 1 | 2) && (self.is_slot(v) || self.is_nameless(v));
        if !temporary || !place.ty.is_primitive() || !place.parts().iter().all(|p| self.effects(p).changes_nothing()) {
            return false;
        }
        let small = place.ty.size().is_some_and(|s| s < 4);
        let bare = |e: &'_ Expr| match &e.kind {
            Kind::Convert { checked: false, from, .. } if small && alike(&e.ty, &place.ty) => (**from).clone(),
            _ => e.clone(),
        };
        let one = |e: &Expr| match &e.kind {
            Kind::Binary { op: op @ (Op::Add | Op::Sub), checked: false, left, right, .. } if matches!(right.kind, Kind::Int(1)) || matches!(right.kind, Kind::Float(1.0)) => Some((*op == Op::Add, (**left).clone())),
            _ => None,
        };
        let (up, after) = match (one(&bare(first)), one(&bare(second))) {
            (_, Some((up, left))) if left.kind == Kind::Var(v) && same(first, place) => (up, true),
            (Some((up, left)), _) if self.uses[v] == 2 && second.kind == Kind::Var(v) && same(&left, place) => (up, false),
            _ => return false,
        };
        // Both statements read and write the place; now only one does.
        let (one, two) = (before.clone(), last.clone());
        self.count(&one, -1);
        self.count(&two, -1);
        let target = place.clone();
        let ty = target.ty.clone();
        let step = Expr::new(Kind::Step { up, after, target }, ty.clone(), last.at);
        let Kind::Assign(_, value) = &mut before.kind else { unreachable!() };
        **value = step;
        self.vars[v].origin = Origin::Slot;
        self.vars[v].ty = ty;
        let done = before.clone();
        self.count(&done, 1);
        // The second statement is gone.
        true
    }

    /// `s = value; place = s` is `s = (place = value)`, when `s` is used again.
    fn chain(&mut self, out: &mut [Expr], last: &mut Expr) -> bool {
        let Some(before) = out.last_mut() else { return false };
        let (Some((v, value)), Kind::Assign(place, second)) = (filled(before), &last.kind) else { return false };
        if second.kind != Kind::Var(v) || !self.is_slot(v) || self.defs[v] != 1 || self.uses[v] != 2 || matches!(place.kind, Kind::Var(p) if self.is_slot(p)) {
            return false;
        }
        let keeps = place.ty == value.ty || value.is_constant() || place.ty.size().is_none_or(|s| s >= 4) && value.ty.size() == place.ty.size();
        let mut parts = Effects::default();
        place.parts().iter().for_each(|p| parts.add(&self.effects(p)));
        if !keeps || !parts.independent(&self.effects(value)) || matches!(value.kind, Kind::StackAlloc(_)) {
            return false;
        }
        let place = place.clone();
        let Kind::Assign(slot, value) = &mut before.kind else { unreachable!() };
        let ty = place.ty.clone();
        slot.ty = ty.clone();
        let inner = std::mem::replace(&mut **value, Expr::int(0, 0));
        let mut again = Expr::new(Kind::Assign(place, inner.boxed()), ty.clone(), last.at);
        self.compound(&mut again);
        **value = again;
        self.vars[v].ty = ty;
        self.uses[v] -= 1;
        true
    }

    /// Puts into a new array the values that the code writes there one by one.
    fn fill_array(&mut self, out: &mut [Expr], last: &Expr) -> bool {
        let Some((v, array)) = out.last().and_then(filled) else { return false };
        if !self.is_slot(v) || self.defs[v] != 1 || self.uses[v] < 2 {
            return false;
        }
        let filled = match &last.kind {
            Kind::Assign(place, value) => match &place.kind {
                Kind::Element(a, index) if a.kind == Kind::Var(v) && !uses_var(value, v) => {
                    let index: Option<Vec<i64>> = index.iter().map(|i| if let Kind::Int(n) = i.kind { Some(n) } else { None }).collect();
                    index.and_then(|_| with_content(array)).and_then(|mut a| {
                        let Kind::Element(_, index) = &place.kind else { return None };
                        let mut target = &mut a;
                        for i in index {
                            let (Kind::Int(n), Kind::ArrayOf(_, items)) = (&i.kind, &mut target.kind) else { return None };
                            target = items.get_mut(usize::try_from(*n).ok()?)?;
                        }
                        // The values must come in order, or they would be computed in another one.
                        (target.kind == Kind::Default).then(|| *target = (**value).clone())?;
                        Some(a)
                    })
                }
                _ => None,
            },
            Kind::Call(c) if c.method.name == "InitializeArray" => match &c.args[..] {
                [a, Expr { kind: Kind::Token(Member::Field(f)), .. }] if a.kind == Kind::Var(v) => f.own.and_then(|f| self.a.fields[f].data).and_then(|at| from_data(array, &self.a.stored(&array.ty), self.a.image.bytes_at(at))),
                _ => None,
            },
            _ => None,
        };
        let Some(filled) = filled else { return false };
        let Some(Kind::Assign(_, value)) = out.last_mut().map(|e| &mut e.kind) else { return false };
        **value = filled;
        self.uses[v] -= 1;
        true
    }

    /// Repeats a `return` at each place that only jumps to it.
    fn share_returns(&mut self, lifted: &mut Lifted) {
        let simple: BTreeMap<u32, End> = lifted
            .blocks
            .iter()
            .filter(|(_, b)| b.stmts.is_empty() && matches!(&b.end, End::Return(e, _) if e.as_ref().is_none_or(|e| e.is_constant() || matches!(e.kind, Kind::Var(_)))))
            .map(|(at, b)| (*at, b.end.clone()))
            .collect();
        for b in lifted.blocks.values_mut() {
            if let End::Goto(t) = b.end {
                if let Some(end) = simple.get(&t) {
                    b.end = end.clone();
                    if let Some(e) = end.expr() {
                        self.count(e, 1);
                    }
                }
            }
        }
        self.drop_unreachable(lifted);
        for b in lifted.blocks.values_mut() {
            self.tidy(&mut b.stmts, Some(&mut b.end));
        }
    }

    fn drop_unreachable(&mut self, lifted: &mut Lifted) {
        let mut seen: BTreeSet<u32> = BTreeSet::new();
        let mut waiting: Vec<u32> = lifted.starts.iter().copied().collect();
        while let Some(at) = waiting.pop() {
            if seen.insert(at) {
                waiting.extend(lifted.blocks.get(&at).map(|b| b.end.exits()).unwrap_or_default());
            }
        }
        let gone: Vec<u32> = lifted.blocks.keys().filter(|b| !seen.contains(b)).copied().collect();
        for at in gone {
            let b = lifted.blocks.remove(&at).unwrap();
            b.stmts.iter().chain(b.end.expr()).for_each(|e| self.count(e, -1));
        }
    }

    /// Joins blocks once everywhere. Whether something changed.
    fn join_blocks(&mut self, lifted: &mut Lifted, regions: &BTreeMap<u32, Vec<usize>>) -> bool {
        let mut before: BTreeMap<u32, u32> = lifted.starts.iter().map(|s| (*s, 1)).collect();
        for b in lifted.blocks.values() {
            b.end.exits().iter().for_each(|t| *before.entry(*t).or_default() += 1);
        }
        let mut changed = false;
        let all: Vec<u32> = lifted.blocks.keys().rev().copied().collect();
        for at in all {
            while lifted.blocks.contains_key(&at) && self.join_at(lifted, at, &mut before, regions) {
                changed = true;
            }
        }
        changed
    }

    /// Joins a block with those that follow it.
    fn join_at(&mut self, lifted: &mut Lifted, at: u32, before: &mut BTreeMap<u32, u32>, regions: &BTreeMap<u32, Vec<usize>>) -> bool {
        let blocks = &lifted.blocks;
        // A block that only this one leads to, in the same protected range.
        let alone = |t: u32| t != at && before.get(&t) == Some(&1) && regions.get(&t) == regions.get(&at);
        match blocks[&at].end.clone() {
            End::Goto(t) if alone(t) => {
                let next = lifted.blocks.remove(&t).unwrap();
                let b = lifted.blocks.get_mut(&at).unwrap();
                b.stmts.extend(next.stmts);
                b.end = next.end;
                self.tidy(&mut b.stmts, Some(&mut b.end));
                true
            }
            End::Test(c, t, f) if t == f => {
                let b = lifted.blocks.get_mut(&at).unwrap();
                b.end = End::Goto(t);
                let kept = self.useful(c);
                b.stmts.extend(kept);
                true
            }
            End::Test(c, t, f) => {
                let joined = [(t, f, true), (f, t, false)].into_iter().find_map(|(inner, other, when)| {
                    let b = blocks.get(&inner).filter(|b| alone(inner) && b.stmts.is_empty())?;
                    let End::Test(d, yes, no) = &b.end else { return None };
                    let (first, second) = (|| c.clone(), || d.clone());
                    // `when` tells which answer of the first one leads to the second.
                    let kind = |kind: fn(Box<Expr>, Box<Expr>) -> Kind, a: Expr, b: Expr| Expr::new(kind(a.boxed(), b.boxed()), Type::Bool, c.at);
                    let e = match (other == *no, other == *yes) {
                        (true, _) => kind(Kind::Both, if when { first() } else { not(first()) }, second()),
                        (_, true) => kind(Kind::Either, if when { not(first()) } else { first() }, second()),
                        _ => return None,
                    };
                    Some((inner, other, End::Test(e, *yes, *no)))
                });
                if let Some((inner, other, end)) = joined {
                    lifted.blocks.remove(&inner);
                    lifted.blocks.get_mut(&at).unwrap().end = end;
                    *before.get_mut(&other).unwrap() -= 1;
                    return true;
                }
                // `if (a) b else c`, when both go to the same places.
                let test = |t: u32| match blocks.get(&t).filter(|b| alone(t) && b.stmts.is_empty()).map(|b| &b.end) {
                    Some(End::Test(c, yes, no)) => Some((c.clone(), *yes, *no)),
                    _ => None,
                };
                if let (Some((a, yes, no)), Some((b, other_yes, other_no))) = (test(t), test(f)) {
                    let b = match (other_yes == yes && other_no == no, other_yes == no && other_no == yes) {
                        (true, _) => Some(b),
                        (_, true) => Some(not(b)),
                        _ => None,
                    };
                    if let Some(b) = b {
                        let place = c.at;
                        lifted.blocks.remove(&t);
                        lifted.blocks.remove(&f);
                        lifted.blocks.get_mut(&at).unwrap().end = End::Test(Expr::new(Kind::Choose(Box::new([c, a, b])), Type::Bool, place), yes, no);
                        *before.get_mut(&yes).unwrap() -= 1;
                        *before.get_mut(&no).unwrap() -= 1;
                        return true;
                    }
                }
                self.choose(lifted, at, (c, t, f), before, regions)
            }
            _ => false,
        }
    }

    /// Two blocks that only fill the same variable are one value.
    fn choose(&mut self, lifted: &mut Lifted, at: u32, (c, t, f): (Expr, u32, u32), before: &mut BTreeMap<u32, u32>, regions: &BTreeMap<u32, Vec<usize>>) -> bool {
        let alone = |t: u32| t != at && before.get(&t) == Some(&1) && regions.get(&t) == regions.get(&at);
        // What both do comes before the condition.
        while alone(t) && alone(f) && t != f {
            let Some((i, n)) = self.in_both(lifted, &c, t, f) else { break };
            let e = lifted.blocks.get_mut(&f).unwrap().stmts.remove(n);
            self.count(&e, -1);
            let e = lifted.blocks.get_mut(&t).unwrap().stmts.remove(i);
            lifted.blocks.get_mut(&at).unwrap().stmts.push(e);
        }
        let fills = |t: u32| -> Option<(VarId, Expr, u32)> {
            let b = lifted.blocks.get(&t).filter(|_| alone(t))?;
            let (End::Goto(next), [e]) = (&b.end, &b.stmts[..]) else { return None };
            let (v, value) = filled(e).filter(|(v, _)| self.is_slot(*v))?;
            Some((v, value.clone(), *next))
        };
        let (a, b) = (fills(t), fills(f));
        if let (Some((v, yes, next)), Some((w, no, other))) = (&a, &b) {
            if v == w && next == other {
                let (v, next) = (*v, *next);
                let value = self.choice(c, yes.clone(), no.clone(), &self.vars[v].ty.clone());
                self.vars[v].ty = value.ty.clone();
                lifted.blocks.remove(&t);
                lifted.blocks.remove(&f);
                self.defs[v] -= 1;
                *before.get_mut(&next).unwrap() -= 1;
                self.finish(lifted, at, v, value, next);
                return true;
            }
        }
        for (side, other, when) in [(t, f, true), (f, t, false)] {
            let step = lifted.blocks.get(&side).filter(|b| alone(side) && b.stmts.len() == 1 && matches!(b.end, End::Goto(t) if t == other)).map(|b| b.stmts[0].clone());
            if let Some(e) = step.and_then(|s| self.call_unless_null(&c, when, &s)) {
                lifted.blocks.remove(&side);
                *before.get_mut(&other).unwrap() -= 1;
                // The condition is gone with one use of the variable.
                let b = lifted.blocks.get_mut(&at).unwrap();
                b.stmts.push(e);
                b.end = End::Goto(other);
                self.tidy(&mut b.stmts, None);
                return true;
            }
        }
        // The first value is already there, and one of the two paths replaces it.
        for (side, other, when) in [(a, f, true), (b, t, false)] {
            let Some((v, second, next)) = side.filter(|s| s.2 == other) else { continue };
            let block = lifted.blocks.get_mut(&at).unwrap();
            let Some((w, first)) = block.stmts.last().and_then(filled).filter(|(w, _)| *w == v) else { continue };
            let first = first.clone();
            let count = block.stmts.len();
            // `first ?? second` keeps the first value in another variable to look at it.
            let earlier = count.checked_sub(2).and_then(|i| filled(&block.stmts[i])).map(|(s, e)| (s, e.clone()));
            let null_test = |c: &Expr| match &c.kind {
                Kind::Truth(e) => Some(((**e).clone(), true)),
                Kind::Not(e) => match &e.kind {
                    Kind::Truth(e) => Some(((**e).clone(), false)),
                    _ => None,
                },
                _ => None,
            };
            let tested = null_test(&c).filter(|(e, set)| matches!(e.kind, Kind::Var(_)) && e.kind == first.kind && *set != when).map(|(e, _)| e);
            let is_class = self.a.is_value(&first.ty) != Some(true) || first.ty == Type::Text;
            let value = if let Some(tested) = tested.filter(|_| is_class) {
                self.count(&tested, -1);
                let value = match (&earlier, &first.kind) {
                    (Some((s, e)), Kind::Var(f)) if s == f && self.is_slot(*s) && self.defs[*s] == 1 && self.uses[*s] == 1 => {
                        let (s, e) = (*s, e.clone());
                        lifted.blocks.get_mut(&at).unwrap().stmts.remove(count - 2);
                        (self.uses[s], self.defs[s]) = (0, 0);
                        e
                    }
                    _ => first,
                };
                let ty = match (&value.ty, &second.ty) {
                    (first, Type::Null) => first.clone(),
                    (Type::Object, _) => Type::Object,
                    (_, second) => second.clone(),
                };
                Expr::new(Kind::OrElse(value.boxed(), second.boxed()), ty, c.at)
            } else {
                if uses_var(&c, w) || !self.effects(&first).independent(&self.effects(&c)) || !self.effects(&first).changes_nothing() {
                    continue;
                }
                let (yes, no) = if when { (second, first) } else { (first, second) };
                self.choice(c.clone(), yes, no, &self.vars[v].ty.clone())
            };
            self.vars[v].ty = value.ty.clone();
            let block = lifted.blocks.get_mut(&at).unwrap();
            block.stmts.pop();
            lifted.blocks.remove(if when { &t } else { &f });
            self.defs[v] -= 1;
            *before.get_mut(&next).unwrap() -= 1;
            self.finish(lifted, at, v, value, next);
            return true;
        }
        false
    }

    /// A statement that two blocks have, and that could come before both: a
    /// slot takes a simple value.
    fn in_both(&self, lifted: &Lifted, c: &Expr, t: u32, f: u32) -> Option<(usize, usize)> {
        let (one, two) = (&lifted.blocks.get(&t)?.stmts, &lifted.blocks.get(&f)?.stmts);
        let is_plain = |e: &Expr| match &e.kind {
            Kind::Address(p) => matches!(p.kind, Kind::Var(_)),
            kind => matches!(kind, Kind::Var(_) | Kind::Int(_) | Kind::Float(_) | Kind::Text(_) | Kind::Null),
        };
        // Nothing before it can use the slot or change the value.
        let first = |list: &[Expr], v: VarId, value: &Expr| {
            let moving = self.effects(value);
            list.iter().take(8).position(|e| filled(e).is_some_and(|f| f.0 == v)).filter(|n| list[..*n].iter().all(|e| !uses_var(e, v) && self.effects(e).independent(&moving)))
        };
        one.iter().take(8).find_map(|e| {
            let (v, value) = filled(e).filter(|(v, value)| self.is_slot(*v) && is_plain(value) && !uses_var(c, *v) && self.effects(value).independent(&self.effects(c)))?;
            let (i, n) = (first(one, v, value)?, first(two, v, value)?);
            same(value, filled(&two[n])?.1).then_some((i, n))
        })
    }

    fn finish(&mut self, lifted: &mut Lifted, at: u32, v: VarId, mut value: Expr, next: u32) {
        clean(&mut value);
        self.unless_null(&mut value);
        let ty = value.ty.clone();
        let place = Expr::new(Kind::Var(v), ty.clone(), value.at);
        let e = Expr::new(Kind::Assign(place.boxed(), value.boxed()), ty, at);
        let b = lifted.blocks.get_mut(&at).unwrap();
        b.stmts.push(e);
        b.end = End::Goto(next);
        self.tidy(&mut b.stmts, None);
    }

    /// `c ? yes : no`, or `&&` and `||` when that says the same.
    fn choice(&self, c: Expr, yes: Expr, no: Expr, ty: &Type) -> Expr {
        let at = c.at;
        let constant = |e: &Expr| if let Kind::Int(n @ (0 | 1)) = e.kind { Some(n == 1) } else { None };
        let two = |kind: fn(Box<Expr>, Box<Expr>) -> Kind, a: Expr, b: Expr| Expr::new(kind(a.boxed(), b.boxed()), Type::Bool, at);
        match (constant(&yes), constant(&no)) {
            (Some(true), Some(false)) if *ty == Type::Bool => return c,
            (Some(false), Some(true)) if *ty == Type::Bool => return not(c),
            (None, Some(false)) if yes.ty == Type::Bool => return two(Kind::Both, c, yes),
            (None, Some(true)) if yes.ty == Type::Bool => return two(Kind::Either, not(c), yes),
            (Some(true), None) if no.ty == Type::Bool => return two(Kind::Either, c, no),
            (Some(false), None) if no.ty == Type::Bool => return two(Kind::Both, not(c), no),
            _ => {}
        }
        let ty = match (&yes.ty, &no.ty) {
            (a, b) if a == b => a.clone(),
            _ => ty.clone(),
        };
        Expr::new(Kind::Choose(Box::new([c, yes, no])), ty, at)
    }

    /// A value that goes to a variable after a few statements was there from
    /// the start: `s = new T(); s.X = 1; v = s`.
    fn kept(&mut self, lifted: &mut Lifted) {
        let mut same: BTreeMap<VarId, VarId> = BTreeMap::new();
        for b in lifted.blocks.values_mut() {
            let mut i = 0;
            while i < b.stmts.len() {
                if let Some((v, s)) = filled(&b.stmts[i]).and_then(|(v, value)| if let Kind::Var(s) = value.kind { Some((v, s)) } else { None }) {
                    let first = b.stmts[..i].iter().position(|e| filled(e).is_some_and(|f| f.0 == s));
                    if first.is_some_and(|n| !b.stmts[n..i].iter().any(|e| uses_var(e, v))) && self.is_name_for(v, s) && !same.contains_key(&s) {
                        b.stmts.remove(i);
                        same.insert(s, v);
                        continue;
                    }
                }
                // `s = v = value`.
                if let Kind::Assign(place, value) = &mut b.stmts[i].kind {
                    let inner = if let Kind::Assign(inner, _) = &value.kind { &inner.kind } else { &Kind::Null };
                    if let (Kind::Var(s), Kind::Var(v)) = (&place.kind, inner) {
                        if self.is_name_for(*v, *s) && !same.contains_key(s) {
                            same.insert(*s, *v);
                            b.stmts[i] = std::mem::replace(value, Expr::int(0, 0));
                        }
                    }
                }
                i += 1;
            }
        }
        if same.is_empty() {
            return;
        }
        for b in lifted.blocks.values_mut() {
            b.stmts.iter_mut().chain(b.end.expr_mut()).for_each(|e| rename(e, &|v| same.get(&v).copied().unwrap_or(v)));
        }
        self.recount(lifted);
        for b in lifted.blocks.values_mut() {
            self.tidy(&mut b.stmts, Some(&mut b.end));
        }
    }

    /// Whether a slot and a variable always have the same value.
    fn is_name_for(&self, v: VarId, slot: VarId) -> bool {
        let (var, s) = (&self.vars[v], &self.vars[slot]);
        self.is_slot(slot) && self.defs[slot] == 1 && matches!(var.origin, Origin::Local(_)) && self.defs[v] == 1 && !var.shared && !var.pinned && var.ty == s.ty
    }

    /// `v = value; return v` is `return value`, when nothing else reads `v`.
    fn returned(&mut self, lifted: &mut Lifted) {
        let mut returns: BTreeMap<VarId, u32> = BTreeMap::new();
        for b in lifted.blocks.values() {
            if let End::Return(Some(Expr { kind: Kind::Var(v), .. }), _) = &b.end {
                *returns.entry(*v).or_default() += 1;
            }
        }
        for b in lifted.blocks.values_mut() {
            let End::Return(Some(e), _) = &mut b.end else { continue };
            let Kind::Var(v) = e.kind else { continue };
            let only = !self.vars[v].shared && returns.get(&v) == Some(&self.uses[v]) && (self.is_slot(v) || self.is_nameless(v));
            if only && b.stmts.last().and_then(filled).is_some_and(|(w, value)| w == v && !matches!(value.kind, Kind::StackAlloc(_))) {
                *e = into_value(b.stmts.pop().unwrap());
                *returns.get_mut(&v).unwrap() -= 1;
                self.uses[v] -= 1;
                self.defs[v] -= 1;
                self.tidy(&mut b.stmts, Some(&mut b.end));
            }
        }
    }
}

fn count_into(e: &Expr, out: &mut Vec<(VarId, bool)>) {
    if let Kind::Var(v) = e.kind {
        out.push((v, false));
    }
    if let Kind::Assign(place, _) | Kind::Compound { target: place, .. } | Kind::Step { target: place, .. } = &e.kind {
        if let Kind::Var(v) = place.kind {
            out.push((v, true));
            if !matches!(e.kind, Kind::Assign(..)) {
                out.push((v, false));
            }
        }
    }
    e.parts().into_iter().for_each(|p| count_into(p, out));
}

pub fn uses_var(e: &Expr, v: VarId) -> bool {
    let mut found = Vec::new();
    count_into(e, &mut found);
    found.iter().any(|f| f.0 == v)
}

fn rename(e: &mut Expr, to: &impl Fn(VarId) -> VarId) {
    if let Kind::Var(v) = &mut e.kind {
        *v = to(*v);
    }
    if let Kind::Assign(place, _) | Kind::Compound { target: place, .. } | Kind::Step { target: place, .. } = &mut e.kind {
        if let Kind::Var(v) = &mut place.kind {
            *v = to(*v);
        }
    }
    e.parts_mut().into_iter().for_each(|p| rename(p, to));
}

/// Replaces the only use of a variable.
fn put(e: &mut Expr, v: VarId, value: Expr) {
    fn go(e: &mut Expr, v: VarId, value: &mut Option<Expr>) {
        if e.kind == Kind::Var(v) {
            if let Some(value) = value.take() {
                *e = value;
            }
            return;
        }
        for p in e.parts_mut() {
            if value.is_some() {
                go(p, v, value);
            }
        }
    }
    go(e, v, &mut Some(value));
}

/// Delegates are added and removed with operators.
fn combined(a: &Assembly, e: &mut Expr) {
    e.parts_mut().into_iter().for_each(|p| combined(a, p));
    let Kind::Cast(inner) = &mut e.kind else { return };
    let Kind::Call(c) = &mut inner.kind else { return };
    let op = match c.method.name.as_str() {
        "Combine" => Op::Add,
        "Remove" => Op::Sub,
        _ => return,
    };
    let is_delegate = matches!(&c.method.owner, Type::Named(id, _) if a.names_of(*id) == ("System", "Delegate", None));
    if is_delegate && matches!(&c.args[..], [one, two] if one.ty == e.ty && two.ty == e.ty) {
        let (right, left) = (c.args.pop().unwrap().boxed(), c.args.pop().unwrap().boxed());
        e.kind = Kind::Binary { op, unsigned: false, checked: false, left, right };
    }
}

/// Simplifies what can be written in a shorter way.
pub fn clean(e: &mut Expr) {
    e.parts_mut().into_iter().for_each(clean);
    if let Kind::Assign(place, _) | Kind::Compound { target: place, .. } | Kind::Step { target: place, .. } = &mut e.kind {
        clean_top(place);
    }
    clean_top(e);
}

fn clean_top(e: &mut Expr) {
    let is_bool = |e: &Expr| e.ty == Type::Bool;
    let taken = |e: &mut Expr| std::mem::replace(e, Expr::int(0, 0));
    match &mut e.kind {
        Kind::Deref(a) => {
            if let Kind::Address(place) = &mut a.kind {
                *e = taken(place);
            }
        }
        Kind::Truth(inner) if is_bool(inner) && !matches!(inner.kind, Kind::As(_)) => *e = taken(inner),
        Kind::Truth(inner) => {
            if let Kind::As(from) = &mut inner.kind {
                e.kind = Kind::Is(Box::new(taken(from)), inner.ty.clone());
            }
        }
        Kind::Not(inner) if !e.ty.is_dynamic() && matches!(inner.kind, Kind::Not(_) | Kind::Compare { test: Test::Eq | Test::Ne, .. }) => *e = not(taken(inner)),
        // Without a sign, all that is not zero is above.
        Kind::Compare { test: test @ Test::Gt, unsigned: true, left, right } if !left.ty.is_float() && matches!(right.kind, Kind::Int(0) | Kind::Null) => {
            *test = Test::Ne;
            clean_top(e);
        }
        Kind::Compare { test: test @ (Test::Eq | Test::Ne), left, right, .. } => {
            let same = *test == Test::Ne;
            match right.kind {
                Kind::Int(n @ (0 | 1)) if is_bool(left) => {
                    let left = taken(left);
                    *e = if same == (n == 0) { left } else { not(left) };
                }
                Kind::Null => {
                    if let Kind::As(from) = &mut left.kind {
                        let is = Expr::new(Kind::Is(Box::new(taken(from)), left.ty.clone()), Type::Bool, e.at);
                        *e = if same { is } else { not(is) };
                    }
                }
                _ => {}
            }
        }
        // The processor only looks at these bits anyway.
        Kind::Binary { op: Op::Shl | Op::Shr, left, right, .. } => {
            let mask = if left.ty.size() == Some(8) { 63 } else { 31 };
            if let Kind::Binary { op: Op::And, left: count, right: bits, .. } = &mut right.kind {
                if bits.kind == Kind::Int(mask) {
                    **right = taken(count);
                }
            }
        }
        _ => {}
    }
}

/// A new array with places for its content.
fn with_content(array: &Expr) -> Option<Expr> {
    match &array.kind {
        Kind::ArrayOf(..) => Some(array.clone()),
        Kind::NewArray(element, sizes) => {
            let sizes: Option<Vec<i64>> = sizes.iter().map(|s| if let Kind::Int(n) = s.kind { Some(n) } else { None }).collect();
            let sizes = sizes?;
            let total = sizes.iter().try_fold(1i64, |a, b| a.checked_mul(*b))?;
            (sizes.iter().all(|s| *s >= 0) && total <= LARGEST_ARRAY).then(|| empty(element, &sizes, &array.ty, array.at))
        }
        _ => None,
    }
}

fn empty(element: &Type, sizes: &[i64], ty: &Type, at: u32) -> Expr {
    let Some((size, rest)) = sizes.split_first() else { return Expr::new(Kind::Default, element.clone(), at) };
    Expr::new(Kind::ArrayOf(element.clone(), (0..*size).map(|_| empty(element, rest, &Type::Unknown, at)).collect()), ty.clone(), at)
}

/// A new array whose content is a table of the file.
pub fn from_data(array: &Expr, real: &Type, bytes: &[u8]) -> Option<Expr> {
    let mut out = with_content(array)?;
    fn fill(e: &mut Expr, real: &Type, bytes: &mut &[u8], at: u32) -> Option<()> {
        if let Kind::ArrayOf(_, items) = &mut e.kind {
            return items.iter_mut().try_for_each(|i| fill(i, real, bytes, at));
        }
        let size = real.size()? as usize;
        let (value, rest) = bytes.split_at_checked(size)?;
        *bytes = rest;
        let n = number(value, 0, size);
        e.kind = match real {
            Type::R4 => Kind::Float(f64::from(f32::from_bits(n as u32))),
            Type::R8 => Kind::Float(f64::from_bits(n)),
            t if t.is_unsigned() => Kind::Int(n as i64),
            _ => Kind::Int((n << (64 - size * 8)) as i64 >> (64 - size * 8)),
        };
        e.at = at;
        Some(())
    }
    fill(&mut out, real, &mut &bytes[..], array.at)?;
    Some(out)
}
