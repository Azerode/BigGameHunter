//! Values that go together: `(int min, int max) = limits();`. The compiler
//! gives them numbers and takes them apart one by one. Declarations tell their
//! names, which follow the values here from one variable to the next.

use super::late::{each_block, each_expr};
use super::print::is_tuple;
use crate::dotnet::signature::Type;
use crate::dotnet::tree::*;
use crate::dotnet::{Assembly, MethodRef};
use std::collections::{BTreeMap, HashMap};

/// Several places that receive the parts of a value.
pub const PARTS: &str = "parts";

/// How far names go from one variable to another.
const ROUNDS: usize = 8;

pub fn restore(a: &Assembly, code: &mut Vec<Stmt>, vars: &mut [Var]) {
    let mut any = vars.iter().any(|v| v.ty.is_named());
    let mut apart = false;
    each_expr(code, &mut |e| {
        any |= e.ty.is_named() || matches!(&e.kind, Kind::Call(c) if c.method.signature.returns.is_named()) || matches!(&e.kind, Kind::Field(_, f) if f.ty.is_named());
        apart |= matches!(&e.kind, Kind::Field(_, f) if is_tuple(a, &f.owner)) || matches!(&e.kind, Kind::Call(c) if c.method.name == "Deconstruct");
    });
    if any {
        for _ in 0..ROUNDS {
            if !name(a, code, vars) {
                break;
            }
        }
    }
    swaps(code, vars);
    if apart {
        take_apart(a, code, vars);
        without_copies(code, vars);
    }
}

fn is_own(vars: &[Var], v: VarId) -> bool {
    matches!(vars[v].origin, Origin::Local(_) | Origin::Slot)
}

/// Gives the names of the values to the types of the expressions, then to those
/// of the variables. Whether a variable learned something.
fn name(a: &Assembly, code: &mut [Stmt], vars: &mut [Var]) -> bool {
    let mut changed = false;
    let vars = std::cell::RefCell::new(vars);
    let teach = |v: VarId, ty: &Type| is_own(&vars.borrow(), v) && vars.borrow_mut()[v].ty.learn(ty);
    each_expr(code, &mut |e| {
        if let Kind::Call(c) = &mut e.kind {
            learn_args(a, &mut c.method, &mut c.args);
        }
        let found = if let Kind::Var(v) = e.kind { Some(vars.borrow()[v].ty.clone()) } else { known(a, e) };
        if let Some(t) = found {
            e.ty.learn(&t);
        }
        match &mut e.kind {
            Kind::Assign(place, value) => {
                if let Kind::Var(v) = place.kind {
                    changed |= teach(v, &value.ty);
                }
            }
            Kind::Call(c) => {
                let params = c.method.used().params;
                for (p, arg) in params.iter().zip(&c.args) {
                    if let (Kind::Given(place) | Kind::Address(place), Some(t)) = (&arg.kind, p.target()) {
                        if let Kind::Var(v) = place.kind {
                            changed |= teach(v, t);
                        }
                    }
                }
            }
            Kind::Lambda(l) => {
                let m = &a.methods[l.method];
                for (v, t) in l.params.iter().zip(&m.signature.params) {
                    changed |= vars.borrow_mut()[*v].ty.learn(t);
                }
                let returns = &m.signature.returns;
                for s in &mut l.body {
                    if let Stmt::Return(Some(e), _) = s {
                        e.ty.learn(returns);
                    }
                }
            }
            _ => {}
        }
    });
    fn lists(code: &[Stmt], teach: &dyn Fn(VarId, &Type) -> bool) -> bool {
        let mut changed = false;
        code.iter().for_each(|s| {
            s.walk(&mut |s| match s {
                Stmt::Foreach(v, e, _) => match &e.ty {
                    Type::Array(t, _) => changed |= teach(*v, t),
                    // What a list contains is one of its parameters, or all of them.
                    Type::Named(_, args) => {
                        for t in args.iter() {
                            changed |= teach(*v, t);
                        }
                        if let [key, value] = &args[..] {
                            changed |= teach(*v, key) | teach(*v, value);
                        }
                    }
                    _ => {}
                },
                Stmt::Local(l) => changed |= lists(&l.body, teach),
                _ => {}
            });
        });
        lambdas(code, &mut |l| changed |= lists(&l.body, teach));
        changed
    }
    changed | lists(code, &teach)
}

