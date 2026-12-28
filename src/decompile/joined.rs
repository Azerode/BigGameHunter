//! Texts and lists that take several parameters, results or variables: an
//! address and its length, and the capacity of a list. The source has one name
//! for all of it. The tables of the program say which parameters belong
//! together; what they are comes from what functions give each other.

use super::ir::*;
use super::signature::Place;
use super::types::{Shared, Typed};
use super::{several, Body, Context};
use crate::ctype::CType;
use crate::symbols::{whole, Group, Groups};
use std::collections::{BTreeMap, BTreeSet};

/// Parts of a text, and of a list.
const TEXT: usize = 2;
const LIST: usize = 3;

/// The texts and lists of all the functions.
#[derive(Default)]
pub struct Joined {
    functions: BTreeMap<u64, Groups>,
}

/// Where the parts of a value come from.
#[derive(Debug, Clone, PartialEq)]
enum Item {
    Param(usize),
    /// A result of a function, by the address of the call.
    Result(u64, usize, u64),
    /// An address, which can be the one of a constant text.
    Text(u64),
    Const(u64),
    Other,
}

/// What a function gives to others.
struct Facts {
    addr: u64,
    calls: Vec<(u64, Vec<Item>)>,
    /// What each `return` gives.
    returns: Vec<Vec<Item>>,
    /// Parameters that belong together.
    params: Vec<(usize, usize)>,
    /// Number of results.
    results: usize,
}

/// Position of the results of a function among its parameters.
fn first_result(body: &Body) -> usize {
    body.params.iter().take_while(|p| !matches!(p.place, Place::Result(_))).count()
}

/// Number of a result of a call, from the register that has it.
fn number(cx: &Context, c: &Call, register: usize) -> Option<usize> {
    several::returned_in(cx, c)?.iter().position(|r| *r == register).map(|n| n + 1)
}

/// The variables that have a parameter or a result of a call.
fn sources(cx: &Context, body: &Body) -> BTreeMap<VarId, Item> {
    let func = &body.func;
    let mut out: BTreeMap<VarId, Item> = body.param_vars.iter().enumerate().filter_map(|(i, v)| Some(((*v)?, Item::Param(i)))).collect();
    let mut calls: BTreeMap<u64, &Call> = BTreeMap::new();
    for s in func.blocks.iter().flat_map(|b| &b.stmts) {
        for e in s.exprs() {
            each_call(e, &mut |c| {
                calls.insert(c.site, c);
            });
        }
    }
    for s in func.blocks.iter().flat_map(|b| &b.stmts) {
        let Stmt::Assign(v, Expr::Call(c), _) = s else { continue };
        match c.callee {
            Callee::Address(f) => {
                out.entry(*v).or_insert(Item::Result(f, 0, c.site));
            }
            Callee::Result(register) => {
                let Some(call) = calls.get(&c.site) else { continue };
                if let (Callee::Address(f), Some(n)) = (&call.callee, number(cx, call, register)) {
                    out.entry(*v).or_insert(Item::Result(*f, n, c.site));
                }
            }
            _ => {}
        }
    }
    // Loops start with a copy.
    for s in func.blocks.iter().flat_map(|b| &b.stmts) {
        if let Stmt::Assign(v, Expr::Var(from), _) = s {
            if let Some(item) = out.get(from).cloned() {
                out.entry(*v).or_insert(item);
            }
        }
    }
    out
}

/// Every call inside an expression, except those that only stand for a result.
fn each_call<'a>(e: &'a Expr, look: &mut dyn FnMut(&'a Call)) {
    if let Expr::Call(c) = e {
        if !matches!(c.callee, Callee::Result(_)) {
            look(c);
        }
    }
    e.children().into_iter().for_each(|x| each_call(x, look));
}

