//! Methods that the compiler took out of others: lambdas, functions inside a
//! method, and the variables that they share. They go back where they were.
//!
//! The compiler puts the shared variables in the fields of an object. Here each
//! of these fields is a variable again, whatever the path to the object.

use super::body::all_uses;
use super::machine::{follow, is_machine, started, Form};
use super::locals::{mentioned_in, starts_with};
use crate::dotnet::dynamic::prepare;
pub use crate::dotnet::given::local_function as local_name;
use crate::dotnet::code::Body;
use crate::dotnet::lift::{lift, End, Lifted};
use crate::dotnet::signature::{Signature, Type, TypeId};
use crate::dotnet::tree::*;
use crate::dotnet::{Assembly, FieldRef, Member, MethodRef};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Why a method keeps its long form.
pub type Refused = &'static str;

/// More methods inside each other are not in any source.
const DEEPEST: usize = 40;

/// A type that holds shared variables, or lambdas that share nothing.
pub fn is_closure(a: &Assembly, index: usize) -> bool {
    let t = &a.types[index];
    t.outer.is_some() && (t.name.starts_with("<>c") || t.name == "<>O" || t.name.contains(">c__AnonStorey") || t.name.starts_with("_Closure$__"))
}

pub fn closure_of(a: &Assembly, ty: &Type) -> Option<usize> {
    match ty {
        Type::Named(TypeId::Own(i), _) if is_closure(a, *i) => Some(*i),
        Type::Ref(t) | Type::Pointer(t) => closure_of(a, t),
        _ => None,
    }
}

/// Whether a method is a function that was inside another one. Those of other
/// libraries have no code to put back.
fn is_local(a: &Assembly, method: usize) -> bool {
    a.methods[method].body.is_some() && local_name(&a.methods[method].name).is_some()
}

fn is_lambda(a: &Assembly, method: usize) -> bool {
    let m = &a.methods[method];
    let inside = is_closure(a, m.owner);
    let added = |mark: &str| m.name.find(mark).is_some_and(|i| m.name.starts_with('<') && (inside || i > 1));
    added(">b__") || added(">m__") || m.name.starts_with("_Lambda$__")
}

/// A static field that keeps a delegate for the next time.
fn is_cache(a: &Assembly, f: &FieldRef) -> bool {
    f.own.is_some_and(|i| {
        let name = &a.fields[i].name;
        name.starts_with("<>9__") || name.starts_with("<>f__am$cache") || name.starts_with("CS$<>9__CachedAnonymousMethodDelegate") || a.types[a.fields[i].owner].name == "<>O" || name.starts_with("$I") && is_closure(a, a.fields[i].owner)
    })
}

pub fn is_this(name: &str) -> bool {
    name.ends_with("__this") || matches!(name, "$this" | "$VB$Me")
}