/// The type of an expression, as what it contains tells it.
fn known(a: &Assembly, e: &Expr) -> Option<Type> {
    // The object can tell more than the call.
    let owner = |object: Option<&Expr>, owner: &Type| {
        let mut owner = owner.clone();
        if let Some(o) = object {
            owner.learn(o.ty.target().unwrap_or(&o.ty));
        }
        owner
    };
    Some(match &e.kind {
        Kind::Field(object, f) => {
            let owner = owner(object.as_deref(), &f.owner);
            match f.own {
                Some(i) => a.fields[i].ty.with(owner.generic_args(), &[]),
                None if is_tuple(a, &owner) => owner.generic_args().get(f.name.strip_prefix("Item")?.parse::<usize>().ok()?.checked_sub(1)?)?.clone(),
                None => return None,
            }
        }
        Kind::Call(c) => c.method.signature.returns.with(owner(c.object.as_ref(), &c.method.owner).generic_args(), &c.method.args),
        Kind::Property(p) => {
            let owner = owner(p.object.as_ref(), &p.method.owner);
            let declared = p.method.own.and_then(|m| a.types[a.methods[m].owner].properties.iter().find(|q| q.getter == Some(m))).map(|q| &q.signature.returns);
            declared.unwrap_or(&p.method.signature.returns).with(owner.generic_args(), &p.method.args)
        }
        Kind::Await(task) => match &task.ty {
            Type::Named(_, args) if args.len() == 1 => args[0].clone(),
            _ => return None,
        },
        Kind::Element(list, _) => if let Type::Array(t, _) = &list.ty { (**t).clone() } else { return None },
        Kind::Deref(p) => p.ty.target()?.clone(),
        Kind::Address(p) | Kind::Given(p) => match e.ty {
            Type::Ref(_) => Type::Ref(Box::new(p.ty.clone())),
            _ => return None,
        },
        Kind::Choose(three) => {
            let mut ty = three[1].ty.clone();
            ty.learn(&three[2].ty);
            ty
        }
        Kind::OrElse(first, second) => {
            let mut ty = first.ty.clone();
            ty.learn(&second.ty);
            ty
        }
        _ => return None,
    })
}

/// The types of a generic method, with the names that its arguments have.
fn learn_args(a: &Assembly, m: &mut MethodRef, args: &mut [Expr]) {
    fn join(open: &Type, actual: &Type, out: &mut [Type]) {
        match (open, actual) {
            (Type::MethodVar(n), t) => {
                if let Some(o) = out.get_mut(*n as usize) {
                    o.learn(t);
                }
            }
            (Type::Ref(a), Type::Ref(b)) | (Type::Array(a, _), Type::Array(b, _)) => join(a, b, out),
            // `IEnumerable<T>` and `List<T>` have the same parameter.
            (Type::Named(_, a), Type::Named(_, b)) if a.len() == b.len() => a.iter().zip(b.iter()).for_each(|(a, b)| join(a, b, out)),
            _ => {}
        }
    }
    if m.args.is_empty() {
        return;
    }
    let mut given = std::mem::take(&mut m.args);
    for (open, e) in m.signature.params.iter().zip(&*args) {
        join(open, &e.ty, &mut given);
        // A function gives the names of its result.
        if let (Kind::Lambda(l), Type::Named(_, f)) = (&e.kind, open) {
            let takes = &a.methods[l.method].signature.params;
            f.iter().zip(takes).for_each(|(open, t)| join(open, t, &mut given));
            if let (Some(Type::MethodVar(n)), Some(Stmt::Return(Some(e), _))) = (f.last(), l.body.last()) {
                if let Some(o) = given.get_mut(*n as usize) {
                    o.learn(&e.ty);
                }
            }
        }
    }
    // The other way, for what is written there.
    for (open, e) in m.signature.params.iter().zip(args) {
        if let (Type::MethodVar(n), Kind::New(..)) = (open, &e.kind) {
            if let Some(t) = given.get(*n as usize) {
                e.ty.learn(t);
            }
        }
    }
    m.args = given;
}

/// How many times the code mentions each variable.
fn count(code: &mut [Stmt]) -> HashMap<VarId, usize> {
    let mut out = HashMap::new();
    each_expr(code, &mut |e| if let Kind::Var(v) = e.kind { *out.entry(v).or_insert(0) += 1; });
    out
}

fn assigned(s: &Stmt) -> Option<(&Expr, &Expr)> {
    match s {
        Stmt::Do(Expr { kind: Kind::Assign(place, value), .. }) => Some((place, value)),
        _ => None,
    }
}

fn filled(s: &Stmt) -> Option<(VarId, &Expr)> {
    assigned(s).and_then(|(place, value)| if let Kind::Var(v) = place.kind { Some((v, value)) } else { None })
}

/// Places whose own parts can be computed earlier.
fn is_still(e: &Expr) -> bool {
    match &e.kind {
        Kind::Var(_) | Kind::Field(None, _) | Kind::Int(_) => true,
        Kind::Field(Some(o), _) => is_still(o),
        Kind::Element(list, index) => is_still(list) && index.iter().all(is_still),
        Kind::Deref(e) | Kind::Address(e) => is_still(e),
        Kind::Binary { left, right, .. } => is_still(left) && is_still(right),
        _ => false,
    }
}