fn facts(cx: &Context, body: &Body) -> Facts {
    let func = &body.func;
    let sources = sources(cx, body);
    let item = |e: &Expr| match e {
        Expr::Var(v) => sources.get(v).cloned().unwrap_or(Item::Other),
        Expr::Addr(a) => Item::Text(*a),
        Expr::Const(n, _) => Item::Const(*n),
        Expr::Call(c) => if let Callee::Address(f) = c.callee { Item::Result(f, 0, c.site) } else { Item::Other },
        _ => Item::Other,
    };
    let mut calls = Vec::new();
    let mut returns = Vec::new();
    let mut sites: BTreeMap<u64, &Call> = BTreeMap::new();
    for b in &func.blocks {
        for e in b.stmts.iter().flat_map(Stmt::exprs).chain(b.term.exprs()) {
            each_call(e, &mut |c| {
                sites.insert(c.site, c);
                if let Callee::Address(f) = c.callee {
                    calls.push((f, c.args.iter().map(item).collect()));
                }
            });
        }
    }
    let first = first_result(body);
    let others = body.params.len() - first;
    let mut results = 0;
    for b in &func.blocks {
        let Term::Return(values) = &b.term else { continue };
        let Some(value) = values.first() else { continue };
        results = others + 1;
        let mut all = vec![Item::Other; results];
        all[0] = item(value);
        for s in &b.stmts {
            if let Stmt::Store { addr: Expr::Var(v), value, .. } = s {
                if let Some(n) = body.param_vars[first..].iter().position(|p| *p == Some(*v)) {
                    all[n + 1] = item(value);
                }
            }
        }
        if let Item::Result(_, 0, site) = all[0] {
            for (n, v) in body.param_vars[first..].iter().enumerate() {
                let Some((&(_, register), _)) = func.passed.iter().find(|p| p.0 .0 == site && Some(*p.1) == *v) else { continue };
                let Some(call) = sites.get(&site) else { continue };
                if let (Callee::Address(f), Some(k)) = (&call.callee, number(cx, call, register)) {
                    all[n + 1] = Item::Result(*f, k, site);
                }
            }
        }
        returns.push(all);
    }
    let outer = cx.program.image.outer().map(Place::Register);
    let before = usize::from(body.params.first().is_some_and(|p| Some(p.place) == outer));
    let told = cx.program.image.told.joined.get(&body.addr);
    let params = told.into_iter().flatten().map(|j| (j.0 + before, j.1)).filter(|j| j.0 + j.1 <= first).collect();
    Facts { addr: body.addr, calls, returns, params, results }
}

/// Whether a type is one that a text or a list never starts with.
fn is_other(t: &CType) -> bool {
    matches!(t, CType::Pointer(t) if matches!(&**t, CType::Record(n) if n.ends_with("_methods")))
}

/// Functions of the library, which are not read: their parameters are enough to
/// know what callers give them.
fn unread(cx: &Context, f: u64) -> Facts {
    Facts { addr: f, calls: Vec::new(), returns: Vec::new(), params: possible(cx, f), results: 0 }
}

/// Parameters that can be a text, when no table says which ones belong together.
fn possible(cx: &Context, f: u64) -> Vec<(usize, usize)> {
    let word = cx.program.image.abi.word();
    let fits = |p: &super::signature::Param| !p.float && p.size == word && !matches!(p.place, Place::Result(_));
    let Some(s) = cx.signatures.get(&f) else { return Vec::new() };
    (1..s.params.len()).filter(|i| fits(&s.params[*i - 1]) && fits(&s.params[*i])).map(|i| (i - 1, TEXT)).collect()
}

/// Whether two values are surely not a text.
fn never_text(cx: &Context, items: &[Item]) -> bool {
    match items {
        // A text without any character starts at 1, and one that is not there at 0.
        [Item::Const(a), Item::Const(n)] => *a > 1 || *n > 0,
        [Item::Const(a), _] => *a > 1,
        [Item::Text(a), Item::Const(n)] => super::emit::text_of(&cx.program.image, *a, *n).is_none(),
        [Item::Text(a), _] => cx.program.functions.contains_key(a) || cx.program.image.section_at(*a).is_none_or(|s| s.write),
        [_, Item::Text(_)] => true,
        _ => false,
    }
}

