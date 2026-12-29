//! Methods with `yield` or `await`. The compiler cuts them in pieces, puts them
//! in the `MoveNext` of a type of its own, and keeps a number that tells where
//! to go on. Here the pieces follow each other again.
//!
//! The number has the same value each time the code starts for the first time,
//! so the tests on it have a known answer. Each place that stops leads straight
//! to the place where the code goes on.

use super::waits::protect;
use super::hidden::{closure_of, each, is_this, known, move_vars, remove_unreachable, source_name, values, without_circles, Hidden, Refused};
use crate::dotnet::code::{Body, Clause, Protection};
use crate::dotnet::lift::{Block, End, Lifted, AGAIN};
use crate::dotnet::signature::{Type, TypeId};
use crate::dotnet::tree::*;
use crate::dotnet::{Assembly, FieldRef};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// What a method is in the source.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum Form {
    #[default]
    Plain,
    /// With the type of what it gives in the end.
    Async(Type),
    /// It gives values one by one.
    Iterator,
    /// The same, and it waits between them.
    AsyncIterator,
}

const STATE: [&str; 2] = ["<>1__state", "$State"];
const CURRENT: [&str; 2] = ["<>2__current", "$Current"];
/// In a method with both `yield` and `await`: the answer to the one that asks
/// for a value, whether that one wants to stop, and what cancels the method.
const PROMISE: [&str; 1] = ["<>v__promiseOfValueOrEnd"];
const DISPOSE: [&str; 1] = ["<>w__disposeMode"];
const TOKENS: [&str; 1] = ["<>x__combinedTokens"];
const BUILDER: [&str; 2] = ["<>t__builder", "$Builder"];

/// Before the first piece of a method with `await`, and of one with `yield`.
const NOT_STARTED: i64 = -1;
const FIRST: i64 = 0;
/// The same for one with both, whose numbers for `yield` go down from the next.
const BOTH: i64 = -3;

/// A type that the compiler made for one method.
pub fn is_machine(a: &Assembly, index: usize) -> bool {
    let t = &a.types[index];
    t.outer.is_some() && t.fields.clone().any(|f| STATE.contains(&a.fields[f].name.as_str()))
}

fn machine(a: &Assembly, ty: &Type) -> Option<usize> {
    match ty {
        Type::Named(TypeId::Own(i), _) if is_machine(a, *i) => Some(*i),
        Type::Ref(t) | Type::Pointer(t) => machine(a, t),
        _ => None,
    }
}

/// The type that holds the code of a method, seen from what starts it.
pub fn started(a: &Assembly, method: usize, lifted: &Lifted) -> Option<usize> {
    let mut found = None;
    for e in lifted.blocks.values().flat_map(|b| b.stmts.iter().chain(b.end.expr())) {
        e.walk(&mut |e| {
            let owner = match &e.kind {
                Kind::Field(Some(_), f) => machine(a, &f.owner),
                Kind::New(m, _) => machine(a, &m.owner),
                _ => None,
            };
            found = found.or(owner);
        });
    }
    found.filter(|t| *t != a.methods[method].owner)
}

/// A block: the method that it comes from, its place there, and its part when
/// it was cut.
type Key = (usize, u32, u32);

struct Machine<'m, 'a, 'b> {
    h: &'m mut Hidden<'a, 'b>,
    /// The type that the compiler made.
    index: usize,
    body: Body,
    lifted: Lifted,
    own: BTreeSet<VarId>,
    defs: HashMap<VarId, Expr>,
    /// Local variables with the number of the piece.
    states: BTreeSet<VarId>,
}

/// The code of a method that `lifted` starts.
pub fn follow(h: &mut Hidden, index: usize, lifted: &Lifted) -> Result<(Body, Lifted, BTreeSet<VarId>, Form), Refused> {
    let a = h.a;
    let named = |names: &[&str]| a.types[index].fields.clone().any(|f| names.contains(&a.fields[f].name.as_str()));
    let (gives, waits) = (named(&CURRENT), named(&BUILDER));
    if !gives && !waits {
        return Err("a method that stops in an unusual way");
    }
    given_params(h, index, lifted)?;
    let method = a.types[index].methods.clone().find(|m| a.methods[*m].name == "MoveNext").ok_or("a method without code")?;
    let (body, lifted, own) = h.raw(method, false)?;
    let mut m = Machine { h, index, body, lifted, own, defs: HashMap::new(), states: BTreeSet::new() };
    m.defs = values(&m.lifted);
    m.find_states();
    let form = if gives && waits {
        m.both()?;
        Form::AsyncIterator
    } else if gives {
        m.yields()?;
        Form::Iterator
    } else {
        Form::Async(m.awaits()?)
    };
    m.drop_states()?;
    m.fields()?;
    if waits {
        protect(&mut m.body, &mut m.lifted, &mut m.h.vars, &mut m.own);
    }
    m.clean_up();
    m.h.absorbed.extend(a.types[index].methods.clone());
    Ok((m.body, m.lifted, m.own, form))
}

/// Finds which field holds each parameter.
fn given_params(h: &mut Hidden, index: usize, lifted: &Lifted) -> Result<(), Refused> {
    let a = h.a;
    let defs = values(lifted);
    let fields = a.types[index].fields.clone();
    for e in lifted.blocks.values().flat_map(|b| &b.stmts) {
        let Kind::Assign(place, value) = &e.kind else { continue };
        let Kind::Field(Some(_), f) = &place.kind else { continue };
        let Some(own) = f.own.filter(|i| fields.contains(i)) else { continue };
        if is_this(&f.name) || STATE.contains(&f.name.as_str()) || BUILDER.contains(&f.name.as_str()) {
            continue;
        }
        let Kind::Var(v) = known(&defs, value).kind else { return Err("a method that starts in an unusual way") };
        h.fields.insert(own, v);
        // Each run of the code starts with a copy of the parameter.
        if let Some(name) = f.name.strip_prefix("<>3__") {
            if let Some(copy) = fields.clone().find(|i| a.fields[*i].name == name) {
                h.fields.insert(copy, v);
            }
        }
    }
    Ok(())
}

/// What an object is, without the address that leads to it.
fn target<'e>(defs: &'e HashMap<VarId, Expr>, e: &'e Expr) -> &'e Expr {
    let mut e = known(defs, e);
    while let Kind::Deref(inner) | Kind::Address(inner) = &e.kind {
        e = known(defs, inner);
    }
    e
}