fn reads(e: &Expr, v: VarId) -> bool {
    let mut found = false;
    e.walk(&mut |e| found |= e.kind == Kind::Var(v));
    found
}

fn together(places: Vec<Expr>, value: Expr, at: u32) -> Stmt {
    let ty = value.ty.clone();
    let places = Expr::new(Kind::Helper(PARTS, places), ty.clone(), at);
    Stmt::Do(Expr::new(Kind::Assign(places.boxed(), value.boxed()), ty, at))
}

/// `t = value; x = t.Item1; y = t.Item2;` is `(x, y) = value;`.
fn take_apart(a: &Assembly, code: &mut Vec<Stmt>, vars: &mut [Var]) {
    let uses = count(code);
    each_block(code, &mut |b| {
        let mut i = 0;
        while i < b.len() {
            if let Some((n, places)) = parts_of(a, b, i, &uses, vars) {
                let args = b[i].exprs()[0].ty.generic_args().len().max(places.len());
                let mut all: Vec<Expr> = Vec::new();
                let names = if let Some((v, _)) = filled(&b[i]) { vars[v].ty.clone() } else { Type::Unknown };
                let mut places = places;
                for k in 0..args {
                    let part = names.generic_args().get(k).cloned().unwrap_or(Type::Unknown);
                    all.push(match places.remove(&k) {
                        Some(p) => {
                            if let (Kind::Var(v), Type::Named(_, args)) = (&p.kind, &names) {
                                if vars[*v].name.is_none() {
                                    vars[*v].name = args.name(k).map(String::from);
                                }
                            }
                            // Declared there when nothing gives it a value before.
                            if let Kind::Var(_) = p.kind { let (ty, at) = (p.ty.clone(), p.at); Expr::new(Kind::Given(p.boxed()), ty, at) } else { p }
                        }
                        None => Expr::new(Kind::Fresh(None), part, 0),
                    });
                }
                let Stmt::Do(Expr { kind: Kind::Assign(_, value), at, .. }) = b.remove(i) else { unreachable!() };
                b.splice(i..i + n, [together(all, *value, at)]);
            }
            i += 1;
        }
    });
}

/// The statements after one that only give the parts of its variable to others:
/// how many there are, and the places by number.
fn parts_of(a: &Assembly, b: &[Stmt], i: usize, uses: &HashMap<VarId, usize>, vars: &[Var]) -> Option<(usize, BTreeMap<usize, Expr>)> {
    let (v, _) = filled(&b[i])?;
    if !is_tuple(a, &vars[v].ty) || !is_own(vars, v) || vars[v].captured {
        return None;
    }
    let mut places: BTreeMap<usize, Expr> = BTreeMap::new();
    for s in &b[i + 1..] {
        let Some((place, Expr { kind: Kind::Field(Some(o), f), .. })) = assigned(s) else { break };
        let whole = if let Kind::Address(o) = &o.kind { o } else { o };
        let Some(k) = f.name.strip_prefix("Item").and_then(|n| n.parse::<usize>().ok()).filter(|_| whole.kind == Kind::Var(v)) else { break };
        let before = places.values().any(|p| if let Kind::Var(w) = p.kind { reads(place, w) } else { false });
        if places.last_key_value().is_some_and(|l| *l.0 >= k - 1) || before || !is_still(place) || matches!(place.ty, Type::Ref(_)) {
            break;
        }
        places.insert(k - 1, place.clone());
    }
    // Something else needs the whole value.
    (places.len() > 1 && uses.get(&v) == Some(&(places.len() + 1))).then_some((places.len(), places))
}