struct Finder<'a> {
    cx: &'a Context<'a>,
    shared: &'a Shared,
    out: Joined,
    /// Structures of the lists that the program describes, by what they contain.
    lists: Vec<(CType, CType)>,
    changed: bool,
}

/// The parts, when they follow each other in the same place.
fn follow(items: &[Item]) -> bool {
    items.windows(2).all(|w| match (&w[0], &w[1]) {
        (Item::Param(a), Item::Param(b)) => a + 1 == *b,
        (Item::Result(f, a, s), Item::Result(g, b, t)) => f == g && s == t && a + 1 == *b,
        _ => false,
    })
}

impl Finder<'_> {
    fn list(&self, first: Option<&CType>) -> Option<CType> {
        // Numbers of the size of an address are what nothing is known about.
        let word = self.cx.program.image.abi.word();
        let first = first.filter(|t| !matches!(t, CType::Pointer(t) if **t == CType::Int(word, true)));
        let known = first.and_then(|t| self.lists.iter().find(|l| l.0 == *t)).map(|l| l.1.clone());
        known.or_else(|| self.cx.program.image.told.types.list.clone())
    }

    /// What the function `f` shows about the values that it gives.
    fn kind(&self, f: u64, items: &[Item]) -> Option<CType> {
        if let [Item::Text(a), Item::Const(n)] = items {
            let text = super::emit::text_of(&self.cx.program.image, *a, *n);
            return self.cx.program.image.told.types.text.clone().filter(|_| text.is_some());
        }
        if !follow(items) {
            return None;
        }
        let (groups, first) = match &items[0] {
            Item::Param(i) => (self.out.params(f), *i),
            Item::Result(g, k, _) => (self.out.results(*g), *k),
            _ => return None,
        };
        groups.iter().find(|g| g.first == first && g.count == items.len()).map(|g| g.t.clone())
    }

    /// `sure` when the function itself uses it so.
    fn add(&mut self, of: &Facts, params: bool, group: Group, sure: bool) {
        let last = group.first + group.count;
        let (possible, first) = match params {
            true => (of.params.contains(&(group.first, group.count)), self.shared.params.get(&(of.addr, group.first)).cloned()),
            false => (last <= of.results, self.shared.results.get(&of.addr).cloned().filter(|_| group.first == 0)),
        };
        let known = self.out.functions.entry(of.addr).or_default();
        let list = if params { &mut known.params } else { &mut known.results };
        if !possible || !sure && first.as_ref().is_some_and(is_other) || list.iter().any(|g| g.first < last && group.first < g.first + g.count) {
            return;
        }
        let place = list.partition_point(|g| g.first < group.first);
        list.insert(place, group.clone());
        self.changed = true;
        // The type of its content can say more.
        if group.count == LIST && Some(&group.t) == self.cx.program.image.told.types.list.as_ref() {
            if let Some(t) = self.list(first.as_ref()) {
                let known = self.out.functions.entry(of.addr).or_default();
                if params { known.params[place].t = t } else { known.results[place].t = t }
            }
        }
    }

    /// A function gives some values where another one has a text or a list: they
    /// are that where they come from.
    fn learn(&mut self, all: &BTreeMap<u64, Facts>, f: &Facts, items: &[Item], t: &CType) {
        if !follow(items) {
            return;
        }
        let count = items.len();
        match &items[0] {
            Item::Param(first) => self.add(f, true, Group { first: *first, count, t: t.clone() }, true),
            Item::Result(g, first, _) => if let Some(g) = all.get(g) { self.add(g, false, Group { first: *first, count, t: t.clone() }, true) },
            _ => {}
        }
    }

    fn look(&mut self, all: &BTreeMap<u64, Facts>, f: &Facts) {
        for (callee, args) in &f.calls {
            for g in self.out.params(*callee).to_vec() {
                if let Some(items) = args.get(g.first..g.first + g.count) {
                    self.learn(all, f, items, &g.t);
                }
            }
            let Some(callee) = all.get(callee) else { continue };
            for &(first, count) in &callee.params {
                let kind = args.get(first..first + count).and_then(|items| self.kind(f.addr, items));
                if let Some(t) = kind {
                    self.add(callee, true, Group { first, count, t }, false);
                }
            }
        }
        for given in &f.returns {
            for g in self.out.results(f.addr).to_vec() {
                if let Some(items) = given.get(g.first..g.first + g.count) {
                    self.learn(all, f, items, &g.t);
                }
            }
            for count in [LIST, TEXT] {
                for first in 0..(given.len() + 1).saturating_sub(count) {
                    if let Some(t) = self.kind(f.addr, &given[first..first + count]) {
                        self.add(f, false, Group { first, count, t }, false);
                    }
                }
            }
        }
    }

    /// What the type of the first parameter says.
    fn start(&mut self, f: &Facts) {
        let pointer = |i: usize| matches!(self.shared.params.get(&(f.addr, i)), Some(CType::Pointer(_)));
        for &(first, count) in &f.params {
            // Hardly any other value has an address and two numbers.
            let numbers = !pointer(first + 1) && !pointer(first + 2);
            let t = self.shared.params.get(&(f.addr, first));
            let kind = match (t, count) {
                (Some(CType::Pointer(t)), TEXT) if matches!(**t, CType::Char | CType::Int(1, _)) => self.cx.program.image.told.types.text.clone(),
                (Some(t @ (CType::Pointer(_) | CType::Int(..))), LIST) if numbers => self.list(Some(t)),
                _ => None,
            };
            if let Some(t) = kind {
                self.add(f, true, Group { first, count, t }, false);
            }
        }
    }
}

