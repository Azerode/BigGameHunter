//! The code of a method, from its instructions to its statements.

use super::coerce::Typer;
use super::declare::Declarer;
use super::{late, patterns, tuples};
use super::hidden::{local_name, Hidden, Opened, Refused};
use super::lines::Lines;
use super::machine::Form;
use super::sugar::{Sugar, AWAIT};
use super::locals::{declare_inside, mentioned, mentioned_in, natural, unique, Places};
use super::names::{valid, Names, Scope};
use super::print::{mark_given, Made, Printer};
use crate::decompile::guarded;
use crate::dotnet::flow::structure;
use crate::dotnet::lift::AGAIN;
use crate::dotnet::signature::Type;
use crate::dotnet::jumps;
use crate::dotnet::shape::INNER;
use crate::dotnet::simplify::{simplify, uses_var};
use crate::dotnet::texts::TEXTS;
use crate::dotnet::tree::*;
use crate::dotnet::{Assembly, Member, MethodRef};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// A method ready to be written.
#[derive(Default)]
pub struct Code {
    pub method: usize,
    /// Address of the first instruction.
    pub addr: u64,
    pub vars: Vec<Var>,
    pub stmts: Vec<Stmt>,
    /// The other constructor that this one calls first.
    pub first: Option<Call>,
    in_for: BTreeSet<VarId>,
    pub notes: Vec<String>,
    /// The variables that do not belong to a method inside.
    own: BTreeSet<VarId>,
    /// Methods that are now inside this one.
    pub absorbed: BTreeSet<usize>,
    /// The names of the functions inside the method.
    local_names: HashMap<usize, String>,
    /// Why it still uses what the compiler took out of it, when it does.
    pub refused: Option<Refused>,
    /// It waits for results.
    pub is_async: bool,
    /// It only says that the method exists.
    pub is_stub: bool,
}

impl Code {
    /// A method without what it does.
    pub fn stub(method: usize, addr: u64) -> Code {
        let stmts = vec![Stmt::Throw(Some(Expr::new(Kind::Null, Type::Null, 0)), 0)];
        Code { method, addr, stmts, is_stub: true, ..Code::default() }
    }
}

/// The list of a loop or the value of a `using`, and the word before it when it
/// waits.
fn awaited(e: &Expr) -> (&Expr, &'static str) {
    if let Kind::Helper(AWAIT, args) = &e.kind { (&args[0], "await ") } else { (e, "") }
}

/// Whether a method returns `ref readonly`.
pub fn readonly_result(a: &Assembly, method: usize) -> bool {
    a.methods[method].result.as_ref().is_some_and(|r| a.has_attribute(crate::dotnet::tables::PARAM, r.row, "System.Runtime.CompilerServices", "IsReadOnlyAttribute"))
}

/// The names of the parameters of a method, with those that the project gives.
pub fn parameters(a: &Assembly, method: usize) -> Vec<String> {
    let mut names = first_parameters(a, method);
    let m = &a.methods[method];
    let def = &a.types[m.owner];
    if m.name == ".ctor" && !a.given.properties.is_empty() {
        // Those of a record have the names of its properties.
        for (n, p) in def.properties.iter().enumerate() {
            if let (Some(name), Some(at)) = (a.given.properties.get(&(m.owner, n)), names.iter().position(|o| *o == valid(&p.name))) {
                names[at] = valid(name);
            }
        }
    }
    let is_part = def.properties.iter().any(|p| [p.getter, p.setter].contains(&Some(method))) || def.events.iter().any(|e| [e.add, e.remove].contains(&Some(method)));
    // `value` has no other name.
    for (old, new) in a.given.locals.get(&method).into_iter().flatten().filter(|_| !is_part) {
        let new = valid(new);
        if let Some(at) = names.iter().position(|n| n == old).filter(|_| !names.contains(&new)) {
            names[at] = new;
        }
    }
    names
}

/// The names that the program itself has for the parameters of a method.
pub fn first_parameters(a: &Assembly, method: usize) -> Vec<String> {
    let mut taken = HashSet::new();
    let m = &a.methods[method];
    let name = |i: usize| m.params.get(i).map(|p| p.name.as_str()).filter(|n| !n.is_empty()).map_or(format!("a{}", i + 1), valid);
    (0..m.signature.params.len())
        .map(|i| {
            let name = name(i);
            if taken.insert(name.clone()) { name } else { unique(&name, &mut taken) }
        })
        .collect()
}

/// Reads a method with all that the compiler took out of it, or without when
/// something there was not understood.
pub fn prepare(a: &Assembly, method: usize) -> Option<Code> {
    let addr = a.body(method)?.addr;
    // An error here must not lose the other methods.
    guarded(|| understand(a, method)).unwrap_or_else(|| Some(Code { method, addr, notes: vec![FAILED.into()], ..Code::default() }))
}

/// What the text says about a method on which this program failed.
pub const FAILED: &str = "this program made an error on this method, and cannot show its code";

fn understand(a: &Assembly, method: usize) -> Option<Code> {
    let mut h = Hidden::new(a, method);
    match whole(&mut h, false) {
        Ok(code) => Some(code),
        Err(why) => {
            let mut h = Hidden::new(a, method);
            let mut code = whole(&mut h, true).ok()?;
            code.refused = Some(why);
            Some(code)
        }
    }
}

fn whole(h: &mut Hidden, plain: bool) -> Result<Code, Refused> {
    let method = h.root;
    let returns = h.a.methods[method].signature.returns.clone();
    let opened = h.open(method, plain)?;
    let addr = opened.body.addr;
    let is_async = matches!(opened.form, Form::Async(_) | Form::AsyncIterator);
    let (mut stmts, own) = statements(h, opened, &returns);
    if !plain {
        h.check(&stmts)?;
    }
    h.place_locals(&mut stmts);
    late::restore(&mut stmts, &mut h.vars);
    patterns::restore(h.a, &mut stmts, &h.vars);
    tuples::restore(h.a, &mut stmts, &mut h.vars);
    let mut code = Code { method, addr, vars: std::mem::take(&mut h.vars), own, notes: h.notes.iter().cloned().collect(), absorbed: std::mem::take(&mut h.absorbed), is_async, ..Code::default() };
    if h.a.methods[method].name == ".ctor" {
        take_first(h.a, &mut code, &mut stmts);
    }
    code.stmts = stmts;
    Ok(code)
}