/// The variable with what tells when the result is there.
fn waiter(defs: &HashMap<VarId, Expr>, e: &Expr) -> Option<VarId> {
    match &e.kind {
        // Those of `dynamic` values are first copied.
        Kind::Cast(inner) if e.ty.is_dynamic() => variable(known(defs, inner)),
        _ => variable(e),
    }
}

/// What a condition comes from, without the conversions of a `dynamic` value.
fn answered<'e>(defs: &'e HashMap<VarId, Expr>, e: &'e Expr) -> &'e Expr {
    let mut e = known(defs, e);
    while let Kind::Convert { from: inner, .. } | Kind::Cast(inner) = &e.kind {
        if !e.ty.is_dynamic() && !inner.ty.is_dynamic() {
            break;
        }
        e = known(defs, inner);
    }
    e
}

/// The variable that a statement fills, and its value.
fn filled(e: &Expr) -> Option<(VarId, &Expr)> {
    match &e.kind {
        Kind::Assign(place, value) => if let Kind::Var(v) = place.kind { Some((v, value)) } else { None },
        _ => None,
    }
}

/// The variable that an object is, or whose address it is.
fn variable(e: &Expr) -> Option<VarId> {
    match &e.kind {
        Kind::Var(v) => Some(*v),
        Kind::Address(e) => variable(e),
        _ => None,
    }
}

/// The name of the method that an expression calls, and its first operand.
fn called(e: &Expr) -> Option<(&str, &Expr)> {
    match &e.kind {
        Kind::Call(c) => Some((&c.method.name, c.object.as_ref().or(c.args.first())?)),
        Kind::Property(p) => Some((&p.name, p.object.as_ref()?)),
        _ => None,
    }
}

