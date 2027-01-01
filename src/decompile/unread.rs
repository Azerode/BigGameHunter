//! Parameters and results that nothing reads. A function that leaves a register
//! alone seems to receive what is in it and to return it, and functions that
//! call each other can each seem to read what the others only pass on.

use super::ir::*;
use super::signature::{Param, Place, Returns};
use super::{Context, Facts};
use crate::image::Abi;
use std::collections::{BTreeMap, BTreeSet};

/// A parameter of a function, or its result.
type Value = (u64, Place);

/// The place that stands for a floating point result.
const RESULT: Place = Place::Result(VECTOR);

/// What a function does with its parameters and with the results that it gets.
#[derive(Debug, Clone, Default)]
pub struct Flow {
    /// Values that its code reads.
    read: BTreeSet<Value>,
    /// Those that it only gives to others, and what they become there.
    given: BTreeMap<Value, BTreeSet<Value>>,
}

/// A value without any computation.
enum Source {
    Var(VarId),
    /// The result of a call.
    Result(u64),
}

fn source(e: &Expr) -> Option<Source> {
    match e {
        Expr::Var(v) => Some(Source::Var(*v)),
        Expr::Call(c) if c.float => target(c).map(Source::Result),
        Expr::Cast(Cast::Trunc | Cast::Zext | Cast::BitsToFloat | Cast::FloatToBits, _, _, x) => source(x),
        _ => None,
    }
}

fn target(c: &Call) -> Option<u64> {
    if let Callee::Address(a) = c.callee { Some(a) } else { None }
}

/// Where the value of a variable or of a call goes.
#[derive(Default)]
struct Goes {
    read: bool,
    values: BTreeSet<Value>,
    /// Variables that take it.
    vars: BTreeSet<VarId>,
}

struct Uses<'a, 'b> {
    cx: &'a Context<'b>,
    vars: BTreeMap<VarId, Goes>,
    results: BTreeMap<u64, Goes>,
}

impl Uses<'_, '_> {
    fn goes(&mut self, from: Source) -> &mut Goes {
        match from {
            Source::Var(v) => self.vars.entry(v).or_default(),
            Source::Result(a) => self.results.entry(a).or_default(),
        }
    }

    /// The arguments of the calls inside a value that has been followed.
    fn inside(&mut self, e: &Expr) {
        match e {
            Expr::Call(c) => self.call(c),
            e => e.children().into_iter().for_each(|x| self.inside(x)),
        }
    }

    fn call(&mut self, c: &Call) {
        // Nothing may use the result: that also tells something.
        if let Some(t) = target(c).filter(|_| c.float) {
            self.results.entry(t).or_default();
        }
        for (i, a) in c.args.iter().enumerate() {
            let place = target(c).and_then(|t| Some((t, self.cx.signatures.get(&t)?.params.get(i)?.place)));
            match (place, source(a)) {
                (Some(place), Some(from)) => {
                    self.goes(from).values.insert(place);
                    self.inside(a);
                }
                _ => self.look(a),
            }
        }
        if let Callee::Pointer(p) = &c.callee {
            self.look(p);
        }
    }

    /// An expression that needs its values.
    fn look(&mut self, e: &Expr) {
        match (source(e), e) {
            (Some(from), _) => {
                self.goes(from).read = true;
                self.inside(e);
            }
            (None, Expr::Call(c)) => self.call(c),
            (None, _) => e.children().into_iter().for_each(|x| self.look(x)),
        }
    }

    fn becomes(&mut self, v: VarId, e: &Expr) {
        match source(e) {
            Some(from) => {
                self.goes(from).vars.insert(v);
                self.inside(e);
            }
            None => self.look(e),
        }
    }

    /// What a value becomes outside of the function, when its code does not read it.
    fn end(&self, from: &Goes) -> Option<BTreeSet<Value>> {
        let mut to = BTreeSet::new();
        let mut seen: BTreeSet<VarId> = BTreeSet::new();
        let mut work = vec![from];
        while let Some(g) = work.pop() {
            if g.read {
                return None;
            }
            to.extend(g.values.iter().copied());
            work.extend(g.vars.iter().filter(|v| seen.insert(**v)).filter_map(|v| self.vars.get(v)));
        }
        Some(to)
    }
}