/// From the blocks of a method to its statements, and the variables that
/// belong to it.
pub fn statements(h: &mut Hidden, mut opened: Opened, returns: &Type) -> (Vec<Stmt>, BTreeSet<VarId>) {
    let a = h.a;
    let returns = match &opened.form {
        Form::Plain => returns,
        Form::Async(ty) => ty,
        Form::Iterator | Form::AsyncIterator => &Type::Void,
    };
    let lifted = &mut opened.lifted;
    let known = h.vars.len();
    lifted.vars = std::mem::take(&mut h.vars);
    simplify(a, &opened.body, returns, lifted);
    let mut stmts = structure(&opened.body, lifted);
    let mut vars = std::mem::take(&mut lifted.vars);
    let mut own = opened.own;
    own.extend(known..vars.len());
    for v in &own {
        if vars[*v].ty == Type::Null {
            vars[*v].ty = Type::Object;
        }
    }
    let mut total = Vec::new();
    stmts.iter().for_each(|s| all_uses(s, &mut total));
    let mut times = vec![0; vars.len()];
    total.iter().for_each(|v| times[*v] += 1);
    catches(&mut stmts, &vars, &times);
    pins(&mut stmts, &mut vars);
    let mut times = vec![0; vars.len()];
    let mut total = Vec::new();
    stmts.iter().for_each(|s| all_uses(s, &mut total));
    total.iter().for_each(|v| times[*v] += 1);
    let known = vars.len();
    Sugar { a, vars: &mut vars, times }.list(&mut stmts);
    own.extend(known..vars.len());
    fix(&Typer { a, vars: &vars }, &mut stmts, returns);
    if matches!(opened.form, Form::Iterator | Form::AsyncIterator) {
        let mut gives = false;
        stmts.iter().for_each(|s| s.walk(&mut |s| gives |= matches!(s, Stmt::Do(Expr { kind: Kind::Yield(_), .. }))));
        stops(&mut stmts);
        if !gives {
            stmts.push(Stmt::Do(Expr::new(Kind::Yield(None), Type::Void, 0)));
        }
    }
    h.vars = vars;
    h.notes.append(&mut lifted.notes);
    (stmts, own)
}

/// In a method that gives values one by one, `return` is `yield break`.
fn stops(code: &mut [Stmt]) {
    for s in code {
        if let Stmt::Return(None, at) = s {
            *s = Stmt::Do(Expr::new(Kind::Yield(None), Type::Void, *at));
        }
        s.blocks_mut().into_iter().for_each(|b| stops(b));
    }
}

/// Every place where some code names a variable.
pub fn all_uses(s: &Stmt, out: &mut Vec<VarId>) {
    s.walk(&mut |s| {
        for e in s.exprs() {
            in_expression(e, out);
        }
        if let Stmt::Local(l) = s {
            l.body.iter().for_each(|s| all_uses(s, out));
        }
        if let Stmt::Try { catches, .. } = s {
            catches.iter().filter_map(|c| c.when.as_ref()).for_each(|w| in_expression(w, out));
        }
    });
}

fn in_expression(e: &Expr, out: &mut Vec<VarId>) {
    e.walk(&mut |e| {
        match &e.kind {
            Kind::Var(v) => out.push(*v),
            Kind::Lambda(l) => l.body.iter().for_each(|s| all_uses(s, out)),
            _ => {}
        }
    });
}

/// `catch (Exception v1) { ex = v1; ... }` only needs one variable. `times`
/// counts the uses of each in the whole method.
fn catches(code: &mut [Stmt], vars: &[Var], times: &[usize]) {
    for s in code.iter_mut() {
        s.blocks_mut().into_iter().for_each(|b| catches(b, vars, times));
        let Stmt::Try { catches, .. } = s else { continue };
        for c in catches {
            let Some(v) = c.var else { continue };
            let mut inside = Vec::new();
            c.body.iter().for_each(|s| all_uses(s, &mut inside));
            let copied = match c.body.first() {
                Some(Stmt::Do(Expr { kind: Kind::Assign(place, value), .. })) if bare(value).kind == Kind::Var(v) => match place.kind {
                    Kind::Var(w) if inside.iter().filter(|u| **u == v).count() == 1 => Some(w),
                    _ => None,
                },
                _ => None,
            };
            // The code after the `try` may look at it too.
            let only_here = |w: VarId| inside.iter().filter(|u| **u == w).count() == times[w];
            if let Some(w) = copied.filter(|w| c.ty.as_ref() == Some(&vars[*w].ty) && only_here(*w)) {
                c.body.remove(0);
                c.var = Some(w);
                if let Some(e) = &mut c.when {
                    replace(e, v, &Expr::new(Kind::Var(w), vars[w].ty.clone(), e.at));
                }
            } else if !inside.contains(&v) && c.when.as_ref().is_none_or(|w| !uses_var(w, v)) {
                c.var = None;
            }
        }
    }
}

fn replace(e: &mut Expr, v: VarId, by: &Expr) {
    if e.kind == Kind::Var(v) {
        *e = by.clone();
        return;
    }
    e.parts_mut().into_iter().for_each(|p| replace(p, v, by));
}

fn bare(e: &Expr) -> &Expr {
    if let Kind::Cast(inner) = &e.kind { inner } else { e }
}

fn uses(s: &Stmt, v: VarId) -> bool {
    let mut all = BTreeSet::new();
    mentioned(s, &mut all);
    all.contains(&v)
}

/// What gives its address to a pinned variable, and the variable that has the
/// address in the source.
struct Pin {
    /// Number of statements that do it.
    count: usize,
    pointer: VarId,
    target: Type,
    from: Expr,
}

/// `p = nothing` in one side of a condition, and `p = address` in the other.
fn filled_unless_null(s: Option<&Stmt>) -> Option<(VarId, Vec<Stmt>)> {
    let to = |s: Option<&Stmt>| match s {
        Some(Stmt::Do(Expr { kind: Kind::Assign(p, value), .. })) => if let Kind::Var(v) = p.kind { Some((v, (**value).clone())) } else { None },
        _ => None,
    };
    let nothing = |e: &Expr| matches!(strip(e).kind, Kind::Null | Kind::Int(0) | Kind::Default);
    match s? {
        Stmt::If(_, yes, no) => {
            let ((a, one), (b, two)) = (to(yes.last())?, to(no.last())?);
            let full = if nothing(&one) { no } else { yes };
            // When nothing uses the pointer, each side has its own.
            let pointer = if nothing(&one) { b } else { a };
            (nothing(&one) && yes.len() == 1 || nothing(&two) && no.len() == 1).then(|| (pointer, full.clone()))
        }
        s => {
            let (v, value) = to(Some(s))?;
            let Kind::Choose(three) = strip(&value).kind.clone() else { return None };
            let [_, a, b] = *three;
            let full = if nothing(&a) { b } else if nothing(&b) { a } else { return None };
            let place = Expr::new(Kind::Var(v), full.ty.clone(), full.at);
            Some((v, vec![Stmt::Do(Expr::new(Kind::Assign(place.boxed(), full.boxed()), Type::Void, 0))]))
        }
    }
}

/// The array or the text whose first element an expression gives.
fn start_of(e: &Expr) -> Option<Expr> {
    match &strip(e).kind {
        Kind::Address(p) => match &p.kind {
            Kind::Element(a, index) if index.iter().all(|i| matches!(strip(i).kind, Kind::Int(0))) => Some((**a).clone()),
            _ => None,
        },
        Kind::Call(c) if c.method.name == "GetPinnableReference" => c.object.clone().or(c.args.first().cloned()),
        _ => None,
    }
}