impl Joined {
    pub fn params(&self, f: u64) -> &[Group] {
        self.functions.get(&f).map_or(&[], |g| &g.params)
    }

    pub fn results(&self, f: u64) -> &[Group] {
        self.functions.get(&f).map_or(&[], |g| &g.results)
    }

    /// The first result of a function with what belongs to it.
    pub fn first(&self, f: u64) -> Option<&Group> {
        self.results(f).first().filter(|g| g.first == 0)
    }

    pub fn find(cx: &Context, bodies: &[Body], shared: &Shared) -> Joined {
        let told = &cx.program.image.told;
        if told.types.text.is_none() {
            return Joined::default();
        }
        let mut functions = told.groups.clone();
        functions.extend(cx.program.symbols.functions.iter().filter(|f| f.1.groups != Groups::default()).map(|f| (*f.0, f.1.groups.clone())));
        let records = &cx.program.symbols.records;
        let list = |(name, r): (&String, &crate::symbols::Record)| {
            let t = CType::Record(name.clone());
            whole(records, &t).filter(|w| w.len() == LIST).map(|_| (r.fields[0].t.clone(), t))
        };
        let lists = records.iter().filter_map(list).collect();
        let mut all: BTreeMap<u64, Facts> = bodies.iter().map(|b| (b.addr, facts(cx, b))).collect();
        if told.joined.is_empty() {
            let called: BTreeSet<u64> = all.values().flat_map(|f| f.calls.iter().map(|c| c.0)).collect();
            for f in called {
                all.entry(f).or_insert_with(|| unread(cx, f));
            }
            let mut wrong: BTreeSet<(u64, usize)> = BTreeSet::new();
            for (callee, args) in all.values().flat_map(|f| &f.calls) {
                wrong.extend(args.windows(TEXT).enumerate().filter(|(_, w)| never_text(cx, w)).map(|(i, _)| (*callee, i)));
            }
            for f in all.values_mut() {
                if f.params.is_empty() {
                    f.params = possible(cx, f.addr);
                }
                f.params.retain(|p| !wrong.contains(&(f.addr, p.0)));
            }
        }
        for f in all.values() {
            if let Some(known) = functions.get_mut(&f.addr) {
                known.results.retain(|g| g.first + g.count <= f.results);
            }
        }
        let mut finder = Finder { cx, shared, out: Joined { functions }, lists, changed: true };
        // Without a table, the type of an address says nothing of what follows it.
        if !told.joined.is_empty() {
            all.values().for_each(|f| finder.start(f));
        }
        // Each step goes from a function to those that it calls.
        const STEPS: usize = 10;
        for _ in 0..STEPS {
            if !std::mem::replace(&mut finder.changed, false) {
                break;
            }
            all.values().for_each(|f| finder.look(&all, f));
        }
        let mut out = finder.out;
        out.check(cx, bodies);
        out
    }