impl Machine<'_, '_, '_> {
    /// The field of the machine that an expression is.
    fn field<'e>(&self, e: &'e Expr) -> Option<&'e FieldRef> {
        match &e.kind {
            Kind::Field(Some(_), f) if machine(self.h.a, &f.owner) == Some(self.index) => Some(f),
            _ => None,
        }
    }

    fn is_field(&self, e: &Expr, names: &[&str]) -> bool {
        self.field(target(&self.defs, e)).is_some_and(|f| names.contains(&f.name.as_str()))
    }

    /// The value that a statement gives to the number of the piece.
    fn sets_state(&self, e: &Expr) -> Option<Option<i64>> {
        let Kind::Assign(place, value) = &e.kind else { return None };
        let number = || if let Kind::Int(n) = known(&self.defs, value).kind { Some(n) } else { None };
        self.field(place).filter(|f| STATE.contains(&f.name.as_str())).map(|_| number())
    }

    fn find_states(&mut self) {
        for e in self.lifted.blocks.values().flat_map(|b| &b.stmts) {
            if let Some((v, value)) = filled(e) {
                if self.is_field(value, &STATE) {
                    self.states.insert(v);
                }
            }
        }
    }

    /// The value of an expression that only depends on the number of the piece.
    fn eval(&self, e: &Expr, state: i64) -> Option<i64> {
        let two = |a: &Expr, b: &Expr| Some((self.eval(a, state)?, self.eval(b, state)?));
        match &e.kind {
            Kind::Int(n) => Some(*n),
            Kind::Var(v) if self.states.contains(v) => Some(state),
            Kind::Var(v) => self.eval(self.defs.get(v)?, state),
            Kind::Field(..) if self.is_field(e, &STATE) => Some(state),
            Kind::Truth(e) => Some(i64::from(self.eval(e, state)? != 0)),
            Kind::Not(e) => Some(i64::from(self.eval(e, state)? == 0)),
            Kind::Convert { from, .. } => self.eval(from, state),
            Kind::Binary { op: Op::Add, left, right, .. } => two(left, right).map(|(a, b)| i64::from((a as i32).wrapping_add(b as i32))),
            Kind::Binary { op: Op::Sub, left, right, .. } => two(left, right).map(|(a, b)| i64::from((a as i32).wrapping_sub(b as i32))),
            Kind::Compare { test, unsigned, left, right } => {
                let (a, b) = two(left, right)?;
                let (a, b) = if *unsigned { (i64::from(a as u32), i64::from(b as u32)) } else { (a, b) };
                Some(i64::from(match test {
                    Test::Eq => a == b,
                    Test::Ne => a != b,
                    Test::Lt => a < b,
                    Test::Le => a <= b,
                    Test::Gt => a > b,
                    Test::Ge => a >= b,
                }))
            }
            _ => None,
        }
    }

    /// Where a block leads for one number, when only the number decides.
    fn decided(&self, end: &End, state: i64) -> Option<u32> {
        match end {
            End::Goto(t) => Some(*t),
            End::Test(c, yes, no) => self.eval(c, state).map(|n| if n != 0 { *yes } else { *no }),
            End::Switch(e, all, other) => self.eval(e, state).map(|n| usize::try_from(n).ok().and_then(|n| all.get(n)).copied().unwrap_or(*other)),
            _ => None,
        }
    }

    /// The block where the code goes on with a number.
    fn resumed(&self, state: i64) -> Result<u32, Refused> {
        let mut at = 0;
        for _ in 0..self.lifted.blocks.len() + 1 {
            let b = &self.lifted.blocks[&at];
            if b.stmts.iter().any(|e| self.sets_state(e).is_some()) {
                return Ok(at);
            }
            at = self.decided(&b.end, state).ok_or("the way back into the code is not clear")?;
        }
        Err("the way back into the code is not clear")
    }

    /// Removes a clause with its answer.
    fn drop_clause(&mut self, n: usize) {
        let c = self.body.clauses.remove(n);
        self.lifted.starts.remove(&c.handler.0);
        self.lifted.caught.remove(&c.handler.0);
        self.lifted.blocks.retain(|at, _| !(c.handler.0..c.handler.1).contains(&(at & !AGAIN)));
    }

    /// Answers the tests on the number as they are the first time, and removes
    /// what is only there to come back.
    fn straighten(&mut self, state: i64) {
        let ends: Vec<(u32, u32)> = self.lifted.blocks.iter().filter(|(_, b)| !matches!(b.end, End::Goto(_))).filter_map(|(at, b)| Some((*at, self.decided(&b.end, state)?))).collect();
        for (at, t) in ends {
            self.lifted.blocks.get_mut(&at).unwrap().end = End::Goto(t);
        }
        loop {
            remove_unreachable(&mut self.lifted);
            let empty = self.body.clauses.iter().position(|c| !self.lifted.blocks.keys().any(|at| (c.body.0..c.body.1).contains(&(at & !AGAIN))));
            match empty {
                Some(n) => self.drop_clause(n),
                None => break,
            }
        }
    }

    // `yield` and `await`.

    fn both(&mut self) -> Result<(), Refused> {
        let promised = |m: &Self, e: &Expr, method: &str| matches!(&e.kind, Kind::Call(c) if c.method.name == method && c.object.as_ref().is_some_and(|o| m.is_field(o, &PROMISE)));
        let outer = self.body.clauses.iter().position(|c| matches!(c.kind, Protection::Catch(_)) && self.lifted.blocks.get(&c.handler.0).is_some_and(|b| self.lifted.blocks.range(super::waits::between(c.handler)).any(|(_, b)| b.stmts.iter().any(|e| promised(self, e, "SetException"))) && !b.stmts.is_empty()));
        self.drop_clause(outer.ok_or("a method that waits in an unusual way")?);
        let places: Vec<u32> = self.lifted.blocks.keys().copied().collect();
        // The method ends, or `yield break` leaves the `try` that it is in.
        for at in &places {
            let b = &self.lifted.blocks[at];
            let stops = |e: &Expr| matches!(&e.kind, Kind::Assign(place, value) if self.is_field(place, &DISPOSE) && matches!(known(&self.defs, value).kind, Kind::Int(1)));
            let Some(i) = b.stmts.iter().position(|e| stops(e) || promised(self, e, "SetResult") && matches!(&e.kind, Kind::Call(c) if matches!(c.args[..], [Expr { kind: Kind::Int(0), .. }]))) else { continue };
            let place = b.stmts[i].at;
            let b = self.lifted.blocks.get_mut(at).unwrap();
            b.stmts.truncate(i);
            b.end = End::Return(None, place);
        }
        for at in &places {
            let stmts = &self.lifted.blocks[at].stmts;
            let Some((stop, state)) = stmts.iter().enumerate().find_map(|(i, e)| Some((i, self.sets_state(e)??)).filter(|s| s.1 < BOTH)) else { continue };
            let value = stmts[..stop].iter().rposition(|e| matches!(&e.kind, Kind::Assign(place, _) if self.is_field(place, &CURRENT))).ok_or("a method that stops in an unusual way")?;
            let next = self.resumed(state)?;
            let b = self.lifted.blocks.get_mut(at).unwrap();
            b.stmts.truncate(stop);
            let e = &mut b.stmts[value];
            let Kind::Assign(place, value) = std::mem::replace(&mut e.kind, Kind::Null) else { unreachable!() };
            *e = Expr::new(Kind::Yield(Some(value)), place.ty, e.at);
            b.end = End::Goto(next);
        }
        let mut waited = Vec::new();
        for at in &places {
            waited.extend(self.await_at(*at));
        }
        // Nobody wants to stop, and nothing cancels.
        for at in &places {
            let End::Test(c, yes, no) = &self.lifted.blocks[at].end else { continue };
            let (c, no) = if let Kind::Not(c) = &c.kind { (&**c, *yes) } else { (c, *no) };
            let c = if let Kind::Truth(c) = &c.kind { c } else { c };
            if self.is_field(c, &DISPOSE) || self.is_field(c, &TOKENS) {
                self.lifted.blocks.get_mut(at).unwrap().end = End::Goto(no);
            }
        }
        self.straighten(-1);
        self.shorten(&waited);
        // What the end of the method frees.
        let mut blocks = std::mem::take(&mut self.lifted.blocks);
        for b in blocks.values_mut() {
            b.stmts.retain(|e| match &e.kind {
                Kind::Assign(place, _) => !self.is_field(place, &CURRENT) && !self.is_field(place, &DISPOSE) && !self.is_field(place, &TOKENS),
                Kind::Call(c) if c.method.name == "Complete" => !c.object.as_ref().is_some_and(|o| self.is_field(o, &BUILDER)),
                _ => true,
            });
        }
        self.lifted.blocks = blocks;
        Ok(())
    }

    // `yield`.

    fn yields(&mut self) -> Result<(), Refused> {
        let is_dispose = |e: &Expr| matches!(&e.kind, Kind::Call(c) if c.method.name.ends_with("Dispose") && machine(self.h.a, &c.method.owner) == Some(self.index));
        let outer = self.body.clauses.iter().position(|c| c.kind == Protection::Fault && self.lifted.blocks.get(&c.handler.0).is_some_and(|b| b.stmts.iter().any(is_dispose)));
        if let Some(n) = outer {
            self.drop_clause(n);
        }
        let places: Vec<u32> = self.lifted.blocks.keys().copied().collect();
        for at in places {
            let stmts = &self.lifted.blocks[&at].stmts;
            let Some((stop, state)) = stmts.iter().enumerate().find_map(|(i, e)| Some((i, self.sets_state(e)??)).filter(|s| s.1 > 0)) else { continue };
            let value = stmts[..stop].iter().rposition(|e| matches!(&e.kind, Kind::Assign(place, _) if self.is_field(place, &CURRENT))).ok_or("a method that stops in an unusual way")?;
            let next = self.resumed(state)?;
            let b = self.lifted.blocks.get_mut(&at).unwrap();
            b.stmts.truncate(stop);
            let e = &mut b.stmts[value];
            let Kind::Assign(place, value) = std::mem::replace(&mut e.kind, Kind::Null) else { unreachable!() };
            *e = Expr::new(Kind::Yield(Some(value)), place.ty, e.at);
            b.end = End::Goto(next);
        }
        self.straighten(FIRST);
        self.stops()?;
        self.finallys()
    }

    /// `MoveNext` answers false when there is nothing more to give.
    fn stops(&mut self) -> Result<(), Refused> {
        let mut answers: BTreeSet<VarId> = BTreeSet::new();
        for b in self.lifted.blocks.values_mut() {
            let End::Return(value, at) = &b.end else { continue };
            let value = value.as_ref().map(|e| known(&self.defs, e));
            match value.map(|e| &e.kind) {
                Some(Kind::Int(0)) => {}
                Some(Kind::Var(v)) => drop(answers.insert(*v)),
                _ => return Err("a method that stops in an unusual way"),
            }
            b.end = End::Return(None, *at);
        }
        for b in self.lifted.blocks.values_mut() {
            let wrong = b.stmts.iter().filter_map(filled).any(|(v, value)| answers.contains(&v) && value.kind != Kind::Int(0));
            if wrong {
                return Err("a method that stops in an unusual way");
            }
            b.stmts.retain(|e| filled(e).is_none_or(|(v, value)| !answers.contains(&v) && !matches!(value.kind, Kind::Var(w) if answers.contains(&w))));
        }
        Ok(())
    }

    /// The method for a `finally` that a statement calls.
    fn finally_of(&self, e: &Expr) -> Option<usize> {
        let Kind::Call(c) = &e.kind else { return None };
        c.method.own.filter(|m| self.finally_number(*m).is_some())
    }

    fn finally_number(&self, method: usize) -> Option<i64> {
        let m = &self.h.a.methods[method];
        m.name.strip_prefix("<>m__Finally").filter(|_| m.owner == self.index)?.parse().ok()
    }

    /// Each `finally` of the source is a method, and the number tells inside
    /// which `try` the code is.
    fn finallys(&mut self) -> Result<(), Refused> {
        let a = self.h.a;
        let methods: BTreeMap<i64, usize> = a.types[self.index].methods.clone().filter_map(|m| Some((-2 - self.finally_number(m)?, m))).collect();
        if methods.is_empty() {
            return Ok(());
        }
        let mut pieces: BTreeMap<Key, Block> = BTreeMap::new();
        let mut around: BTreeMap<i64, i64> = BTreeMap::new();
        self.cut(0, &mut pieces);
        let mut clauses: Vec<(usize, Clause)> = self.body.clauses.iter().map(|c| (0, c.clone())).collect();
        let (starts, caught) = (std::mem::take(&mut self.lifted.starts), std::mem::take(&mut self.lifted.caught));
        let mut starts: Vec<Key> = starts.into_iter().map(|s| (0, s, 0)).collect();
        let mut caught: Vec<(Key, VarId)> = caught.into_iter().map(|(at, v)| ((0, at, 0), v)).collect();
        let first_addr = self.body.addr;
        for (n, (state, method)) in methods.iter().enumerate() {
            let (body, lifted, own) = self.h.raw(*method, false)?;
            let main = std::mem::replace(&mut self.lifted, lifted);
            self.defs.extend(values(&self.lifted));
            without_circles(&mut self.defs);
            let first = self.lifted.blocks.get(&0).ok_or("a `finally` without code")?;
            let parent = first.stmts.iter().find_map(|e| self.sets_state(e)).flatten().ok_or("a `finally` that is not clear")?;
            around.insert(*state, parent);
            // Places are from the start of the main method.
            let shift = u32::try_from(body.addr as i64 - first_addr as i64).unwrap_or(0);
            for v in &own {
                for n in &mut self.h.vars[*v].names {
                    (n.start, n.end) = (n.start.saturating_add(shift), n.end.saturating_add(shift));
                }
            }
            self.own.extend(own);
            for b in self.lifted.blocks.values_mut() {
                b.stmts.iter_mut().chain(b.end.expr_mut()).for_each(|e| moved(e, shift));
                if let End::Return(..) = b.end {
                    b.end = End::Finished;
                }
            }
            self.lifted.blocks.get_mut(&0).unwrap().stmts.retain(|e| !matches!(&e.kind, Kind::Assign(place, _) if matches!(&place.kind, Kind::Field(Some(_), f) if STATE.contains(&f.name.as_str()))));
            for (at, b) in std::mem::take(&mut self.lifted.blocks) {
                pieces.insert((n + 1, at, 0), b);
            }
            clauses.extend(body.clauses.into_iter().map(|c| (n + 1, c)));
            starts.extend(self.lifted.starts.iter().map(|s| (n + 1, *s, 0)));
            caught.extend(self.lifted.caught.iter().map(|(at, v)| ((n + 1, *at, 0), *v)));
            self.h.notes.append(&mut self.lifted.notes);
            self.lifted = main;
        }
        let states = self.follow_states(&pieces, &around)?;
        let units: BTreeMap<i64, usize> = methods.keys().enumerate().map(|(n, s)| (*s, n + 1)).collect();
        let mut order = Order { pieces, states, around, units, out: Vec::new(), ranges: Vec::new(), entries: BTreeMap::new() };
        order.enter()?;
        let main: Vec<Key> = order.pieces.keys().filter(|k| k.0 == 0 && k.1 & AGAIN == 0 && k.2 != ENTRY).copied().collect();
        order.place(&main, &[])?;
        self.renumber(order, clauses, starts, caught)
    }

    /// Cuts the blocks after each change of the number.
    fn cut(&mut self, unit: usize, pieces: &mut BTreeMap<Key, Block>) {
        for (at, b) in std::mem::take(&mut self.lifted.blocks) {
            let mut part = 0;
            let mut now = Vec::new();
            for e in b.stmts {
                let ends = self.sets_state(&e).is_some() || self.finally_of(&e).is_some();
                now.push(e);
                if ends {
                    pieces.insert((unit, at, part), Block { stmts: std::mem::take(&mut now), end: End::Goto(at) });
                    part += 1;
                }
            }
            pieces.insert((unit, at, part), Block { stmts: now, end: b.end });
        }
    }

    /// The number at the start of each piece.
    fn follow_states(&self, pieces: &BTreeMap<Key, Block>, around: &BTreeMap<i64, i64>) -> Result<BTreeMap<Key, i64>, Refused> {
        let mut out: BTreeMap<Key, i64> = BTreeMap::new();
        let mut waiting: Vec<(Key, i64)> = vec![((0, 0, 0), NOT_STARTED)];
        loop {
            while let Some((key, state)) = waiting.pop() {
                if let Some(before) = out.insert(key, state) {
                    if before != state {
                        return Err("the places of the `finally` are not clear");
                    }
                    continue;
                }
                let Some(b) = pieces.get(&key) else { return Err("a jump leads out of the code") };
                let mut now = state;
                for e in &b.stmts {
                    if let Some(set) = self.sets_state(e) {
                        now = set.ok_or("the number of a piece is not clear")?;
                    } else if let Some(m) = self.finally_of(e) {
                        let state = self.finally_number(m).map(|n| -2 - n).unwrap();
                        now = around[&state];
                    }
                }
                let next = (key.0, key.1, key.2 + 1);
                if pieces.contains_key(&next) {
                    waiting.push((next, now));
                } else {
                    waiting.extend(b.end.exits().into_iter().map(|t| ((0, t, 0), now)));
                }
            }
            // An answer to an exception starts inside the same `try` as what it protects.
            for c in &self.body.clauses {
                if let Some(state) = out.get(&(0, c.body.0, 0)).copied() {
                    let filter = if let Protection::Filter(f, _) = c.kind { Some(f) } else { None };
                    waiting.extend(filter.into_iter().chain([c.handler.0]).map(|h| ((0, h, 0), state)).filter(|(k, _)| !out.contains_key(k) && pieces.contains_key(k)));
                }
            }
            if waiting.is_empty() {
                return Ok(out);
            }
        }
    }

    /// Gives the pieces places that follow each other, with one more clause for
    /// each `finally`.
    fn renumber(&mut self, order: Order, clauses: Vec<(usize, Clause)>, starts: Vec<Key>, caught: Vec<(Key, VarId)>) -> Result<(), Refused> {
        const STEP: u32 = 16;
        let mut number: BTreeMap<Key, u32> = order.out.iter().enumerate().map(|(i, k)| (*k, i as u32 * STEP)).collect();
        let count = order.out.len() as u32 * STEP;
        for k in order.pieces.keys().filter(|k| k.1 & AGAIN != 0) {
            if let Some(target) = number.get(&(k.0, k.1 & !AGAIN, 0)).copied() {
                number.insert(*k, target | AGAIN);
            }
        }
        let range = |unit: usize, (from, to): (u32, u32)| -> Result<(u32, u32), Refused> {
            let all: Vec<u32> = order.out.iter().filter(|k| k.0 == unit && k.2 != ENTRY && (from..to).contains(&k.1)).map(|k| number[k]).collect();
            let (Some(first), Some(last)) = (all.iter().min(), all.iter().max()) else { return Ok((0, 0)) };
            // Those between them must be in the range too, or in one inside it.
            let inside = order.out.iter().filter(|k| (*first..=*last).contains(&number[*k]) && k.0 == unit && k.2 != ENTRY).count();
            if inside != all.len() { Err("the places of the `finally` are not clear") } else { Ok((*first, last + STEP)) }
        };
        let mut out = Vec::new();
        for (unit, c) in clauses {
            let (body, handler) = (range(unit, c.body)?, range(unit, c.handler)?);
            if body == (0, 0) || handler == (0, 0) {
                return Err("a protected part without code");
            }
            let kind = match c.kind {
                Protection::Filter(f, _) => Protection::Filter(*number.get(&(unit, f, 0)).ok_or("a filter without code")?, handler.0),
                kind => kind,
            };
            out.push(Clause { kind, body, handler });
        }
        for (body, handler) in &order.ranges {
            let place = |i: usize| i as u32 * STEP;
            out.push(Clause { kind: Protection::Finally, body: (place(body.0), place(body.1)), handler: (place(handler.0), place(handler.1)) });
            self.lifted.starts.insert(place(handler.0));
        }
        debug_assert!(count < AGAIN);
        self.lifted.starts.extend(starts.iter().filter_map(|k| number.get(k)));
        self.lifted.caught = caught.iter().filter_map(|(k, v)| Some((*number.get(k)?, *v))).collect();
        let last: BTreeSet<Key> = order.pieces.keys().filter(|k| !order.pieces.contains_key(&(k.0, k.1, k.2.wrapping_add(1)))).copied().collect();
        for (key, mut b) in order.pieces {
            let Some(at) = number.get(&key) else { continue };
            let place = |to: Key| number.get(&order_entry(&order.states, &order.around, key, to)).copied();
            if key.2 == ENTRY {
                let to = order.entries.iter().find(|(s, _)| entry(**s) == key).and_then(|(_, to)| number.get(to));
                b.end = End::Goto(*to.ok_or("a `try` without code")?);
            } else if !last.contains(&key) {
                b.end = End::Goto(place((key.0, key.1, key.2 + 1)).ok_or("a jump leads out of the code")?);
            } else {
                let to = |t: &mut u32| *t = place((key.0, *t, 0)).unwrap_or(*t);
                match &mut b.end {
                    End::Goto(t) => to(t),
                    End::Test(_, t, f) => {
                        to(t);
                        to(f);
                    }
                    End::Switch(_, all, other) => {
                        all.iter_mut().for_each(to);
                        to(other);
                    }
                    _ => {}
                }
            }
            b.stmts.retain(|e| self.finally_of(e).is_none());
            self.lifted.blocks.insert(*at, b);
        }
        self.body.clauses = out;
        self.leave_at_once();
        Ok(())
    }

    /// A block that only leads to the end stops the method itself, also from
    /// inside a `try`.
    fn leave_at_once(&mut self) {
        let is_slot = |v: VarId| self.h.vars[v].origin == Origin::Slot;
        let only_carries = |e: &Expr| filled(e).is_some_and(|(v, value)| is_slot(v) && matches!(value.kind, Kind::Var(_)));
        let empty = |b: &Block| b.stmts.iter().all(|e| self.sets_state(e).is_some() || only_carries(e));
        let blocks = &self.lifted.blocks;
        let ends = |mut at: u32| {
            for _ in 0..blocks.len() {
                match blocks.get(&at) {
                    Some(b) if empty(b) => match b.end {
                        End::Goto(t) => at = t,
                        End::Return(None, at) => return Some(at),
                        _ => return None,
                    },
                    _ => return None,
                }
            }
            None
        };
        let last: Vec<(u32, u32)> = blocks.iter().filter(|(_, b)| matches!(b.end, End::Goto(_))).filter_map(|(at, _)| Some((*at, ends(*at)?))).collect();
        for (at, place) in last {
            self.lifted.blocks.get_mut(&at).unwrap().end = End::Return(None, place);
        }
    }

    // `await`.

    /// Returns the type of what the method gives in the end.
    fn awaits(&mut self) -> Result<Type, Refused> {
        let fails = |e: &Expr| called(e).is_some_and(|(name, object)| name == "SetException" && self.is_field(object, &BUILDER));
        let outer = self.body.clauses.iter().position(|c| matches!(c.kind, Protection::Catch(_)) && self.lifted.blocks.get(&c.handler.0).is_some_and(|b| b.stmts.iter().any(fails)));
        self.drop_clause(outer.ok_or("a method that waits in an unusual way")?);
        let places: Vec<u32> = self.lifted.blocks.keys().copied().collect();
        let mut waited = Vec::new();
        for at in places {
            if let Some(w) = self.await_at(at) {
                waited.push(w);
            }
        }
        self.straighten(NOT_STARTED);
        self.shorten(&waited);
        let mut result = Type::Void;
        for b in self.lifted.blocks.values_mut() {
            let ends = |e: &Expr| matches!(&e.kind, Kind::Call(c) if c.method.name == "SetResult" && c.object.as_ref().is_some_and(|o| {
                matches!(&target(&self.defs, o).kind, Kind::Field(Some(_), f) if BUILDER.contains(&f.name.as_str()) && machine(self.h.a, &f.owner) == Some(self.index))
            }));
            let Some(i) = b.stmts.iter().position(ends) else { continue };
            let Kind::Call(mut c) = std::mem::replace(&mut b.stmts[i].kind, Kind::Null) else { unreachable!() };
            let at = b.stmts[i].at;
            b.stmts.truncate(i);
            let value = c.args.pop();
            if value.is_some() {
                result = c.method.owner.generic_args().last().cloned().unwrap_or(Type::Object);
            }
            b.end = End::Return(value, at);
        }
        remove_unreachable(&mut self.lifted);
        Ok(result)
    }

    /// Rewrites one `await`, from the block that looks whether the result is
    /// already there. Gives the block, and the variable with what it waits for.
    fn await_at(&mut self, at: u32) -> Option<(u32, VarId)> {
        let b = &self.lifted.blocks[&at];
        let End::Test(c, yes, no) = &b.end else { return None };
        let (c, there) = match &c.kind {
            Kind::Not(c) => (&**c, *no),
            _ => (c, *yes),
        };
        // `dynamic` values answer with something that becomes a boolean.
        let c = if let Kind::Truth(c) = &c.kind { c } else { c };
        let test = answered(&self.defs, c);
        let awaiter = called(test).filter(|(name, _)| matches!(*name, "IsCompleted" | "get_IsCompleted")).and_then(|(_, o)| waiter(&self.defs, o))?;
        // `awaiter = task.GetAwaiter()`, through another variable.
        let kept = b.stmts.iter().rposition(|e| filled(e).is_some_and(|f| f.0 == awaiter))?;
        let (_, value) = filled(&b.stmts[kept])?;
        let call = known(&self.defs, value).clone();
        let (_, task) = called(&call).filter(|(name, _)| *name == "GetAwaiter")?;
        let task = match &task.kind {
            Kind::Address(place) => (**place).clone(),
            Kind::Deref(_) => target(&self.defs, task).clone(),
            _ => task.clone(),
        };
        let made = b.stmts.iter().position(|e| filled(e).is_some_and(|f| *f.1 == call))?;
        let answers: Vec<usize> = b.stmts.iter().enumerate().skip(kept).filter(|(_, e)| filled(e).is_some_and(|f| answered(&self.defs, f.1) == test || test.ty.is_dynamic() && f.1.kind == Kind::Var(awaiter))).map(|(i, _)| i).collect();
        // The result is read just after.
        let mut target = there;
        for _ in 0..50 {
            match self.lifted.blocks.get(&target).filter(|b| b.stmts.is_empty()).map(|b| &b.end) {
                Some(End::Goto(t)) => target = *t,
                _ => break,
            }
        }
        let w = self.h.vars.len();
        let mut found = false;
        for e in &mut self.lifted.blocks.get_mut(&target)?.stmts {
            let _ = each(e, &mut |e| {
                if !found && called(e).is_some_and(|(name, o)| name == "GetResult" && waiter(&self.defs, o) == Some(awaiter)) {
                    found = true;
                    e.kind = Kind::Await(Expr::new(Kind::Var(w), task.ty.clone(), e.at).boxed());
                }
                Ok(())
            });
            if found {
                break;
            }
        }
        if !found {
            return None;
        }
        self.h.vars.push(Var { origin: Origin::Slot, ty: task.ty.clone(), shared: false, pinned: false, captured: false, temporary: false, name: None, names: Vec::new() });
        self.own.insert(w);
        let b = self.lifted.blocks.get_mut(&at)?;
        let place = b.stmts[made].at;
        let new = Expr::new(Kind::Assign(Expr::new(Kind::Var(w), task.ty.clone(), place).boxed(), task.clone().boxed()), task.ty, place);
        b.stmts[made] = new;
        let mut n = 0;
        b.stmts.retain(|_| {
            n += 1;
            n - 1 == made || n - 1 != kept && !answers.contains(&(n - 1))
        });
        b.end = End::Goto(there);
        Some((at, w))
    }

    /// Structures are first in a variable, to call their methods. When it is
    /// only there for that, it goes.
    fn shorten(&mut self, waited: &[(u32, VarId)]) {
        let mut reads: HashMap<VarId, usize> = HashMap::new();
        let mut plain: HashMap<VarId, usize> = HashMap::new();
        for e in self.lifted.blocks.values().flat_map(|b| b.stmts.iter().chain(b.end.expr())) {
            e.walk(&mut |inner| {
                let written = matches!(&e.kind, Kind::Assign(place, _) if std::ptr::eq(&**place, inner));
                if let (Kind::Var(v), false) = (&inner.kind, written) {
                    *reads.entry(*v).or_default() += 1;
                }
            });
            if let Some((w, Expr { kind: Kind::Var(v), .. })) = filled(e) {
                if waited.iter().any(|x| x.1 == w) {
                    *plain.entry(*v).or_default() += 1;
                }
            }
        }
        for (at, w) in waited {
            let Some(b) = self.lifted.blocks.get_mut(at) else { continue };
            let Some((i, v)) = b.stmts.iter().enumerate().find_map(|(i, e)| filled(e).filter(|f| f.0 == *w).and_then(|f| variable(f.1)).map(|v| (i, v))) else { continue };
            if !matches!(self.h.vars[v].origin, Origin::Local(_)) || reads.get(&v) != plain.get(&v) {
                continue;
            }
            if let Some(first) = b.stmts[..i].iter().rposition(|e| filled(e).is_some_and(|f| f.0 == v)) {
                b.stmts.remove(i);
                if let Kind::Assign(place, _) = &mut b.stmts[first].kind {
                    place.kind = Kind::Var(*w);
                }
            }
        }
    }

    // Both.

    /// Removes what only keeps the number.
    fn drop_states(&mut self) -> Result<(), Refused> {
        let all = self.lifted.blocks.values().flat_map(|b| &b.stmts);
        if all.filter_map(|e| self.sets_state(e)).any(|n| n.is_none_or(|n| n >= 0)) {
            return Err("a place where the method stops was not understood");
        }
        let mut blocks = std::mem::take(&mut self.lifted.blocks);
        for b in blocks.values_mut() {
            b.stmts.retain(|e| {
                let kept = filled(e).is_some_and(|(v, value)| self.states.contains(&v) || self.is_field(value, &STATE) || matches!(value.kind, Kind::Var(s) if self.states.contains(&s)));
                !kept && self.sets_state(e).is_none()
            });
        }
        self.lifted.blocks = blocks;
        // Addresses that nothing uses any more.
        let mut reads = BTreeSet::new();
        for e in self.lifted.blocks.values().flat_map(|b| b.stmts.iter().chain(b.end.expr())) {
            let whole = filled(e).map(|f| f.0);
            e.walk(&mut |e| if let Kind::Var(v) = e.kind { if Some(v) != whole { reads.insert(v); } });
        }
        let mut blocks = std::mem::take(&mut self.lifted.blocks);
        for b in blocks.values_mut() {
            b.stmts.retain(|e| filled(e).is_none_or(|(v, value)| reads.contains(&v) || self.field(target(&self.defs, value)).is_none()));
        }
        self.lifted.blocks = blocks;
        Ok(())
    }

    /// Turns the fields back into variables.
    fn fields(&mut self) -> Result<(), Refused> {
        let a = self.h.a;
        let mut blocks = std::mem::take(&mut self.lifted.blocks);
        for e in blocks.values_mut().flat_map(|b| b.stmts.iter_mut().chain(b.end.expr_mut())) {
            each(e, &mut |e| {
                let Kind::Field(Some(_), f) = &e.kind else { return Ok(()) };
                if machine(a, &f.owner) != Some(self.index) {
                    return Ok(());
                }
                let special = [STATE, CURRENT, BUILDER].concat().contains(&f.name.as_str()) || f.name.starts_with("<>u__") || f.name.starts_with("$A");
                if special {
                    return Err("a part of the machine is still used");
                }
                if is_this(&f.name) && closure_of(a, &f.ty).is_none() {
                    let this = self.h.this.ok_or("a lambda has an object that its method does not have")?;
                    let ty = self.h.vars[this].ty.clone();
                    let var = Expr::new(Kind::Var(this), ty.clone(), e.at);
                    // A structure keeps a copy of itself.
                    *e = if let Type::Ref(inner) = ty { Expr::new(Kind::Deref(var.boxed()), *inner, e.at) } else { var };
                    return Ok(());
                }
                let own = f.own.ok_or("a field of a library")?;
                let v = match self.h.fields.get(&own) {
                    Some(v) => *v,
                    None => {
                        self.h.vars.push(Var { origin: Origin::Local(own), ty: f.ty.clone(), shared: false, pinned: false, captured: false, temporary: false, name: source_name(&f.name), names: Vec::new() });
                        self.h.fields.insert(own, self.h.vars.len() - 1);
                        self.own.insert(self.h.vars.len() - 1);
                        self.h.vars.len() - 1
                    }
                };
                *e = Expr::new(Kind::Var(v), self.h.vars[v].ty.clone(), e.at);
                Ok(())
            })?;
        }
        self.lifted.blocks = blocks;
        Ok(())
    }

    fn clean_up(&mut self) {
        // The object is often in a local variable.
        self.defs = values(&self.lifted);
        // Structures are cleared through their address.
        for e in self.lifted.blocks.values_mut().flat_map(|b| &mut b.stmts) {
            let Kind::Assign(place, value) = &mut e.kind else { continue };
            let Kind::Deref(inner) = &place.kind else { continue };
            if value.kind == Kind::Default {
                if let Kind::Address(whole) | Kind::Given(whole) = &known(&self.defs, inner).kind {
                    if let Kind::Var(_) = whole.kind {
                        *place = whole.clone();
                    }
                }
            }
        }
        if let Some(this) = self.h.this {
            let same: BTreeSet<VarId> = self.defs.iter().filter(|(v, value)| matches!(self.h.vars[**v].origin, Origin::Local(_)) && known(&self.defs, value).kind == Kind::Var(this)).map(|(v, _)| *v).collect();
            for b in self.lifted.blocks.values_mut() {
                b.stmts.retain(|e| filled(e).is_none_or(|(v, _)| !same.contains(&v)));
                b.stmts.iter_mut().chain(b.end.expr_mut()).for_each(|e| move_vars(e, &|v| if same.contains(&v) { this } else { v }));
            }
        }
        // The compiler keeps some values in fields only because the code stops.
        let a = self.h.a;
        for (f, v) in &self.h.fields {
            let name = &a.fields[*f].name;
            if name.starts_with("<>7__wrap") || name.starts_with("<>s__") {
                self.h.vars[*v].temporary = true;
            }
        }
        let mut shared = BTreeSet::new();
        for e in self.lifted.blocks.values().flat_map(|b| b.stmts.iter().chain(b.end.expr())) {
            e.walk(&mut |e| {
                if let Kind::Address(place) | Kind::Given(place) = &e.kind {
                    shared.extend(variable(place));
                }
            });
        }
        for v in &self.own {
            self.h.vars[*v].shared = shared.contains(v) || self.h.vars[*v].captured;
        }
        // Fields are cleared after their last use, to free the memory.
        let places: Vec<u32> = self.lifted.blocks.keys().copied().collect();
        for at in places {
            let mut i = 0;
            while i < self.lifted.blocks[&at].stmts.len() {
                let clears = filled(&self.lifted.blocks[&at].stmts[i]).filter(|(v, value)| self.own.contains(v) && !self.h.vars[*v].captured && matches!(self.h.vars[*v].origin, Origin::Local(_)) && matches!(value.kind, Kind::Null | Kind::Default | Kind::Int(0)));
                if clears.is_some_and(|(v, _)| !self.is_read_after(at, i + 1, v)) {
                    self.lifted.blocks.get_mut(&at).unwrap().stmts.remove(i);
                } else {
                    i += 1;
                }
            }
        }
    }

    /// Whether something can still read a variable from a place.
    fn is_read_after(&self, at: u32, from: usize, v: VarId) -> bool {
        let mut seen = BTreeSet::new();
        let mut waiting = vec![(at, from)];
        while let Some((at, from)) = waiting.pop() {
            let b = &self.lifted.blocks[&at];
            let mut stopped = false;
            for e in b.stmts[from..].iter().chain(b.end.expr()) {
                let whole = filled(e).filter(|f| f.0 == v);
                let mut reads = false;
                whole.map_or(e, |f| f.1).walk(&mut |e| reads |= e.kind == Kind::Var(v));
                if reads {
                    return true;
                }
                if whole.is_some() {
                    stopped = true;
                    break;
                }
            }
            let place = at & !AGAIN;
            let answers = self.body.clauses.iter().filter(|c| (c.body.0..c.body.1).contains(&place)).flat_map(|c| [Some(c.handler.0), if let Protection::Filter(f, _) = c.kind { Some(f) } else { None }]).flatten();
            let next: Vec<u32> = if stopped { answers.collect() } else { b.end.exits().into_iter().chain(answers).collect() };
            waiting.extend(next.into_iter().filter(|t| self.lifted.blocks.contains_key(t) && seen.insert(*t)).map(|t| (t, 0)));
        }
        false
    }
}