fn pin(code: &[Stmt], vars: &[Var]) -> Option<Pin> {
    let given = |s: &Stmt| match s {
        Stmt::Do(Expr { kind: Kind::Assign(p, value), .. }) => if let Kind::Var(v) = p.kind { Some((v, (**value).clone())) } else { None },
        _ => None,
    };
    let is_pinned = |v: VarId| vars[v].pinned;
    let target = |v: VarId, from: &Expr| match (&vars[v].ty, &from.ty) {
        (Type::Pointer(t), _) | (_, Type::Ref(t) | Type::Pointer(t)) => Some((**t).clone()),
        (_, Type::Array(t, _)) => Some((**t).clone()),
        (_, Type::Text) => Some(Type::Char),
        _ => None,
    };
    let nothing = |e: &Expr| matches!(strip(e).kind, Kind::Null | Kind::Int(0) | Kind::Default);
    // `if ((array = data) == null || ...) p = null; else p = &array[0];`
    if let Stmt::If(c, ..) = &code[0] {
        let mut kept = None;
        c.walk(&mut |e| {
            if let Kind::Assign(p, value) = &e.kind {
                if let Kind::Var(v) = p.kind {
                    kept = Some((v, (**value).clone()));
                }
            }
        });
        if let Some((v, value)) = kept.filter(|(v, _)| is_pinned(*v)) {
            let (pointer, full) = filled_unless_null(code.first())?;
            let Some(Stmt::Do(Expr { kind: Kind::Assign(_, last), .. })) = full.last() else { return None };
            return (start_of(last)?.kind == Kind::Var(v)).then(|| Some(Pin { count: 1, pointer, target: target(pointer, &value)?, from: value }))?;
        }
    }
    if let Some((v, value)) = given(&code[0]).filter(|(v, value)| is_pinned(*v) && !nothing(value)) {
        // The array itself does not move, then a pointer goes to its start.
        if matches!(vars[v].ty, Type::Array(..)) {
            let (pointer, full) = filled_unless_null(code.get(1))?;
            let Some(Stmt::Do(Expr { kind: Kind::Assign(_, last), .. })) = full.last() else { return None };
            let start = start_of(last)?;
            return (start.kind == Kind::Var(v) || start.kind == value.kind).then(|| Some(Pin { count: 2, pointer, target: target(pointer, &value)?, from: value }))?;
        }
        // Older programs do the same with texts: `p = (char*)text; if (p != null) p += ...`
        if vars[v].ty == Type::Text {
            let (pointer, from) = given(code.get(1)?)?;
            let moves = matches!(code.get(2), Some(Stmt::If(_, yes, no)) if no.is_empty() && yes.len() == 1);
            return (strip(&from).kind == Kind::Var(v) && moves).then_some(Pin { count: 3, pointer, target: Type::Char, from: value });
        }
        if let Type::Ref(t) = &vars[v].ty {
            if let Kind::Choose(three) = &strip(&value).kind {
                let [_, a, b] = &**three;
                let from = if nothing(a) { start_of(b) } else { start_of(a) }?;
                return Some(Pin { count: 1, pointer: v, target: (**t).clone(), from });
            }
            let at = value.at;
            let place = match value.kind {
                Kind::Address(p) => *p,
                kind => Expr::new(Kind::Deref(Expr { kind, ty: value.ty, at }.boxed()), (**t).clone(), at),
            };
            let from = Expr::new(Kind::Address(place.boxed()), Type::Pointer(t.clone()), at);
            return Some(Pin { count: 1, pointer: v, target: (**t).clone(), from });
        }
        return None;
    }
    // The address goes in a pinned variable only if there is one.
    let (pointer, full) = filled_unless_null(code.first())?;
    match &full[..] {
        [Stmt::Do(Expr { kind: Kind::Assign(_, value), .. })] if is_pinned(pointer) => Some(Pin { count: 1, pointer, target: vars[pointer].ty.target()?.clone(), from: start_of(value)? }),
        [first, Stmt::Do(Expr { kind: Kind::Assign(_, value), .. })] => {
            let (v, address) = given(first).filter(|(v, _)| is_pinned(*v))?;
            let from = start_of(&address)?;
            let t = vars[v].ty.target()?.clone();
            (strip(value).kind == Kind::Var(v)).then_some(Pin { count: 1, pointer, target: t, from })
        }
        _ => None,
    }
}

/// The pinned variables that some statements fill.
fn pinned_in(code: &[Stmt], vars: &[Var]) -> BTreeSet<VarId> {
    let mut all = BTreeSet::new();
    code.iter().for_each(|s| mentioned(s, &mut all));
    all.retain(|v| vars[*v].pinned);
    all
}

/// A pinned variable is a `fixed` statement, until it is set to nothing.
fn pins(code: &mut Vec<Stmt>, vars: &mut Vec<Var>) {
    // Compilers release it in a `finally` when the code can leave before.
    let mut kept = Vec::with_capacity(code.len());
    for mut s in std::mem::take(code) {
        if let Stmt::Try { body, catches, finally: finally @ Some(_), .. } = &mut s {
            let last = finally.as_mut().unwrap();
            let count = last.len();
            last.retain(|s| !matches!(s, Stmt::Do(Expr { kind: Kind::Assign(p, value), .. }) if matches!(p.kind, Kind::Var(v) if vars[v].pinned) && matches!(strip(value).kind, Kind::Null | Kind::Int(0))));
            if count > 0 && last.is_empty() {
                *finally = None;
                if catches.is_empty() {
                    kept.append(body);
                    continue;
                }
            }
        }
        kept.push(s);
    }
    *code = kept;
    let mut i = 0;
    while i < code.len() {
        let Some(pin) = pin(&code[i..], vars) else {
            i += 1;
            continue;
        };
        let held = pinned_in(&code[i..i + pin.count], vars);
        let is_end = |s: &Stmt| match s {
            Stmt::Do(Expr { kind: Kind::Assign(p, value), .. }) => matches!(p.kind, Kind::Var(v) if held.contains(&v)) && matches!(strip(value).kind, Kind::Null | Kind::Int(0)),
            _ => false,
        };
        let end = code[i + pin.count..].iter().position(is_end).map(|n| n + i + pin.count);
        let tail = code.split_off(end.map_or(code.len(), |e| e + 1));
        let mut body = code.split_off(i + pin.count);
        if end.is_some() {
            body.pop();
        }
        code.truncate(i);
        let ty = Type::Pointer(Box::new(pin.target));
        let mut name = pin.pointer;
        // The next variable is often the one of the source.
        if let Some(Stmt::Do(Expr { kind: Kind::Assign(place, value), .. })) = body.first() {
            if let (Kind::Var(v), true) = (&place.kind, strip(value).kind == Kind::Var(name)) {
                let v = *v;
                let alone = |w: VarId| !body[1..].iter().chain(&tail).any(|s| uses(s, w));
                if alone(name) && !vars[v].shared && !body[1..].iter().any(|s| changes(s, v)) && !tail.iter().any(|s| uses(s, v)) && matches!(vars[v].ty, Type::Pointer(_)) && vars[v].ty == ty {
                    name = v;
                    body.remove(0);
                }
            }
        }
        vars[name].ty = ty;
        vars[name].pinned = false;
        pins(&mut body, vars);
        code.push(Stmt::Fixed(name, pin.from, body));
        code.extend(tail);
        i += 1;
    }
    code.iter_mut().filter(|s| !matches!(s, Stmt::Fixed(..))).flat_map(Stmt::blocks_mut).for_each(|b| pins(b, vars));
}