    /// Forgets the first results that cannot be written as one.
    fn check(&mut self, cx: &Context, bodies: &[Body]) {
        loop {
            let wrong: Vec<u64> = bodies.iter().filter(|b| self.first(b.addr).is_some_and(|g| !self.is_whole(cx, b, g.count))).map(|b| b.addr).collect();
            if wrong.is_empty() {
                return;
            }
            for f in wrong {
                if let Some(g) = self.functions.get_mut(&f) {
                    g.results.remove(0);
                }
            }
        }
    }

    /// Whether each `return` has all the parts of the first result.
    fn is_whole(&self, cx: &Context, body: &Body, count: usize) -> bool {
        let first = first_result(body);
        let func = &body.func;
        let place = |v: &VarId| body.param_vars[first..].iter().position(|p| *p == Some(*v));
        for b in &func.blocks {
            let Term::Return(values) = &b.term else {
                if b.stmts.iter().any(|s| matches!(s, Stmt::Store { addr: Expr::Var(v), .. } if place(v).is_some())) {
                    return false;
                }
                continue;
            };
            let Some(value) = values.first() else { return false };
            let mut parts: BTreeSet<usize> = BTreeSet::from([0]);
            let mut started = false;
            for s in &b.stmts {
                match s {
                    Stmt::Store { addr: Expr::Var(v), .. } if place(v).is_some() => {
                        parts.extend(place(v).map(|n| n + 1));
                        started = true;
                    }
                    // Nothing can come between them.
                    _ if started => return false,
                    _ => {}
                }
            }
            if let Expr::Call(c) = value {
                let Callee::Address(f) = c.callee else { return false };
                let same = self.first(f).is_some_and(|g| g.count == count);
                for (&(_, register), v) in func.passed.iter().filter(|p| p.0 .0 == c.site) {
                    let Some(n) = place(v).map(|n| n + 1).filter(|n| *n < count) else { continue };
                    if !same || number(cx, c, register) != Some(n) {
                        return false;
                    }
                    parts.insert(n);
                }
            }
            if !(0..count).all(|n| parts.contains(&n)) {
                return false;
            }
        }
        // Those that calls receive elsewhere cannot be written.
        let passed = func.passed.iter().filter(|p| place(p.1).is_some_and(|n| n + 1 < count));
        let returned = |site: u64| func.blocks.iter().any(|b| matches!(&b.term, Term::Return(v) if matches!(v.first(), Some(Expr::Call(c)) if c.site == site)));
        passed.into_iter().all(|p| returned(p.0 .0))
    }
}

/// Variables of a function that hold the parts of one value.
pub struct Set {
    pub vars: Vec<Option<VarId>>,
    pub t: CType,
    /// The names of the parts.
    pub parts: Vec<String>,
}

/// What receives a value that a call returns in several parts.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// All of a set.
    Set(usize),
    /// Variables that do not belong together.
    Vars(Vec<Option<VarId>>),
}

/// How a function names the values that have several parts.
#[derive(Default)]
pub struct Places {
    pub sets: Vec<Set>,
    /// The set of each variable, and its part.
    pub of: BTreeMap<VarId, (usize, usize)>,
    /// The parameters that are written as one: the first one, and the set.
    pub params: BTreeMap<usize, usize>,
    /// The same for the addresses where to write results.
    pub outs: BTreeMap<usize, usize>,
    /// The first result and those that belong to it.
    pub first: Option<Set>,
    /// By the address of the call and the number of the result.
    pub targets: BTreeMap<(u64, usize), Target>,
}