/// Moves the places of the instructions.
fn moved(e: &mut Expr, by: u32) {
    e.at = e.at.saturating_add(by);
    if let Kind::Assign(place, _) | Kind::Compound { target: place, .. } | Kind::Step { target: place, .. } = &mut e.kind {
        place.at = place.at.saturating_add(by);
    }
    e.parts_mut().into_iter().for_each(|p| moved(p, by));
}

/// The part of a piece that is only there to enter a `try`.
const ENTRY: u32 = u32::MAX;

/// The `try` around a number, from the outermost one.
fn chain(around: &BTreeMap<i64, i64>, mut state: i64) -> Vec<i64> {
    let mut out = Vec::new();
    while let Some(parent) = around.get(&state) {
        if out.contains(&state) {
            break;
        }
        out.push(state);
        state = *parent;
    }
    out.reverse();
    out
}

/// The piece where a jump leads, seen from another one: the entry of the `try`
/// when it comes from outside.
fn order_entry(states: &BTreeMap<Key, i64>, around: &BTreeMap<i64, i64>, from: Key, to: Key) -> Key {
    let of = |k: &Key| states.get(k).map(|s| chain(around, *s)).unwrap_or_default();
    let (mut from, to_chain) = (of(&from), of(&to));
    from.truncate(from.iter().zip(&to_chain).take_while(|(a, b)| a == b).count());
    match to_chain.get(from.len()) {
        Some(state) => entry(*state),
        None => to,
    }
}