/// Whether a statement gives another value to a variable.
fn changes(s: &Stmt, v: VarId) -> bool {
    let mut found = false;
    s.walk(&mut |s| {
        for e in s.exprs() {
            e.walk(&mut |e| {
                if let Kind::Assign(p, _) | Kind::Compound { target: p, .. } | Kind::Step { target: p, .. } | Kind::Address(p) = &e.kind {
                    found |= p.kind == Kind::Var(v);
                }
            });
        }
    });
    found
}

fn strip(e: &Expr) -> &Expr {
    if let Kind::Convert { from, .. } = &e.kind { strip(from) } else { e }
}

/// Gives every expression its type in C#.
fn fix(typer: &Typer, code: &mut [Stmt], returns: &Type) {
    for s in code {
        for e in s.exprs_mut() {
            spans(typer.a, e);
            buffers(typer.a, e);
            mark_given(typer.a, e);
            typer.fix(e);
        }
        match s {
            Stmt::If(c, ..) | Stmt::While(c, _) | Stmt::DoWhile(_, c) | Stmt::For(_, Some(c), ..) => typer.settle(c, &Type::Bool),
            Stmt::Return(Some(e), _) => typer.settle(e, returns),
            Stmt::Do(Expr { kind: Kind::Yield(Some(e)), ty, .. }) => typer.settle(e, ty),
            // An exception that the code kept as an object.
            Stmt::Throw(Some(e), _) if e.ty == Type::Object => {
                let inner = std::mem::replace(e, Expr::int(0, 0));
                *e = Expr::new(Kind::Lost("exception".into()), Type::Object, inner.at);
                e.kind = Kind::Helper("(Exception)", vec![inner]);
            }
            Stmt::Try { catches, .. } => catches.iter_mut().filter_map(|c| c.when.as_mut()).for_each(|w| typer.settle(w, &Type::Bool)),
            Stmt::Switch(e, sections) => {
                // `switch (x - 5)` starts at 5 in the source.
                let moved = match &e.kind {
                    Kind::Binary { op: Op::Sub, checked: false, left, right, .. } => if let Kind::Int(n) = right.kind { Some((n, (**left).clone())) } else { None },
                    _ => None,
                };
                if let Some((n, left)) = moved {
                    *e = left;
                    sections.iter_mut().flat_map(|s| &mut s.values).for_each(|v| *v += n);
                }
            }
            _ => {}
        }
        s.blocks_mut().into_iter().for_each(|b| fix(typer, b, returns));
    }
}

/// The first element of a buffer inside a structure stands for the buffer.
fn buffers(a: &Assembly, e: &mut Expr) {
    e.parts_mut().into_iter().for_each(|p| buffers(a, p));
    if let Kind::Assign(place, _) | Kind::Compound { target: place, .. } | Kind::Step { target: place, .. } = &mut e.kind {
        buffers(a, place);
    }
    let Kind::Address(place) = &mut e.kind else { return };
    let Kind::Field(Some(whole), f) = &mut place.kind else { return };
    let is_buffer = f.name == "FixedElementField" && matches!(&whole.kind, Kind::Field(_, w) if w.own.is_some_and(|w| a.buffer(w).is_some()));
    if is_buffer {
        let (ty, at) = (Type::Pointer(Box::new(f.ty.clone())), e.at);
        let whole = std::mem::replace(&mut **whole, Expr::int(0, 0));
        *e = Expr { ty, at, ..whole };
    }
}

/// Tables of the file seen as spans are arrays in the source.
fn spans(a: &Assembly, e: &mut Expr) {
    e.parts_mut().into_iter().for_each(|p| spans(a, p));
    let data = |e: &Expr| match &strip(e).kind {
        Kind::Address(p) => if let Kind::Field(None, f) = &p.kind { f.own } else { None },
        Kind::Token(Member::Field(f)) => f.own,
        _ => None,
    }
    .and_then(|f| a.fields[f].data.map(|d| (f, d)));
    let (field, count) = match &e.kind {
        Kind::New(m, args) if a.is(&m.owner, "System", "ReadOnlySpan`1") => match &args[..] {
            [from, Expr { kind: Kind::Int(n), .. }] => (data(from), Some(*n)),
            _ => return,
        },
        Kind::Call(c) if c.method.name == "CreateSpan" => (c.args.first().and_then(data), None),
        _ => return,
    };
    let Some(((field, at), element)) = field.zip(e.ty.generic_args().first().cloned()) else { return };
    let array = Type::Array(Box::new(element.clone()), 1);
    let stored = a.stored(&array);
    let Some(size) = stored.size() else { return };
    let total = a.own(&a.fields[field].ty).and_then(|t| t.layout).map(|l| i64::from(l.1)).or(a.fields[field].ty.size().map(i64::from));
    let Some(count) = count.or(total.map(|t| t / i64::from(size))).filter(|n| (0..1 << 20).contains(n)) else { return };
    let new = Expr::new(Kind::NewArray(element, vec![Expr::int(count, e.at)]), array, e.at);
    let Some(items) = crate::dotnet::simplify::from_data(&new, &stored, a.image.bytes_at(at)) else { return };
    // C# makes the span from the array by itself.
    *e = Expr { ty: e.ty.clone(), ..items };
}

fn uses_locals(e: &Expr, vars: &[Var]) -> bool {
    let mut found = false;
    e.walk(&mut |e| found |= matches!(e.kind, Kind::Var(v) if matches!(vars[v].origin, Origin::Local(_) | Origin::Slot)));
    found
}

/// Takes the call to the other constructor out of the statements.
fn take_first(a: &Assembly, code: &mut Code, stmts: &mut Vec<Stmt>) {
    let is_this = |e: &Expr| matches!(e.kind, Kind::Var(v) if code.vars[v].origin == Origin::This);
    let is_first = |s: &Stmt| match s {
        Stmt::Do(Expr { kind: Kind::Call(c), .. }) => c.method.name == ".ctor" && c.object.as_ref().is_some_and(|o| is_this(o) || matches!(&o.kind, Kind::Deref(o) if is_this(o))),
        _ => false,
    };
    let Some(i) = stmts.iter().position(is_first) else { return };
    // A structure can be made again at any time, but not before the method.
    if a.is_struct(a.methods[code.method].owner) && (i > 0 || stmts[0].exprs().iter().any(|e| uses_locals(e, &code.vars))) {
        return;
    }
    let Stmt::Do(Expr { kind: Kind::Call(mut call), .. }) = stmts.remove(i) else { unreachable!() };
    // A constant that had to be in a variable first.
    for n in (0..i).rev() {
        let Stmt::Do(Expr { kind: Kind::Assign(place, value), .. }) = &stmts[n] else { continue };
        let Kind::Var(v) = place.kind else { continue };
        let plain = matches!(value.kind, Kind::Int(_) | Kind::Float(_) | Kind::Text(_) | Kind::Null | Kind::Default);
        let mut names = Vec::new();
        value.walk(&mut |e| names.extend(matches!(e.kind, Kind::Var(_)).then_some(())));
        let mut times = Vec::new();
        call.args.iter().for_each(|e| in_expression(e, &mut times));
        let once = names.is_empty() && times.iter().filter(|u| **u == v).count() == 1;
        if (plain || once) && matches!(code.vars[v].origin, Origin::Local(_) | Origin::Slot) && !stmts[n + 1..].iter().any(|s| uses(s, v)) {
            let by = Expr { ty: code.vars[v].ty.clone(), ..(**value).clone() };
            call.args.iter_mut().for_each(|e| replace(e, v, &by));
            stmts.remove(n);
        }
    }
    let own = a.itself(a.methods[code.method].owner);
    if call.args.is_empty() && call.method.owner != own {
        return;
    }
    // Its arguments can only use the parameters.
    if call.args.iter().any(|e| uses_locals(e, &code.vars)) {
        code.notes.push("the arguments for the constructor of the base class use local variables".into());
    }
    code.first = Some(*call);
}