impl Places {
    fn add(&mut self, set: Set) -> usize {
        let n = self.sets.len();
        self.of.extend(set.vars.iter().enumerate().filter_map(|(i, v)| Some(((*v)?, (n, i)))));
        self.sets.push(set);
        n
    }

    /// The set of some variables, which is made when they are in none.
    fn target(&mut self, vars: Vec<Option<VarId>>, group: &Group, parts: &[String]) -> Target {
        let known: BTreeSet<usize> = vars.iter().flatten().filter_map(|v| self.of.get(v)).map(|p| p.0).collect();
        let free = |s: &Places, n: Option<usize>| {
            vars.iter().enumerate().all(|(i, v)| {
                let Some(v) = v else { return true };
                match (s.of.get(v), n) {
                    (Some(place), n) => Some(place.0) == n && place.1 == i,
                    (None, Some(n)) => s.sets[n].vars.get(i).is_some_and(Option::is_none),
                    (None, None) => true,
                }
            })
        };
        match known.len() {
            0 if vars.iter().flatten().count() > 1 && vars.iter().flatten().collect::<BTreeSet<_>>().len() == vars.iter().flatten().count() => {
                Target::Set(self.add(Set { vars, t: group.t.clone(), parts: parts.to_vec() }))
            }
            1 => {
                let n = *known.first().unwrap_or(&0);
                if self.sets[n].vars.len() != vars.len() || !free(self, Some(n)) {
                    return Target::Vars(vars);
                }
                for (i, v) in vars.iter().enumerate() {
                    if let Some(v) = v {
                        self.sets[n].vars[i] = Some(*v);
                        self.of.insert(*v, (n, i));
                    }
                }
                Target::Set(n)
            }
            _ => Target::Vars(vars),
        }
    }

    pub fn find(cx: &Context, joined: &Joined, body: &Body, typed: &Typed) -> Places {
        let mut out = Places::default();
        let records = &cx.program.symbols.records;
        let parts = |g: &Group| whole(records, &g.t).filter(|p| p.len() == g.count);
        let first = first_result(body);
        for g in joined.params(body.addr) {
            let (Some(parts), Some(vars)) = (parts(g), body.param_vars[..first].get(g.first..g.first + g.count)) else { continue };
            let n = out.add(Set { vars: vars.to_vec(), t: g.t.clone(), parts });
            out.params.insert(g.first, n);
        }
        for g in joined.results(body.addr) {
            let Some(parts) = parts(g) else { continue };
            let vars = |from: usize, to: usize| body.param_vars.get(first + from - 1..first + to - 1).map(<[_]>::to_vec);
            if g.first == 0 {
                let Some(others) = vars(1, g.count) else { continue };
                out.first = Some(Set { vars: std::iter::once(None).chain(others).collect(), t: g.t.clone(), parts });
            } else if let Some(vars) = vars(g.first, g.first + g.count) {
                let n = out.sets.len();
                // They are addresses: `of` is for values.
                out.sets.push(Set { vars, t: g.t.clone(), parts });
                out.outs.insert(first + g.first - 1, n);
            }
        }
        if joined.functions.is_empty() {
            return out;
        }
        let wanted = several::wanted(&body.func);
        for s in body.func.blocks.iter().flat_map(|b| &b.stmts) {
            let whole = match s {
                Stmt::Assign(v, Expr::Call(c), _) if !matches!(c.callee, Callee::Result(_)) => Some((c.site, Some(*v))),
                Stmt::Eval(Expr::Call(c), _) => Some((c.site, None)),
                _ => None,
            };
            let mut calls = Vec::new();
            s.exprs().into_iter().for_each(|e| each_call(e, &mut |c| calls.push(c)));
            for c in calls {
                let Callee::Address(f) = c.callee else { continue };
                let Some(registers) = several::returned_in(cx, c) else { continue };
                for g in joined.results(f) {
                    let Some(parts) = parts(g) else { continue };
                    let var = |n: usize| match n.checked_sub(1) {
                        None => whole.filter(|w| w.0 == c.site).and_then(|w| w.1),
                        Some(n) => registers.get(n).and_then(|r| wanted.get(&(c.site, *r))).copied(),
                    };
                    // Inside another expression, only the first one can be read.
                    if g.first == 0 && whole.is_none_or(|w| w.0 != c.site) {
                        continue;
                    }
                    let vars: Vec<Option<VarId>> = (g.first..g.first + g.count).map(var).collect();
                    let fits = |v: &VarId| !typed.vars[*v].is_float();
                    let target = if vars.iter().flatten().all(fits) { out.target(vars, g, &parts) } else { Target::Vars(vars) };
                    out.targets.insert((c.site, g.first), target);
                }
            }
        }
        out.used_together(cx, joined, body, typed);
        out
    }