/// Follows the parameters of a function and the results of those that it calls.
/// `vars` has the variable of each parameter.
pub(super) fn follow(cx: &Context, func: &Func, params: &[Param], vars: &[Option<VarId>], returns: Option<Returns>) -> Flow {
    let mut uses = Uses { cx, vars: BTreeMap::new(), results: BTreeMap::new() };
    for b in &func.blocks {
        b.phis.iter().for_each(|p| p.args.iter().for_each(|a| uses.becomes(p.var, &a.1)));
        for s in &b.stmts {
            match s {
                Stmt::Assign(v, e, _) => uses.becomes(*v, e),
                Stmt::Eval(e @ Expr::Call(_), _) => uses.inside(e),
                s => s.exprs().into_iter().for_each(|e| uses.look(e)),
            }
        }
        for (i, e) in b.term.exprs().into_iter().enumerate() {
            let result = i == 0 && matches!(b.term, Term::Return(_)) && matches!(returns, Some(Returns::Float(_)));
            match source(e).filter(|_| result) {
                Some(from) => {
                    uses.goes(from).values.insert((func.addr, RESULT));
                    uses.inside(e);
                }
                None => uses.look(e),
            }
        }
    }
    let mut out = Flow::default();
    let mut put = |value: Value, to: Option<BTreeSet<Value>>| match to {
        Some(to) => _ = out.given.insert(value, to),
        None => _ = out.read.insert(value),
    };
    let nothing = Goes::default();
    for (p, v) in params.iter().zip(vars) {
        let goes = v.and_then(|v| uses.vars.get(&v)).unwrap_or(&nothing);
        put((func.addr, p.place), uses.end(goes));
    }
    uses.results.iter().for_each(|(a, goes)| put((*a, RESULT), uses.end(goes)));
    out
}

/// The values that nothing reads, in the functions that `may_lose` tells.
/// `returns` has the results of the functions as their code now tells them.
fn unread(cx: &Context, facts: &BTreeMap<u64, Facts>, returns: &BTreeMap<u64, Returns>, may_lose: impl Fn(u64) -> bool) -> BTreeSet<Value> {
    // Starts with all that is only passed on, and takes out what someone reads.
    let mut to: BTreeMap<Value, BTreeSet<Value>> = BTreeMap::new();
    for (value, given) in facts.values().flat_map(|f| &f.flow.given).filter(|(v, _)| may_lose(v.0)) {
        to.entry(*value).or_default().extend(given);
    }
    facts.values().flat_map(|f| &f.flow.read).for_each(|v| _ = to.remove(v));
    // A number that the function computes is a result, even when it is ignored.
    to.retain(|v, _| v.1 != RESULT || facts.get(&v.0).is_some_and(|f| !f.float_result.computed));
    // Nor is there anyone to read a result that the function does not have.
    let read: BTreeSet<&Value> = facts.values().flat_map(|f| &f.flow.read).collect();
    let no_result = |v: &Value| v.1 == RESULT && may_lose(v.0) && !read.contains(v) && !matches!(returns.get(&v.0), Some(Returns::Float(_)));
    let missing: BTreeSet<Value> = to.values().flatten().filter(|v| !to.contains_key(v) && no_result(v)).copied().collect();
    loop {
        let before = to.len();
        let kept: BTreeSet<Value> = to.keys().copied().collect();
        // Reading it again can show that a function takes less than it seemed.
        let takes = |&(callee, place): &Value| cx.signatures.get(&callee).is_none_or(|s| s.params.iter().any(|p| p.place == place));
        let is_unread = |v: &Value| kept.contains(v) || missing.contains(v) || v.1 != RESULT && may_lose(v.0) && !takes(v);
        to.retain(|_, given| given.iter().all(is_unread));
        if to.len() == before {
            return kept;
        }
    }
}

/// Removes the last parameters of functions when nothing reads them: those in
/// the middle keep the place of the others. Gives the functions whose floating
/// point result is only what they left in the register.
pub(super) fn drop_unread(cx: &mut Context, facts: &BTreeMap<u64, Facts>, returns: &BTreeMap<u64, Returns>) -> BTreeSet<u64> {
    let abi = cx.program.image.abi;
    // On x86 parameters are on the stack, and the x87 unit tells the results.
    if abi == Abi::X86 || abi.own().is_some() {
        return BTreeSet::new();
    }
    let own = |a: &u64| cx.signatures.get(a).is_some_and(|s| s.prototype.is_none()) && cx.told(*a).is_none();
    let candidates: BTreeSet<u64> = facts.keys().copied().filter(own).collect();
    let unread = unread(cx, facts, returns, |a| candidates.contains(&a));
    for a in candidates {
        let Some(s) = cx.signatures.get_mut(&a) else { continue };
        // The place of the last one tells where the others start.
        if s.variadic {
            continue;
        }
        drop_last(&mut s.params, abi, |p| unread.contains(&(a, p.place)));
    }
    unread.into_iter().filter(|v| v.1 == RESULT).map(|v| v.0).collect()
}

fn drop_last(params: &mut Vec<Param>, abi: Abi, unread: impl Fn(&Param) -> bool) {
    while params.last().is_some_and(&unread) {
        params.pop();
    }
    // Numbers and addresses have their own registers, except on Windows.
    if abi == Abi::Win64 {
        return;
    }
    for float in [false, true] {
        // The stack only has what the registers of its kind had no place for.
        if params.iter().any(|p| matches!(p.place, Place::Stack(_)) && p.float == float) {
            continue;
        }
        while let Some(i) = params.iter().rposition(|p| p.float == float).filter(|i| unread(&params[*i])) {
            params.remove(i);
        }
    }
}