fn entry(state: i64) -> Key {
    (0, state.unsigned_abs() as u32, ENTRY)
}

/// Puts the pieces of each `try` next to each other.
struct Order {
    pieces: BTreeMap<Key, Block>,
    states: BTreeMap<Key, i64>,
    /// The number outside of each `try`.
    around: BTreeMap<i64, i64>,
    /// The method of each `finally`.
    units: BTreeMap<i64, usize>,
    out: Vec<Key>,
    /// Places in `out` of what each `try` protects, and of its `finally`.
    ranges: Vec<((usize, usize), (usize, usize))>,
    /// Where the entry of each `try` leads.
    entries: BTreeMap<i64, Key>,
}

impl Order {
    fn chain(&self, key: &Key) -> Vec<i64> {
        self.states.get(key).map(|s| chain(&self.around, *s)).unwrap_or_default()
    }

    /// Adds a piece at the entry of each `try`. Only one place leads inside.
    fn enter(&mut self) -> Result<(), Refused> {
        let mut starts: BTreeMap<i64, Key> = BTreeMap::new();
        for (key, b) in self.pieces.iter().filter(|(k, _)| k.0 == 0 && self.states.contains_key(k)) {
            let from = self.chain(key);
            let next = (key.0, key.1, key.2 + 1);
            let exits = if self.pieces.contains_key(&next) { vec![next] } else { b.end.exits().into_iter().map(|t| (0, t, 0)).collect() };
            for to in exits {
                for state in self.chain(&to).into_iter().filter(|s| !from.contains(s)) {
                    if starts.insert(state, to).is_some_and(|before| before != to) {
                        return Err("the places of the `finally` are not clear");
                    }
                }
            }
        }
        for (state, start) in starts {
            let to = order_entry(&BTreeMap::from([(entry(state), state), (start, self.states[&start])]), &self.around, entry(state), start);
            self.pieces.insert(entry(state), Block { stmts: Vec::new(), end: End::Nowhere });
            self.states.insert(entry(state), state);
            self.entries.insert(state, to);
        }
        Ok(())
    }

    fn place(&mut self, keys: &[Key], inside: &[i64]) -> Result<(), Refused> {
        let mut done: BTreeSet<i64> = BTreeSet::new();
        for key in keys.iter().filter(|k| self.states.contains_key(k)).copied().collect::<Vec<_>>() {
            let chain = self.chain(&key);
            let Some(state) = chain.get(inside.len()).copied() else {
                self.out.push(key);
                continue;
            };
            if !done.insert(state) {
                continue;
            }
            let all: Vec<Key> = keys.iter().filter(|k| k.2 != ENTRY && self.chain(k).get(inside.len()) == Some(&state)).copied().collect();
            let from = self.out.len();
            self.out.push(entry(state));
            self.place(&all, &chain[..=inside.len()])?;
            let to = self.out.len();
            let unit = *self.units.get(&state).ok_or("a `finally` without code")?;
            self.out.extend(self.pieces.keys().filter(|k| k.0 == unit && k.1 & AGAIN == 0));
            self.ranges.push(((from, to), (to, self.out.len())));
        }
        Ok(())
    }
}