/// Whether a lambda only uses its own variables, and those of `around`.
fn is_alone(l: &Lambda, around: &BTreeSet<VarId>) -> bool {
    let mut known = around.clone();
    known.extend(l.params.iter().chain(&l.own));
    let mut used = BTreeSet::new();
    mentioned_in(&l.body, &mut used);
    used.is_subset(&known)
}

/// A value that a field receives as soon as it exists.
pub struct Initial {
    pub text: String,
    /// The constructor that gives it, and its instructions.
    pub method: usize,
    pub places: Vec<u64>,
    pub calls: Vec<Made>,
}

/// Reads the value that a field receives from the code that gives it.
pub fn initial_value<'a>(a: &'a Assembly<'a>, names: &'a Names<'a>, code: &Code, value: &Expr) -> Initial {
    let mut only = Code { method: code.method, addr: code.addr, vars: code.vars.clone(), stmts: vec![Stmt::Do(value.clone())], ..Code::default() };
    let shown = name_variables(a, names, &mut only);
    let p = printer(a, names, &only, shown);
    let (mut text, mut places) = (String::new(), Vec::new());
    if let [Stmt::Do(value)] = &only.stmts[..] {
        text = p.text(value);
        places = Writer::new(&p, code.addr).places([value]);
    }
    Initial { text, method: code.method, places, calls: p.calls.take() }
}

/// The value that a field receives before the constructor of the base class.
pub fn initial(e: &Stmt, vars: &[Var]) -> Option<(usize, Expr)> {
    let Stmt::Do(Expr { kind: Kind::Assign(place, value), .. }) = e else { return None };
    let Kind::Field(object, f) = &place.kind else { return None };
    let on_this = object.as_ref().is_none_or(|o| matches!(o.kind, Kind::Var(v) if vars[v].origin == Origin::This));
    let mut free = true;
    value.walk(&mut |e| {
        free &= match &e.kind {
            Kind::Var(_) => false,
            Kind::Lambda(l) => is_alone(l, &BTreeSet::new()),
            _ => true,
        }
    });
    (on_this && free).then(|| f.own.map(|f| (f, (**value).clone())))?
}

/// Writes the statements of methods.
pub struct Writer<'p, 'a> {
    pub p: &'p Printer<'a>,
    addr: u64,
    /// For each `switch` around, the places that `goto case` can name.
    cases: Vec<BTreeMap<u32, String>>,
}

/// What is needed to write the expressions of a method.
pub fn printer<'a>(a: &'a Assembly<'a>, names: &'a Names<'a>, code: &'a Code, (var_names, taken): (Vec<String>, HashSet<String>)) -> Printer<'a> {
    let scope = Scope { ty: Some(a.methods[code.method].owner), head: false, method: Some(code.method) };
    Printer { a, names, scope, vars: &code.vars, var_names, taken, is_unsafe: Cell::new(false), in_for: Some(&code.in_for), local_names: Some(&code.local_names), calls: RefCell::default() }
}

/// Names and places of the variables of a method, and of those inside it.
struct Naming<'a, 'b> {
    a: &'a Assembly<'b>,
    vars: &'a [Var],
    given: HashMap<VarId, String>,
    in_for: BTreeSet<VarId>,
    locals: HashMap<usize, String>,
}

impl Naming<'_, '_> {
    /// Declares and names the variables of one method, then does the same for
    /// the methods inside. `taken` has the names that mean something there.
    fn scope(&mut self, code: &mut Vec<Stmt>, own: &BTreeSet<VarId>, taken: &mut HashSet<String>) {
        let mut jumps = false;
        code.iter().for_each(|s| s.walk(&mut |s| jumps |= matches!(s, Stmt::Label(_))));
        let mut order = Vec::new();
        let mut seen = BTreeSet::new();
        for s in code.iter() {
            let mut found = BTreeSet::new();
            mentioned(s, &mut found);
            order.extend(found.into_iter().filter(|v| own.contains(v) && matches!(self.vars[*v].origin, Origin::Local(_) | Origin::Slot) && !self.given.contains_key(v) && seen.insert(*v)));
        }
        let mut elsewhere = BTreeSet::new();
        for s in code.iter() {
            s.walk(&mut |s| match s {
                Stmt::Try { catches, .. } => elsewhere.extend(catches.iter().filter_map(|c| c.var)),
                Stmt::Fixed(v, ..) | Stmt::Foreach(v, ..) | Stmt::Using(Some(v), ..) => drop(elsewhere.insert(*v)),
                _ => {}
            });
        }
        let mut places = Places { jumps, in_for: BTreeSet::new(), vars: self.vars };
        for v in order.iter().filter(|v| !elsewhere.contains(v)) {
            places.declare(code, *v);
        }
        let in_for = places.in_for;
        if !jumps {
            declare_inside(code);
        }
        for v in order {
            let var = &self.vars[v];
            let counter = in_for.contains(&v) && var.ty.is_integer();
            let free = |n: &str| !taken.contains(n);
            let wanted = match (&var.name, ["i", "j", "k", "l", "m"].iter().find(|n| counter && free(n))) {
                (Some(n), _) => n.clone(),
                (_, Some(n)) => n.to_string(),
                _ => natural(self.a, &var.ty),
            };
            self.given.insert(v, unique(&wanted, taken));
        }
        self.in_for.extend(in_for);
        for s in code.iter() {
            s.walk(&mut |s| {
                if let Stmt::Local(l) = s {
                    let name = local_name(&self.a.methods[l.method].name).unwrap_or("Local");
                    let name = self.a.given.methods.get(&l.method).map_or(name, String::as_str);
                    self.locals.insert(l.method, unique(name, taken));
                }
            });
        }
        drop_openings(code);
        lambdas_mut(code, &mut |l| {
            // Two methods next to each other can use the same names.
            let mut taken = taken.clone();
            for p in &l.params {
                let wanted = self.vars[*p].name.clone().unwrap_or_else(|| natural(self.a, &self.vars[*p].ty));
                self.given.insert(*p, unique(&wanted, &mut taken));
            }
            self.scope(&mut l.body, &l.own, &mut taken);
        });
    }
}