/// A method that takes a value apart fills variables that the code copies at
/// once: those can receive the parts.
fn without_copies(code: &mut Vec<Stmt>, vars: &mut [Var]) {
    let uses = count(code);
    let given = |s: &Stmt| -> Vec<VarId> {
        let Some((_, places)) = (if let Stmt::Do(e) = s { apart(e) } else { None }) else { return Vec::new() };
        let var = |p: &Expr| if let Kind::Var(v) = p.kind { Some(v) } else { None };
        places.iter().filter_map(|p| if let Kind::Given(p) = &p.kind { var(p) } else { None }).collect()
    };
    // Those that nothing else uses.
    let mut alone: HashMap<VarId, usize> = HashMap::new();
    each_block(code, &mut |b| {
        for i in 0..b.len() {
            let all = given(&b[i]);
            for v in &all {
                *alone.entry(*v).or_insert(0) += 1;
            }
            for s in b[i + 1..].iter().take(all.len()) {
                match filled(s) {
                    Some((w, Expr { kind: Kind::Var(v), .. })) if all.contains(v) && !all.contains(&w) => *alone.entry(*v).or_insert(0) += 1,
                    _ => break,
                }
            }
        }
    });
    each_block(code, &mut |b| {
        let mut i = 0;
        while i < b.len() {
            for v in given(&b[i]) {
                if alone.get(&v) != uses.get(&v) || !is_own(vars, v) {
                    continue;
                }
                let Some(n) = (i + 1..b.len()).take_while(|n| filled(&b[*n]).is_some_and(|f| matches!(f.1.kind, Kind::Var(_)))).find(|n| filled(&b[*n]).is_some_and(|f| f.1.kind == Kind::Var(v))) else { continue };
                let Some((w, _)) = filled(&b[n]) else { continue };
                if vars[w].ty != vars[v].ty || !is_own(vars, w) {
                    continue;
                }
                b.remove(n);
                b[i].exprs_mut().into_iter().for_each(|e| {
                    fn put(e: &mut Expr, v: VarId, w: VarId) {
                        if let Kind::Given(p) = &mut e.kind {
                            if p.kind == Kind::Var(v) {
                                p.kind = Kind::Var(w);
                                return;
                            }
                        }
                        e.parts_mut().into_iter().for_each(|p| put(p, v, w));
                    }
                    put(e, v, w);
                });
            }
            i += 1;
        }
    });
}

/// The value that a statement takes apart, and the places of the parts.
pub fn apart(e: &Expr) -> Option<(&Expr, &[Expr])> {
    match &e.kind {
        Kind::Assign(place, value) => if let Kind::Helper(PARTS, all) = &place.kind { Some((value, all)) } else { None },
        Kind::Call(c) if c.method.name == "Deconstruct" && c.args.len() > 1 && c.method.args.is_empty() && c.args.iter().all(|p| matches!(p.kind, Kind::Given(_) | Kind::Fresh(_))) => Some((c.object.as_ref()?, &c.args)),
        _ => None,
    }
}

/// `x = b; y = a; a = x; b = y;` is `(a, b) = (b, a);`.
fn swaps(code: &mut Vec<Stmt>, vars: &[Var]) {
    let uses = count(code);
    let once = |v: VarId| uses.get(&v) == Some(&2) && is_own(vars, v) && !vars[v].captured && !vars[v].shared;
    each_block(code, &mut |b| {
        let mut i = 0;
        while i + 3 < b.len() {
            let temps: Vec<VarId> = b[i..].iter().map_while(|s| filled(s).filter(|f| once(f.0) && is_still(f.1) && !matches!(vars[f.0].ty, Type::Ref(_))).map(|f| f.0)).collect();
            // The last ones go in the places.
            let size = (2..=temps.len().min(7)).rev().find(|n| {
                b.len() >= i + 2 * n && (0..*n).all(|k| assigned(&b[i + n + k]).is_some_and(|(place, value)| value.kind == Kind::Var(temps[k]) && is_still(place) && !matches!(place.kind, Kind::Var(_))))
            });
            let Some(n) = size else {
                i += 1;
                continue;
            };
            let values: Vec<Expr> = b[i..i + n].iter().filter_map(|s| filled(s).map(|f| f.1.clone())).collect();
            let mut places: Vec<Expr> = b[i + n..i + 2 * n].iter().filter_map(|s| assigned(s).map(|f| f.0.clone())).collect();
            // The places can have been found before the values.
            let mut start = i;
            while start > 0 {
                let Some((v, value)) = filled(&b[start - 1]).filter(|(v, value)| once(*v) && is_still(value)) else { break };
                if !places.iter().any(|p| reads(p, v)) {
                    break;
                }
                places.iter_mut().for_each(|p| put_back(p, v, value));
                start -= 1;
            }
            let at = values[0].at;
            let mut whole = Expr::new(Kind::Helper(PARTS, values), Type::Unknown, at);
            whole.at = at;
            b.splice(start..i + 2 * n, [together(places, whole, at)]);
            i = start + 1;
        }
    });
}

/// Writes the value of a variable where it is read.
fn put_back(e: &mut Expr, v: VarId, value: &Expr) {
    if let Kind::Deref(p) = &e.kind {
        if let (Kind::Var(w), Kind::Address(to)) = (&p.kind, &value.kind) {
            if *w == v {
                *e = (**to).clone();
                return;
            }
        }
    }
    if e.kind == Kind::Var(v) {
        *e = value.clone();
        return;
    }
    e.parts_mut().into_iter().for_each(|p| put_back(p, v, value));
}