    /// Variables that are given as one value to a function or to the caller.
    fn used_together(&mut self, cx: &Context, joined: &Joined, body: &Body, typed: &Typed) {
        let mut found: Vec<(Vec<VarId>, &Group)> = Vec::new();
        let vars = |values: &[&Expr]| -> Option<Vec<VarId>> { values.iter().map(|e| if let Expr::Var(v) = e { Some(*v) } else { None }).collect() };
        for b in &body.func.blocks {
            for e in b.stmts.iter().flat_map(Stmt::exprs).chain(b.term.exprs()) {
                each_call(e, &mut |c| {
                    let Callee::Address(f) = c.callee else { return };
                    for g in joined.params(f) {
                        let values: Option<Vec<&Expr>> = c.args.get(g.first..g.first + g.count).map(|v| v.iter().collect());
                        found.extend(values.and_then(|v| vars(&v)).map(|v| (v, g)));
                    }
                });
            }
            let (Term::Return(values), Some(g)) = (&b.term, joined.first(body.addr)) else { continue };
            let stored = |place: &Option<VarId>| {
                b.stmts.iter().find_map(|s| match s {
                    Stmt::Store { addr: Expr::Var(v), value, .. } if Some(*v) == *place => Some(value),
                    _ => None,
                })
            };
            let others = self.first.iter().flat_map(|f| &f.vars[1..]).map(stored);
            let all: Option<Vec<&Expr>> = std::iter::once(values.first()).chain(others).collect();
            found.extend(all.and_then(|v| vars(&v)).map(|v| (v, g)));
        }
        let records = &cx.program.symbols.records;
        for (vars, g) in found {
            let Some(parts) = whole(records, &g.t).filter(|p| p.len() == vars.len()) else { continue };
            // The address where to write a result is not a value.
            let fits = |v: &VarId| !typed.vars[*v].is_float() && (!body.param_vars.contains(&Some(*v)) || self.of.contains_key(v));
            if vars.iter().all(fits) {
                self.target(vars.into_iter().map(Some).collect(), g, &parts);
            }
        }
        // What one receives at once comes from another one.
        for b in body.func.blocks.iter().rev() {
            for i in (0..b.stmts.len()).rev() {
                let value = |s: &Stmt| if let Stmt::Assign(v, Expr::Var(from), _) = s { Some((*self.of.get(v)?, *from)) } else { None };
                let Some(((n, _), _)) = value(&b.stmts[i]) else { continue };
                let count = self.sets[n].vars.len();
                let run: Vec<((usize, usize), VarId)> = b.stmts[i..].iter().take(count).filter_map(value).collect();
                let vars: Option<Vec<VarId>> = (0..count).map(|k| run.iter().find(|r| r.0 == (n, k)).map(|r| r.1)).collect();
                let fits = |v: &VarId| !typed.vars[*v].is_float() && (!body.param_vars.contains(&Some(*v)) || self.of.contains_key(v));
                if let Some(vars) = vars.filter(|v| v.iter().all(fits)) {
                    let group = Group { first: 0, count, t: self.sets[n].t.clone() };
                    let parts = self.sets[n].parts.clone();
                    self.target(vars.into_iter().map(Some).collect(), &group, &parts);
                }
            }
        }
    }
}