/// Removes the marks that are only there to place variables.
fn drop_openings(code: &mut Vec<Stmt>) {
    code.retain(|s| !matches!(s, Stmt::Do(Expr { kind: Kind::Opens(_), .. })));
    code.iter_mut().flat_map(Stmt::blocks_mut).for_each(drop_openings);
}

/// Declares and names the variables of a method.
pub fn name_variables(a: &Assembly, names: &Names, code: &mut Code) -> (Vec<String>, HashSet<String>) {
    let params = parameters(a, code.method);
    let owner = a.methods[code.method].owner;
    let def = &a.types[owner];
    // Names that belong to members would hide them.
    let mut members: HashSet<String> = def.fields.clone().map(|f| names.fields[f].clone()).collect();
    members.extend(def.methods.clone().map(|m| names.methods[m].clone()));
    members.extend(names.properties[owner].iter().chain(&names.events[owner]).cloned());
    members.extend(def.nested.iter().map(|n| names.type_name(*n).to_string()));
    let mut taken = members.clone();
    taken.extend(params.iter().cloned());
    if a.given.has_names() {
        // The project knows the variables by the names that they have without
        // it, so these cannot depend on it.
        taken = first_members(a, owner);
        taken.extend(first_parameters(a, code.method));
    }
    let mut n = Naming { a, vars: &code.vars, given: HashMap::new(), in_for: BTreeSet::new(), locals: HashMap::new() };
    n.scope(&mut code.stmts, &code.own, &mut taken);
    let Naming { mut given, in_for, locals, .. } = n;
    (code.in_for, code.local_names) = (in_for, locals);
    let out = code.vars.iter().enumerate().map(|(v, var)| match var.origin {
        Origin::This => "this".to_string(),
        // Those of a function inside that is not shown can still be in the list.
        Origin::Param(n) => params.get(n).cloned().unwrap_or_else(|| "_".into()),
        _ => given.remove(&v).unwrap_or_else(|| "_".into()),
    });
    let mut out: Vec<String> = out.collect();
    if a.given.has_names() {
        rename_variables(a, names, code, &members, &mut out);
    }
    (out, params.into_iter().collect())
}

/// The names of the members of a type without the project.
fn first_members(a: &Assembly, owner: usize) -> HashSet<String> {
    let def = &a.types[owner];
    let fields = def.fields.clone().map(|f| &a.fields[f].name);
    let methods = def.methods.clone().map(|m| &a.methods[m].name);
    let parts = def.properties.iter().map(|p| &p.name).chain(def.events.iter().map(|e| &e.name));
    let own = fields.chain(methods).chain(parts).map(|n| valid(n.rsplit_once('.').map_or(n, |n| n.1)));
    own.chain(def.nested.iter().map(|n| valid(super::names::bare(&a.types[*n].name).0))).collect()
}

/// Gives the names of the project to the variables of a method.
fn rename_variables(a: &Assembly, names: &Names, code: &Code, members: &HashSet<String>, shown: &mut [String]) {
    let none = BTreeMap::new();
    let given = a.given.locals.get(&code.method).unwrap_or(&none);
    let first = first_parameters(a, code.method);
    let params = parameters(a, code.method);
    let is_param = |v: usize| matches!(code.vars[v].origin, Origin::This | Origin::Param(_));
    let before: Vec<String> = shown.to_vec();
    for (old, new) in given {
        let name = valid(new);
        let mut found = first.iter().zip(&params).any(|(f, p)| f == old && *p == name);
        let places: Vec<usize> = (0..before.len()).filter(|v| before[*v] == *old && !is_param(*v)).collect();
        // Those that change at the same time can exchange their names.
        let is_free = !members.contains(&name) && !shown.contains(&name) || given.contains_key(&name) && !given.iter().any(|(o, n)| o != old && n == new);
        if !places.is_empty() && is_free {
            places.into_iter().for_each(|v| shown[v] = name.clone());
            found = true;
        }
        if found {
            names.renamed.borrow_mut().insert((code.method, old.clone()));
        }
    }
    // Something else can now have the name of a variable.
    let mut taken: HashSet<String> = members.iter().chain(&params).chain(shown.iter()).cloned().collect();
    let clashes: BTreeSet<usize> = (0..shown.len()).filter(|v| !is_param(*v) && shown[*v] != "_" && (members.contains(&shown[*v]) || params.contains(&shown[*v]))).collect();
    let mut other: HashMap<String, String> = HashMap::new();
    for v in clashes {
        let name = shown[v].clone();
        shown[v] = other.entry(name.clone()).or_insert_with(|| unique(&name, &mut taken)).clone();
    }
}

/// The instructions of the methods inside an expression that are written on the
/// same line.
fn inside(e: &Expr, out: &mut Vec<u64>) {
    e.walk(&mut |e| {
        let Kind::Lambda(l) = &e.kind else { return };
        match &l.body[..] {
            [] => out.push(l.addr),
            [Stmt::Return(Some(e), _) | Stmt::Do(e)] => {
                e.walk(&mut |e| out.push(l.addr + u64::from(e.at)));
                inside(e, out);
            }
            _ => {}
        }
    });
}

impl<'p, 'a> Writer<'p, 'a> {
    pub fn new(p: &'p Printer<'a>, addr: u64) -> Writer<'p, 'a> {
        Writer { p, addr, cases: Vec::new() }
    }

    /// A number, or the place of a text.
    fn constant(&self, e: &Expr) -> Option<u64> {
        match &e.kind {
            Kind::Int(n) => Some(*n as u64),
            Kind::Null => Some(0),
            Kind::Text(_) => Some(self.addr + u64::from(e.at)),
            Kind::Convert { from, .. } | Kind::Cast(from) | Kind::Boxed(from) => self.constant(from),
            _ => None,
        }
    }