/// The name that a variable had before it became a field.
pub fn source_name(field: &str) -> Option<String> {
    if let Some(name) = field.strip_prefix("$VB$Local_") {
        return Some(name.to_string());
    }
    if let Some(name) = field.strip_prefix("$VB$ResumableLocal_") {
        return Some(name.split('$').next().unwrap_or(name).to_string());
    }
    let name = match field.strip_prefix('<') {
        Some(rest) => rest.split_once('>')?.0,
        None => field,
    };
    (!name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_')).then(|| name.to_string())
}

/// Calls `f` for every type that an expression names.
fn each_type(e: &mut Expr, f: &dyn Fn(&mut Type)) {
    f(&mut e.ty);
    let method = |m: &mut MethodRef| {
        f(&mut m.owner);
        m.args.iter_mut().for_each(f);
    };
    let field = |r: &mut FieldRef| {
        f(&mut r.owner);
        f(&mut r.ty);
    };
    match &mut e.kind {
        Kind::Field(_, r) => field(r),
        Kind::Property(p) => method(&mut p.method),
        Kind::Call(c) => method(&mut c.method),
        Kind::CallPointer(_, s, _) => {
            s.params.iter_mut().for_each(f);
            f(&mut s.returns);
        }
        Kind::New(m, _) | Kind::Function(_, m) => method(m),
        Kind::NewArray(t, _) | Kind::ArrayOf(t, _) | Kind::Is(_, t) | Kind::SizeOf(t) => f(t),
        Kind::Token(m) => match m {
            Member::Type(t) => f(t),
            Member::Field(r) => field(r),
            Member::Method(m) => method(m),
        },
        _ => {}
    }
    if let Kind::Assign(place, _) | Kind::Compound { target: place, .. } | Kind::Step { target: place, .. } = &mut e.kind {
        each_type(place, f);
        return if let Kind::Assign(_, value) | Kind::Compound { value, .. } = &mut e.kind { each_type(value, f) };
    }
    e.parts_mut().into_iter().for_each(|p| each_type(p, f));
}

/// Calls `f` for an expression after everything inside, places included.
pub fn each(e: &mut Expr, f: &mut dyn FnMut(&mut Expr) -> Result<(), Refused>) -> Result<(), Refused> {
    if let Kind::Assign(place, _) | Kind::Compound { target: place, .. } | Kind::Step { target: place, .. } = &mut e.kind {
        each(place, f)?;
        if let Kind::Assign(_, value) | Kind::Compound { value, .. } = &mut e.kind {
            each(value, f)?;
        }
    } else {
        for p in e.parts_mut() {
            each(p, f)?;
        }
    }
    f(e)
}

fn all_exprs(lifted: &Lifted) -> impl Iterator<Item = &Expr> {
    lifted.blocks.values().flat_map(|b| b.stmts.iter().chain(b.end.expr()))
}

/// One method, with those that the compiler took out of it.
pub struct Hidden<'a, 'b> {
    pub a: &'a Assembly<'b>,
    pub root: usize,
    pub vars: Vec<Var>,
    /// The variable that each field stands for.
    pub fields: HashMap<usize, VarId>,
    pub this: Option<VarId>,
    /// Functions inside the method. `None` while they are being read.
    pub locals: BTreeMap<usize, Option<Lambda>>,
    /// Methods that are now inside this one.
    pub absorbed: BTreeSet<usize>,
    pub notes: BTreeSet<String>,
    depth: usize,
}

/// A method in blocks, with its variables in the common list.
pub struct Opened {
    pub body: Body,
    pub lifted: Lifted,
    pub params: Vec<VarId>,
    pub own: BTreeSet<VarId>,
    pub form: Form,
}

impl<'a, 'b> Hidden<'a, 'b> {
    pub fn new(a: &'a Assembly<'b>, root: usize) -> Hidden<'a, 'b> {
        Hidden { a, root, vars: Vec::new(), fields: HashMap::new(), this: None, locals: BTreeMap::new(), absorbed: BTreeSet::new(), notes: BTreeSet::new(), depth: 0 }
    }

    /// Whether a method uses something that the compiler took out of it.
    pub fn concerns(&self, lifted: &Lifted) -> bool {
        let mut found = false;
        for e in all_exprs(lifted) {
            e.walk(&mut |e| {
                found |= match &e.kind {
                    Kind::Field(_, f) if is_cache(self.a, f) => true,
                    Kind::Field(Some(_), f) => closure_of(self.a, &f.owner).is_some(),
                    Kind::New(m, _) => closure_of(self.a, &m.owner).is_some(),
                    Kind::Function(_, m) => m.own.is_some_and(|m| is_lambda(self.a, m) || is_local(self.a, m)),
                    Kind::Call(c) => c.method.own.is_some_and(|m| is_local(self.a, m)),
                    _ => false,
                }
            });
        }
        found
    }

    /// Reads a method and puts its variables in the common list. `same` tells
    /// that its object is that of the method around it.
    pub fn raw(&mut self, method: usize, same: bool) -> Result<(Body, Lifted, BTreeSet<VarId>), Refused> {
        let a = self.a;
        let body = prepare(a, a.body(method).ok_or("a method without code")?);
        let mut lifted = lift(a, method, &body);
        let start = self.vars.len();
        let mut found = std::mem::take(&mut lifted.vars);
        if method != self.root {
            self.translate(method, &mut lifted, &mut found)?;
        }
        let this = found.iter().position(|v| v.origin == Origin::This);
        for v in &mut found {
            if let Origin::Param(i) = v.origin {
                v.name = a.methods[method].params.get(i).and_then(|p| source_name(&p.name));
            }
        }
        let own = (start..start + found.len()).collect();
        self.vars.extend(found);
        let outer = self.this;
        if same && this.is_some() && outer.is_none() {
            return Err("a lambda has an object that its method does not have");
        }
        let to = |v: VarId| if same && Some(v) == this { outer.unwrap_or(v) } else { v + start };
        for b in lifted.blocks.values_mut() {
            for e in b.stmts.iter_mut().chain(b.end.expr_mut()) {
                move_vars(e, &to);
            }
        }
        lifted.caught.values_mut().for_each(|v| *v = to(*v));
        Ok((body, lifted, own))
    }

    /// Reads a method, and puts back what it shares with others.
    pub fn open(&mut self, method: usize, plain: bool) -> Result<Opened, Refused> {
        let a = self.a;
        let is_root = method == self.root;
        let (body, lifted, own) = self.raw(method, !is_root && a.methods[method].owner == a.methods[self.root].owner)?;
        if is_root {
            self.this = own.iter().copied().find(|v| self.vars[*v].origin == Origin::This);
        }
        let params = own.iter().copied().filter(|v| matches!(self.vars[*v].origin, Origin::Param(_)) && closure_of(a, &self.vars[*v].ty).is_none()).collect();
        let mut opened = Opened { body, lifted, params, own, form: Form::Plain };
        if plain {
            return Ok(opened);
        }
        let machine = started(a, method, &opened.lifted);
        if let Some(machine) = machine {
            let (body, lifted, own, form) = follow(self, machine, &opened.lifted)?;
            opened.own.extend(own);
            (opened.body, opened.lifted, opened.form) = (body, lifted, form);
        }
        if !is_root || machine.is_some() || self.concerns(&opened.lifted) {
            self.restore(&mut opened)?;
        }
        Ok(opened)
    }

    /// Gives the generic types of a method taken out of another one the names
    /// that they have there.
    fn translate(&self, method: usize, lifted: &mut Lifted, vars: &mut [Var]) -> Result<(), Refused> {
        let a = self.a;
        let (m, root) = (&a.methods[method], &a.methods[self.root]);
        let is_local = is_local(a, method);
        let common = a.types[root.owner].generics.len();
        let count = a.types[m.owner].generics.len();
        if m.generics.len() > root.generics.len() && !is_local || count > common + root.generics.len() {
            return Err("a generic function inside a method");
        }
        if count <= common {
            return Ok(());
        }
        let (of_type, of_method) = Hidden::generics(a, self.root, method);
        let to = |t: &mut Type| *t = t.with(&of_type, &of_method);
        vars.iter_mut().for_each(|v| to(&mut v.ty));
        for b in lifted.blocks.values_mut() {
            b.stmts.iter_mut().chain(b.end.expr_mut()).for_each(|e| each_type(e, &to));
        }
        Ok(())
    }

    /// The variable that a field stands for.
    fn var_of(&mut self, f: &FieldRef) -> Result<VarId, Refused> {
        let i = f.own.ok_or("a field of a library")?;
        if let Some(v) = self.fields.get(&i) {
            return Ok(*v);
        }
        let name = source_name(&self.a.fields[i].name);
        self.vars.push(Var { origin: Origin::Local(usize::MAX), ty: f.ty.clone(), shared: true, pinned: false, captured: true, temporary: false, name, names: Vec::new() });
        self.fields.insert(i, self.vars.len() - 1);
        Ok(self.vars.len() - 1)
    }

    /// The variables of a type that holds those of a method.
    fn vars_of(&mut self, ty: &Type) -> Result<Vec<VarId>, Refused> {
        let Type::Named(TypeId::Own(index), args) = ty else { return Ok(Vec::new()) };
        let mut out = Vec::new();
        for i in self.a.types[*index].fields.clone() {
            let field = &self.a.fields[i];
            const STATIC: u32 = 0x10;
            if field.flags & STATIC != 0 || is_this(&field.name) || closure_of(self.a, &field.ty).is_some() {
                continue;
            }
            let f = FieldRef { owner: ty.clone(), name: field.name.clone(), ty: field.ty.with(args, &[]), own: Some(i) };
            let v = self.var_of(&f)?;
            if self.vars[v].origin == Origin::Local(usize::MAX) {
                out.push(v);
            }
        }
        Ok(out)
    }

    fn restore(&mut self, m: &mut Opened) -> Result<(), Refused> {
        let a = self.a;
        let defs = values(&m.lifted);
        let known = |e: &Expr| known(&defs, e).clone();
        self.shared_params(m, &known);
        // Delegates kept for the next time are made each time in the source.
        let mut read: BTreeSet<usize> = BTreeSet::new();
        for b in m.lifted.blocks.values_mut() {
            let End::Test(c, t, f) = &b.end else { continue };
            let (set, inner) = match &c.kind {
                Kind::Truth(e) => (true, e),
                Kind::Not(e) => match &e.kind {
                    Kind::Truth(e) => (false, e),
                    _ => continue,
                },
                _ => continue,
            };
            if matches!(known(inner).kind, Kind::Field(_, ref f) if is_cache(a, f)) {
                b.end = End::Goto(if set { *f } else { *t });
            }
        }
        remove_unreachable(&mut m.lifted);
        // Those that are read somewhere else stay in a variable.
        let mut filled: BTreeSet<usize> = BTreeSet::new();
        for e in all_exprs(&m.lifted) {
            e.walk(&mut |inner| match &inner.kind {
                Kind::Field(_, f) if is_cache(a, f) => read.extend(f.own.filter(|f| filled.contains(f))),
                _ => {}
            });
            if let Kind::Assign(place, _) = &e.kind {
                if let Kind::Field(_, f) = &place.kind {
                    filled.extend(f.own);
                }
            }
        }
        let locals: Vec<VarId> = m.own.iter().copied().filter(|v| matches!(self.vars[*v].origin, Origin::Local(_)) && matches!(self.vars[*v].ty, Type::Named(..)) && closure_of(a, &self.vars[*v].ty).is_some()).collect();
        for v in locals {
            let ty = self.vars[v].ty.clone();
            if a.is_value(&ty) == Some(true) {
                m.own.extend(self.vars_of(&ty)?);
            }
        }
        let places: Vec<u32> = m.lifted.blocks.keys().copied().collect();
        for at in places {
            let stmts = std::mem::take(&mut m.lifted.blocks.get_mut(&at).unwrap().stmts);
            let mut out = Vec::with_capacity(stmts.len());
            for mut e in stmts {
                if let Kind::Assign(place, value) = &mut e.kind {
                    if let Some(closure) = closure_of(a, &value.ty).or_else(|| closure_of(a, &place.ty)) {
                        if matches!(value.kind, Kind::New(..) | Kind::Default) {
                            let ty = if closure_of(a, &value.ty).is_some() { &value.ty } else { &place.ty };
                            let vars = self.vars_of(&ty.clone())?;
                            m.own.extend(&vars);
                            if !vars.is_empty() {
                                out.push(Expr::new(Kind::Opens(vars), Type::Void, e.at));
                            }
                        }
                        let _ = closure;
                        continue;
                    }
                    if let Kind::Field(_, f) = &place.kind {
                        if is_cache(a, f) {
                            if !f.own.is_some_and(|f| read.contains(&f)) {
                                continue;
                            }
                        }
                    }
                    // Nothing is there the first time.
                    if matches!(known(value).kind, Kind::Field(_, f) if is_cache(a, &f) && !f.own.is_some_and(|f| read.contains(&f))) {
                        continue;
                    }
                    // Only the delegate made from it matters.
                    if matches!(&value.kind, Kind::Function(_, f) if f.own.is_some_and(|f| is_lambda(a, f) || is_local(a, f))) {
                        continue;
                    }
                }
                self.replace(&mut e, m, &known)?;
                // A parameter or `this` copied to itself.
                if matches!(&e.kind, Kind::Assign(place, value) if matches!(place.kind, Kind::Var(_)) && known(value).kind == place.kind) {
                    continue;
                }
                out.push(e);
            }
            m.lifted.blocks.get_mut(&at).unwrap().stmts = out;
            let mut end = std::mem::replace(&mut m.lifted.blocks.get_mut(&at).unwrap().end, End::Nowhere);
            if let Some(e) = end.expr_mut() {
                self.replace(e, m, &known)?;
            }
            m.lifted.blocks.get_mut(&at).unwrap().end = end;
        }
        Ok(())
    }

    /// Parameters that the method first copies to a field of the same name.
    fn shared_params(&mut self, m: &Opened, known: &dyn Fn(&Expr) -> Expr) {
        let uses = count_uses(&m.lifted);
        for e in all_exprs(&m.lifted) {
            let Kind::Assign(place, value) = &e.kind else { continue };
            let (Kind::Field(Some(_), f), Kind::Var(p)) = (&place.kind, known(value).kind) else { continue };
            let Some(own) = f.own.filter(|_| closure_of(self.a, &f.owner).is_some()) else { continue };
            let same = matches!(self.vars[p].origin, Origin::Param(_)) && self.vars[p].name.is_some() && self.vars[p].name == source_name(&f.name);
            if same && uses.get(&p) == Some(&1) && !self.fields.contains_key(&own) {
                self.fields.insert(own, p);
                (self.vars[p].captured, self.vars[p].shared) = (true, true);
            }
        }
    }

    fn replace(&mut self, e: &mut Expr, m: &mut Opened, known: &dyn Fn(&Expr) -> Expr) -> Result<(), Refused> {
        let a = self.a;
        each(e, &mut |e| {
            let at = e.at;
            match &mut e.kind {
                Kind::Field(Some(_), f) if closure_of(a, &f.owner).is_some() && !is_cache(a, f) => {
                    if is_this(&f.name) {
                        let this = self.this.ok_or("a lambda has an object that its method does not have")?;
                        *e = Expr::new(Kind::Var(this), self.vars[this].ty.clone(), at);
                    } else if closure_of(a, &f.ty).is_none() {
                        let v = self.var_of(&f.clone())?;
                        *e = Expr::new(Kind::Var(v), self.vars[v].ty.clone(), at);
                    }
                }
                Kind::Field(_, f) if is_cache(a, f) => {
                    let v = self.var_of(&f.clone())?;
                    (self.vars[v].origin, self.vars[v].shared, self.vars[v].captured, self.vars[v].name) = (Origin::Slot, false, false, None);
                    m.own.insert(v);
                    *e = Expr::new(Kind::Var(v), self.vars[v].ty.clone(), at);
                }
                Kind::New(_, args) if args.len() == 2 => {
                    let Kind::Function(_, f) = known(&args[1]).kind else { return Ok(()) };
                    let Some(own) = f.own else { return Ok(()) };
                    if is_lambda(a, own) {
                        let l = self.lambda(own)?;
                        *args = vec![Expr::new(Kind::Lambda(Box::new(l)), Type::I, at)];
                    } else if is_local(a, own) {
                        self.local(own)?;
                        *args = vec![Expr::new(Kind::Null, Type::Null, at), Expr::new(Kind::Function(None, f), Type::I, at)];
                    }
                }
                Kind::Call(c) => {
                    if let Some(own) = c.method.own.filter(|m| is_local(a, *m)) {
                        self.local(own)?;
                        c.object = None;
                        c.args.retain(|arg| closure_of(a, &arg.ty).is_none());
                    }
                }
                _ => {}
            }
            Ok(())
        })
    }

    fn local(&mut self, method: usize) -> Result<(), Refused> {
        if self.locals.contains_key(&method) {
            return Ok(());
        }
        self.locals.insert(method, None);
        let l = self.lambda(method)?;
        self.locals.insert(method, Some(l));
        Ok(())
    }

    fn lambda(&mut self, method: usize) -> Result<Lambda, Refused> {
        let a = self.a;
        if self.depth >= DEEPEST || method == self.root {
            return Err("too many methods inside each other");
        }
        let owner = a.methods[method].owner;
        if owner != a.methods[self.root].owner && !is_closure(a, owner) {
            return Err("a method of another class");
        }
        self.depth += 1;
        self.absorbed.insert(method);
        let opened = self.open(method, false)?;
        let (addr, params, is_async) = (opened.body.addr, opened.params.clone(), matches!(opened.form, Form::Async(_) | Form::AsyncIterator));
        let returns = Hidden::signature(a, self.root, method).returns;
        let (body, own) = super::body::statements(self, opened, &returns);
        for v in &own {
            if let Origin::Param(i) = self.vars[*v].origin {
                self.vars[*v].origin = Origin::Local(i);
            }
        }
        self.check(&body)?;
        self.depth -= 1;
        Ok(Lambda { method, addr, params, own, body, is_async })
    }

    /// Whether nothing of the hidden types is left.
    pub fn check(&self, code: &[Stmt]) -> Result<(), Refused> {
        let mut left = false;
        let mut look = |e: &Expr| {
            left |= closure_of(self.a, &e.ty).is_some()
                || match &e.kind {
                    Kind::Field(_, f) => closure_of(self.a, &f.owner).is_some(),
                    Kind::Function(_, m) => m.own.is_some_and(|m| is_lambda(self.a, m)),
                    Kind::Call(c) => c.method.own.is_some_and(|m| is_lambda(self.a, m)),
                    _ => false,
                }
        };
        for s in code {
            s.walk(&mut |s| s.exprs().into_iter().for_each(|e| e.walk(&mut look)));
        }
        if left { Err("a type of the compiler is still used") } else { Ok(()) }
    }

    /// Puts the functions back in the method, where what they share exists.
    pub fn place_locals(&mut self, code: &mut Vec<Stmt>) {
        let mut all: BTreeMap<usize, Lambda> = std::mem::take(&mut self.locals).into_iter().filter_map(|(m, l)| Some((m, l?))).collect();
        let mut needed: BTreeMap<usize, BTreeSet<VarId>> = BTreeMap::new();
        for (m, l) in &all {
            let mut used = BTreeSet::new();
            mentioned_in(&l.body, &mut used);
            needed.insert(*m, used.into_iter().filter(|v| self.vars[*v].captured && !l.own.contains(v)).collect());
        }
        // Those that call another one need the same variables.
        let calls: Vec<(usize, BTreeSet<usize>)> = all.iter().map(|(m, l)| (*m, called(&l.body))).collect();
        for _ in 0..all.len() {
            for (m, others) in &calls {
                let more: BTreeSet<VarId> = others.iter().filter_map(|o| needed.get(o)).flatten().copied().collect();
                needed.get_mut(m).unwrap().extend(more);
            }
        }
        // Those that lead to each one, which it has to be visible from.
        let mut users: BTreeMap<usize, BTreeSet<usize>> = all.keys().map(|m| (*m, BTreeSet::from([*m]))).collect();
        for _ in 0..all.len() {
            for (m, others) in &calls {
                let from = users[m].clone();
                others.iter().for_each(|o| if let Some(u) = users.get_mut(o) { u.extend(&from) });
            }
        }
        // A function can be inside another one, and use its variables.
        let owner = |all: &BTreeMap<usize, Lambda>, m: usize| all.iter().find(|(o, l)| **o != m && needed[&m].iter().any(|v| l.own.contains(v))).map(|(o, _)| *o);
        while let Some((m, o)) = {
            let inside: Vec<(usize, usize)> = all.keys().filter_map(|m| Some((*m, owner(&all, *m)?))).collect();
            inside.iter().copied().find(|(m, _)| !inside.iter().any(|(_, o)| o == m))
        } {
            let l = all.remove(&m).unwrap();
            let body = &mut all.get_mut(&o).unwrap().body;
            let left = put_local(body, &needed[&m], &users[&m], l, &self.vars);
            body.extend(left.map(|l| Stmt::Local(Box::new(l))));
        }
        for (m, l) in all {
            let left = put_local(code, &needed[&m], &users[&m], l, &self.vars);
            code.extend(left.map(|l| Stmt::Local(Box::new(l))));
        }
    }

    /// The signature of a method taken out of another one, in the terms of
    /// that one.
    pub fn signature(a: &Assembly, root: usize, method: usize) -> Signature {
        let (of_type, of_method) = Hidden::generics(a, root, method);
        a.methods[method].signature.with(&of_type, &of_method)
    }

    /// What the generic types of a method taken out of another one are there:
    /// those of its class, then its own, which come after those of the other.
    pub fn generics(a: &Assembly, root: usize, method: usize) -> (Vec<Type>, Vec<Type>) {
        let common = a.types[a.methods[root].owner].generics.len();
        let count = a.types[a.methods[method].owner].generics.len();
        let of_type = (0..count).map(|i| if i < common { Type::Var(i as u32) } else { Type::MethodVar((i - common) as u32) }).collect();
        let before = count.saturating_sub(common);
        (of_type, (0..a.methods[method].generics.len()).map(|n| Type::MethodVar((n + before) as u32)).collect())
    }

    /// The generic types that a function inside a method has for itself: the
    /// number of the first one, in its list.
    pub fn first_generic(a: &Assembly, root: usize, method: usize) -> usize {
        if a.methods[method].owner == a.methods[root].owner { a.methods[root].generics.len() } else { 0 }
    }
}

/// Whether some of these variables start to exist in a list or inside it.
fn opens(code: &[Stmt], needed: &BTreeSet<VarId>) -> bool {
    let mut found = false;
    for s in code {
        s.walk(&mut |s| {
            if let Stmt::Do(Expr { kind: Kind::Opens(v), .. }) = s {
                found |= v.iter().any(|v| needed.contains(v));
            }
        });
    }
    lambdas(code, &mut |l| found |= l.params.iter().any(|p| needed.contains(p)) || opens(&l.body, needed));
    found
}

/// The functions inside a method that some code uses.
fn called(code: &[Stmt]) -> BTreeSet<usize> {
    let mut out = BTreeSet::new();
    let mut look = |e: &Expr| {
        if let Kind::Function(_, m) = &e.kind {
            out.extend(m.own);
        } else if let Kind::Call(c) = &e.kind {
            out.extend(c.method.own.filter(|_| local_name(&c.method.name).is_some()));
        }
    };
    for s in code {
        s.walk(&mut |s| s.exprs().into_iter().for_each(|e| e.walk(&mut look)));
    }
    lambdas(code, &mut |l| out.extend(called(&l.body)));
    out
}

/// The variables that only exist in one block of a list, when the function that
/// uses them is only called there too, and those that lead to it.
fn only_in(code: &[Stmt], block: &[Stmt], needed: &BTreeSet<VarId>, users: &BTreeSet<usize>) -> BTreeSet<VarId> {
    let count = |code: &[Stmt], v: VarId| {
        let mut all = Vec::new();
        code.iter().filter(|s| !matches!(s, Stmt::Local(_))).for_each(|s| all_uses(s, &mut all));
        all.iter().filter(|w| **w == v).count()
    };
    let calls = |s: &&Stmt| !matches!(s, Stmt::Local(_)) && !called(std::slice::from_ref(*s)).is_disjoint(users);
    if called(block).is_disjoint(users) || code.iter().filter(calls).count() != 1 {
        return BTreeSet::new();
    }
    needed.iter().copied().filter(|v| count(block, *v) > 0 && count(block, *v) == count(code, *v)).collect()
}

/// Puts a function in the innermost list where all that it needs exists. Gives
/// it back when none is found.
fn put_local(code: &mut Vec<Stmt>, needed: &BTreeSet<VarId>, users: &BTreeSet<usize>, l: Lambda, vars: &[Var]) -> Option<Lambda> {
    let mut l = Some(l);
    for i in 0..code.len() {
        for n in 0..code[i].blocks().len() {
            let block = code[i].blocks()[n];
            let opened = opens(block, needed) || matches!(&code[i], Stmt::Foreach(v, ..) | Stmt::Using(Some(v), ..) if needed.contains(v));
            let there = if opened { BTreeSet::new() } else { only_in(code, block, needed, users) };
            if !opened && there.is_empty() {
                continue;
            }
            let block = code[i].blocks_mut().swap_remove(n);
            l = put_local(block, needed, users, l?, vars);
            if l.is_some() && (opened || there.iter().any(|v| starts_with(block, *v, vars))) {
                block.extend(l.take().map(|l| Stmt::Local(Box::new(l))));
            }
            l.as_ref()?;
        }
    }
    lambdas_mut(code, &mut |inner| {
        if l.is_some() && (inner.params.iter().any(|p| needed.contains(p)) || opens(&inner.body, needed)) {
            l = put_local(&mut inner.body, needed, users, l.take().unwrap(), vars);
            inner.body.extend(l.take().map(|l| Stmt::Local(Box::new(l))));
        }
    });
    l
}

/// The values of the variables that only receive one, and nothing else.
pub fn values(lifted: &Lifted) -> HashMap<VarId, Expr> {
    let mut out: HashMap<VarId, Option<Expr>> = HashMap::new();
    for e in all_exprs(lifted) {
        e.walk(&mut |e| {
            if let Kind::Assign(place, value) = &e.kind {
                if let Kind::Var(v) = place.kind {
                    out.entry(v).and_modify(|o| *o = None).or_insert_with(|| Some((**value).clone()));
                }
            }
        });
    }
    let mut out = out.into_iter().filter_map(|(v, e)| Some((v, e?))).collect();
    without_circles(&mut out);
    out
}

/// Forgets the values that depend on themselves, which would be followed for
/// ever: `x = x + 1`, or what damaged code does through several variables.
pub fn without_circles(defs: &mut HashMap<VarId, Expr>) {
    let mut links: Vec<(VarId, VarId)> = Vec::new();
    for (v, value) in defs.iter() {
        value.walk(&mut |e| if let Kind::Var(from) = &e.kind { links.push((*v, *from)) });
    }
    // What only leads into a circle or out of one is not in it.
    loop {
        let before = links.len();
        let users: HashSet<VarId> = links.iter().map(|l| l.0).collect();
        links.retain(|l| users.contains(&l.1));
        let used: HashSet<VarId> = links.iter().map(|l| l.1).collect();
        links.retain(|l| used.contains(&l.0));
        if links.len() == before {
            break;
        }
    }
    for (v, _) in links {
        defs.remove(&v);
    }
}

/// An expression without the variables that only carry a value.
pub fn known<'e>(defs: &'e HashMap<VarId, Expr>, e: &'e Expr) -> &'e Expr {
    let mut e = e;
    for _ in 0..50 {
        match &e.kind {
            Kind::Var(v) => match defs.get(v) {
                Some(value) => e = value,
                None => break,
            },
            _ => break,
        }
    }
    e
}

/// How many times the code reads each variable.
fn count_uses(lifted: &Lifted) -> HashMap<VarId, usize> {
    let mut out = HashMap::new();
    for e in all_exprs(lifted) {
        e.walk(&mut |inner| {
            let written = matches!(&e.kind, Kind::Assign(place, _) if std::ptr::eq(&**place, inner));
            if let (Kind::Var(v), false) = (&inner.kind, written) {
                *out.entry(*v).or_insert(0) += 1;
            }
        });
    }
    out
}

pub fn remove_unreachable(lifted: &mut Lifted) {
    let mut seen: BTreeSet<u32> = BTreeSet::new();
    let mut waiting: Vec<u32> = lifted.starts.iter().copied().collect();
    while let Some(at) = waiting.pop() {
        if seen.insert(at) {
            waiting.extend(lifted.blocks.get(&at).map(|b| b.end.exits()).unwrap_or_default());
        }
    }
    lifted.blocks.retain(|at, _| seen.contains(at));
}

pub fn move_vars(e: &mut Expr, to: &impl Fn(VarId) -> VarId) {
    if let Kind::Var(v) = &mut e.kind {
        *v = to(*v);
    }
    if let Kind::Assign(place, _) | Kind::Compound { target: place, .. } | Kind::Step { target: place, .. } = &mut e.kind {
        if let Kind::Var(v) = &mut place.kind {
            *v = to(*v);
        }
    }
    e.parts_mut().into_iter().for_each(|p| move_vars(p, to));
}

/// The methods and the types of the program that some code names.
pub fn used_by(code: &[Stmt]) -> (BTreeSet<usize>, BTreeSet<usize>) {
    let (mut methods, mut types) = (BTreeSet::new(), BTreeSet::new());
    let mut look = |e: &Expr| {
        e.walk(&mut |e| match &e.kind {
            Kind::Call(c) => methods.extend(c.method.own),
            Kind::Function(_, m) | Kind::New(m, _) => methods.extend(m.own),
            _ => {}
        });
        // Only to look at the types, so a copy is enough.
        let mut e = e.clone();
        let found = std::cell::RefCell::new(BTreeSet::new());
        each_type(&mut e, &|t| {
            t.walk(&mut |t| if let Type::Named(TypeId::Own(i), _) = t { found.borrow_mut().insert(*i); });
        });
        types.extend(found.into_inner());
    };
    for s in code {
        s.walk(&mut |s| s.exprs().into_iter().for_each(&mut look));
    }
    lambdas(code, &mut |l| {
        let (m, t) = used_by(&l.body);
        methods.extend(m);
        types.extend(t);
    });
    (methods, types)
}

/// Whether the compiler made a type for what other methods contain.
pub fn is_made(a: &Assembly, index: usize) -> bool {
    is_closure(a, index) || is_machine(a, index)
}

/// Whether the source has no trace of a type: all its methods went back to
/// where they were.
pub fn is_gone(a: &Assembly, index: usize, absorbed: &dyn Fn(usize) -> bool) -> bool {
    let trivial = |m: usize| matches!(a.methods[m].name.as_str(), ".ctor" | ".cctor");
    is_made(a, index) && a.types[index].methods.clone().all(|m| trivial(m) || absorbed(m))
}