    /// Addresses of the instructions behind some expressions.
    pub fn places<'e>(&self, exprs: impl IntoIterator<Item = &'e Expr>) -> Vec<u64> {
        let mut out = Vec::new();
        let given = |all: &[Expr]| all.iter().map(|e| self.constant(e)).collect::<Vec<_>>();
        for e in exprs {
            // What the place that comes next receives.
            let mut received = None;
            e.walk(&mut |e| {
                let value = received.take();
                let at = self.addr + u64::from(e.at);
                out.push(at);
                let mut calls = self.p.calls.borrow_mut();
                match &e.kind {
                    Kind::Call(c) => calls.push((at, c.method.clone(), given(&c.args))),
                    Kind::New(m, args) => calls.push((at, (**m).clone(), given(args))),
                    Kind::Function(_, m) => calls.push((at, (**m).clone(), Vec::new())),
                    Kind::Property(p) => calls.push((at, p.method.clone(), given(&p.args).into_iter().chain(value).collect())),
                    Kind::Assign(_, v) => received = Some(self.constant(v)),
                    _ => {}
                }
            });
            inside(e, &mut out);
        }
        out
    }

    fn block(&mut self, code: &[Stmt], out: &mut Lines) {
        out.open();
        self.code(code, out);
        out.close("");
    }

    pub fn code(&mut self, code: &[Stmt], out: &mut Lines) {
        for (i, s) in code.iter().enumerate() {
            self.stmt(s, out);
            // A label needs a statement after it.
            if matches!(s, Stmt::Label(_)) && matches!(code.get(i + 1), None | Some(Stmt::Declare(..))) {
                out.indent += 1;
                out.line(";");
                out.indent -= 1;
            }
        }
    }

    /// The variables that the values of a list go in, when its code starts by
    /// taking each one apart and never needs it whole.
    fn item_parts(&self, v: VarId, body: &[Stmt]) -> Option<String> {
        let (Stmt::Do(e), rest) = body.split_first()? else { return None };
        let (value, places) = tuples::apart(e)?;
        let mut value = value;
        while let Kind::Address(p) | Kind::Given(p) | Kind::Deref(p) = &value.kind {
            value = p;
        }
        let mut others = BTreeSet::new();
        mentioned_in(rest, &mut others);
        let fresh = places.iter().all(|p| matches!(&p.kind, Kind::Fresh(_)) || matches!(&p.kind, Kind::Given(p) if matches!(p.kind, Kind::Fresh(_))));
        (value.kind == Kind::Var(v) && fresh && !others.contains(&v)).then(|| format!("({})", places.iter().map(|p| self.p.part(p)).collect::<Vec<_>>().join(", ")))
    }

    /// An expression as a statement.
    fn action(&self, e: &Expr) -> String {
        if let Kind::Unless(object, access) = &e.kind {
            if let Err((test, text)) = self.p.unless(object, access) {
                return format!("if ({test}) {text};");
            }
        }
        let text = self.p.parts(e).unwrap_or_else(|| self.p.text(e));
        let is_statement = match &e.kind {
            Kind::Unless(_, access) => matches!(access.kind, Kind::Call(_)),
            _ if tuples::apart(e).is_some() => true,
            Kind::Assign(..) | Kind::Compound { .. } | Kind::Step { .. } | Kind::New(..) | Kind::CallPointer(..) => true,
            Kind::Call(c) => c.object.is_some() || !c.method.name.starts_with("op_") && !text.starts_with("typeof(") && !(c.method.name == "Concat" && !text.ends_with(')')),
            Kind::Helper(..) => e.ty == Type::Void,
            Kind::Await(_) | Kind::Yield(_) => true,
            Kind::Lost(why) => return format!("/* {why} */;"),
            _ => false,
        };
        if is_statement { format!("{text};") } else { format!("_ = {text};") }
    }

    fn declaration(&self, v: VarId, value: Option<&Expr>) -> String {
        let ty = &self.p.vars[v].ty;
        let name = &self.p.var_names[v];
        // Some types have no name.
        let shown = if value.is_some() && !matches!(ty, Type::Ref(_)) { self.p.var_ty(ty) } else { self.p.ty(ty) };
        match value {
            None => format!("{shown} {name}"),
            // It will only lead to places that last as long as the method.
            Some(e @ Expr { kind: Kind::Helper("NullRef", _), .. }) => format!("scoped {shown} {name} = ref {}", self.p.text(e)),
            Some(e) if matches!(ty, Type::Ref(_)) && self.is_readonly(e) => format!("{} {name} = ref {}", shown.replacen("ref ", "ref readonly ", 1), self.p.text(e)),
            Some(e) if matches!(ty, Type::Ref(_)) => format!("{shown} {name} = ref {}", self.p.text(e)),
            Some(e) => format!("{shown} {name} = {}", self.p.text(e)),
        }
    }

    /// Whether an address comes from a method that lets nobody write there.
    fn is_readonly(&self, e: &Expr) -> bool {
        let method = match &e.kind {
            Kind::Call(c) => &c.method,
            Kind::Property(p) => &p.method,
            _ => return false,
        };
        method.own.is_some_and(|m| readonly_result(self.p.a, m))
    }

    fn head(&mut self, text: String, e: &Expr, out: &mut Lines) {
        let places = self.places([e]);
        out.push(&text, places);
    }

    fn stmt(&mut self, s: &Stmt, out: &mut Lines) {
        let label = |t: u32| match t {
            u32::MAX => "label_end".to_string(),
            t if t & AGAIN != 0 => format!("label_{:x}_again", t & !AGAIN),
            t if t & INNER != 0 => format!("label_{:x}_try", t & !INNER),
            t => format!("label_{t:x}"),
        };
        match s {
            Stmt::Do(e) => {
                let text = self.action(e);
                self.head(text, e, out);
            }
            Stmt::Declare(v, value) => {
                let text = format!("{};", self.declaration(*v, value.as_ref()));
                let places = value.as_ref().filter(|e| e.kind != Kind::Default || e.at != 0).map(|e| self.places([e])).unwrap_or_default();
                out.push(&text, places);
            }
            Stmt::If(..) => self.conditional(s, "", out),
            Stmt::Loop(body) => {
                out.line("while (true)");
                self.block(body, out);
            }
            Stmt::While(c, body) => {
                let text = format!("while ({})", self.p.text(c));
                self.head(text, c, out);
                self.block(body, out);
            }
            Stmt::DoWhile(body, c) => {
                out.line("do");
                out.open();
                self.code(body, out);
                out.indent -= 1;
                let text = format!("}} while ({});", self.p.text(c));
                self.head(text, c, out);
            }
            Stmt::For(start, c, step, body) => {
                let first: Vec<String> = start
                    .iter()
                    .map(|e| match &e.kind {
                        Kind::Assign(p, value) if matches!(p.kind, Kind::Var(v) if self.p.in_for.is_some_and(|f| f.contains(&v))) => {
                            let Kind::Var(v) = p.kind else { unreachable!() };
                            self.declaration(v, Some(value))
                        }
                        _ => self.p.text(e),
                    })
                    .collect();
                let condition = c.as_ref().map(|c| self.p.text(c)).unwrap_or_default();
                let steps: Vec<String> = step.iter().map(|e| self.p.text(e)).collect();
                let places = self.places(start.iter().chain(c).chain(step));
                out.push(&format!("for ({}; {condition}; {})", first.join(", "), steps.join(", ")), places);
                self.block(body, out);
            }
            Stmt::Switch(e, sections) => self.switch(e, sections, out),
            Stmt::Try { .. } => self.protected(s, out),
            Stmt::Fixed(v, e, body) => {
                let text = format!("fixed ({} = {})", self.declaration(*v, None), self.p.text(e));
                self.p.is_unsafe.set(true);
                self.head(text, e, out);
                self.block(body, out);
            }
            Stmt::Foreach(v, e, body) => {
                let (e, before) = awaited(e);
                let (item, body) = match self.item_parts(*v, body) {
                    Some(parts) => (parts, &body[1..]),
                    None => (format!("{} {}", self.p.var_ty(&self.p.vars[*v].ty), self.p.var_names[*v]), &body[..]),
                };
                let text = format!("{before}foreach ({item} in {})", self.p.text(e));
                self.head(text, e, out);
                self.block(body, out);
            }
            Stmt::Using(v, e, body) => {
                let (e, before) = awaited(e);
                let text = match v {
                    Some(v) => format!("{before}using ({} = {})", self.declaration(*v, None), self.p.text(e)),
                    None => format!("{before}using ({})", self.p.text(e)),
                };
                self.head(text, e, out);
                self.block(body, out);
            }
            Stmt::Lock(e, body) => {
                let text = format!("lock ({})", self.p.text(e));
                self.head(text, e, out);
                self.block(body, out);
            }
            Stmt::Return(None, at) => out.push("return;", vec![self.addr + u64::from(*at)]),
            Stmt::Return(Some(e), at) => {
                let by_ref = if matches!(e.ty, Type::Ref(_)) { "ref " } else { "" };
                let text = format!("return {by_ref}{};", self.p.text(e));
                let mut places = self.places([e]);
                places.push(self.addr + u64::from(*at));
                out.push(&text, places);
            }
            Stmt::Throw(None, at) => out.push("throw;", vec![self.addr + u64::from(*at)]),
            Stmt::Throw(Some(e), at) => {
                let text = format!("throw {};", self.p.text(e));
                let mut places = self.places([e]);
                places.push(self.addr + u64::from(*at));
                out.push(&text, places);
            }
            Stmt::Local(l) => self.local(l, out),
            Stmt::Break => out.line("break;"),
            Stmt::Continue => out.line("continue;"),
            Stmt::Goto(t) => match self.cases.last().and_then(|c| c.get(t)) {
                Some(case) => out.line(&format!("goto {case};")),
                None => out.line(&format!("goto {};", label(*t))),
            },
            Stmt::Label(t) if self.cases.last().is_some_and(|c| c.contains_key(t)) => {}
            Stmt::Label(t) => {
                let indent = std::mem::replace(&mut out.indent, 0);
                out.line(&format!("{}{}:", "    ".repeat(indent.saturating_sub(1)), label(*t)));
                out.indent = indent;
            }
        }
    }

    /// A function inside the method.
    fn local(&mut self, l: &Lambda, out: &mut Lines) {
        let a = self.p.a;
        let m = &a.methods[l.method];
        let root = self.p.scope.method.unwrap_or(l.method);
        let signature = Hidden::signature(a, root, l.method);
        let own = MethodRef { owner: Type::Unknown, name: m.name.clone(), signature: signature.clone(), args: Vec::new(), own: Some(l.method) };
        let before = self.p.names.inside.replace(Some(l.method));
        let mut generics = m.generics[Hidden::first_generic(a, root, l.method).min(m.generics.len())..].to_vec();
        let (of_type, of_method) = Hidden::generics(a, root, l.method);
        generics.iter_mut().flat_map(|g| &mut g.constraints).for_each(|t| *t = t.with(&of_type, &of_method));
        let constraints = Declarer::constraints(a, &generics, 0, self.p);
        let generics = if generics.is_empty() { String::new() } else { format!("<{}>", generics.iter().map(|g| valid(&g.name)).collect::<Vec<_>>().join(", ")) };
        let params: Vec<String> = l
            .params
            .iter()
            .enumerate()
            .map(|(i, v)| match &self.p.vars[*v].ty {
                Type::Ref(t) => format!("{}{} {}", self.p.mode(&own, i), self.p.ty(t), self.p.var_names[*v]),
                t => format!("{} {}", self.p.ty(t), self.p.var_names[*v]),
            })
            .collect();
        let name = self.p.local_names.and_then(|n| n.get(&l.method)).cloned().unwrap_or_default();
        out.space();
        let word = if l.is_async { "async " } else { "" };
        out.push(&format!("{word}{} {name}{generics}({}){constraints}", self.p.ty(&signature.returns), params.join(", ")), vec![l.addr]);
        out.open();
        Writer::new(self.p, l.addr).code(&l.body, out);
        out.close("");
        self.p.names.inside.set(before);
    }

    fn conditional(&mut self, s: &Stmt, before: &str, out: &mut Lines) {
        let Stmt::If(c, yes, no) = s else { return };
        let text = format!("{before}if ({})", self.p.text(c));
        self.head(text, c, out);
        self.block(yes, out);
        match &no[..] {
            [] => {}
            [inner @ Stmt::If(..)] => self.conditional(inner, "else ", out),
            _ => {
                out.line("else");
                self.block(no, out);
            }
        }
    }

    fn switch(&mut self, e: &Expr, sections: &[Section], out: &mut Lines) {
        // The numbers of the sections can stand for texts.
        let (e, texts) = match &e.kind {
            Kind::Helper(TEXTS, args) => (&args[0], &args[1..]),
            _ => (e, &[][..]),
        };
        let text = format!("switch ({})", self.p.text(e));
        self.head(text, e, out);
        out.open();
        let named = |v: i64| match texts.get(v as usize) {
            Some(text) => self.p.text(text),
            None => self.p.text(&self.p.typer().to(Expr::int(v, 0), &e.ty)),
        };
        let places = jumps::entries(sections).into_iter().map(|(to, i)| (to, sections[i].values.first().map_or("default".to_string(), |v| format!("case {}", named(*v)))));
        let places = places.collect();
        let values: Vec<Vec<String>> = sections.iter().map(|s| s.values.iter().map(|v| named(*v)).collect()).collect();
        self.cases.push(places);
        for (s, values) in sections.iter().zip(values) {
            for v in values {
                out.line(&format!("case {v}:"));
            }
            if s.default {
                out.line("default:");
            }
            // Variables of one section are not those of another one.
            let declares = s.body.iter().any(|s| matches!(s, Stmt::Declare(..)));
            if declares {
                self.block(&s.body, out);
            } else {
                out.indent += 1;
                self.code(&s.body, out);
                out.indent -= 1;
            }
        }
        self.cases.pop();
        out.close("");
    }

    fn protected(&mut self, s: &Stmt, out: &mut Lines) {
        let Stmt::Try { body, catches, finally, fault } = s else { return };
        out.line("try");
        self.block(body, out);
        for c in catches {
            let ty = c.ty.as_ref().filter(|t| **t != Type::Object || c.var.is_some());
            // Only an exception can be thrown, so any object is one.
            let shown = ty.map(|t| if *t == Type::Object { "Exception".to_string() } else { self.p.ty(t) });
            if shown.as_deref() == Some("Exception") {
                self.p.names.spaces.borrow_mut().insert("System".into());
            }
            let mut text = match (shown, c.var) {
                (None, _) => "catch".to_string(),
                (Some(t), None) => format!("catch ({t})"),
                (Some(t), Some(v)) => format!("catch ({t} {})", self.p.var_names[v]),
            };
            let mut places = Vec::new();
            if let Some(w) = &c.when {
                text.push_str(&format!(" when ({})", self.p.text(w)));
                places = self.places([w]);
            }
            out.push(&text, places);
            self.block(&c.body, out);
        }
        if let Some(f) = finally {
            out.line("finally");
            self.block(f, out);
        }
        if let Some(f) = fault {
            // C# has no word for this one.
            out.line("catch");
            out.open();
            self.code(f, out);
            out.line("throw;");
            out.close("");
        }
    }
}
