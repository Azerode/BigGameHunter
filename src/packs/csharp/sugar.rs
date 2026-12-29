//! Statements that the compiler replaces by others: `foreach`, `using` and
//! `lock`.

use super::body::all_uses;
use super::hidden::move_vars;
use crate::dotnet::signature::{Type, TypeId};
use crate::dotnet::tree::*;
use crate::dotnet::Assembly;

/// Around the list of a `foreach` or the value of a `using` that waits for
/// something at each step.
pub const AWAIT: &str = "await";

/// What an `await` waits for.
fn waited(e: &Expr) -> Option<&Expr> {
    if let Kind::Await(e) = &e.kind { Some(e) } else { None }
}

pub struct Sugar<'a, 'b, 'v> {
    pub a: &'a Assembly<'b>,
    pub vars: &'v mut Vec<Var>,
    /// How many times the method names each variable.
    pub times: Vec<usize>,
}

/// The variable that a statement gives a value to.
fn filled(s: &Stmt) -> Option<(VarId, &Expr)> {
    match s {
        Stmt::Do(Expr { kind: Kind::Assign(place, value), .. }) => if let Kind::Var(v) = place.kind { Some((v, value)) } else { None },
        _ => None,
    }
}

fn into_value(s: Stmt) -> Expr {
    match s {
        Stmt::Do(Expr { kind: Kind::Assign(_, value), .. }) => *value,
        _ => unreachable!("only for what `filled` found"),
    }
}

/// Whether some code gives the address of a variable to a method, or gives it
/// another value.
fn lends(code: &[Stmt], v: VarId) -> bool {
    let mut found = false;
    let mut look = |e: &Expr| {
        e.walk(&mut |e| {
            let args = match &e.kind {
                Kind::Call(c) => &c.args,
                Kind::New(_, args) => args,
                Kind::Assign(place, _) => {
                    found |= is_var(place, v);
                    return;
                }
                _ => return,
            };
            found |= args.iter().any(|a| matches!(&a.kind, Kind::Address(p) | Kind::Given(p) if is_var(p, v)));
        });
    };
    code.iter().for_each(|s| s.walk(&mut |s| s.exprs().into_iter().for_each(&mut look)));
    found
}

fn is_var(e: &Expr, v: VarId) -> bool {
    match &e.kind {
        Kind::Var(w) => *w == v,
        Kind::Address(e) | Kind::Cast(e) | Kind::Boxed(e) => is_var(e, v),
        _ => false,
    }
}

/// The object of a call to a method or property without arguments.
fn asked<'e>(e: &'e Expr, name: &str) -> Option<&'e Expr> {
    match &e.kind {
        Kind::Call(c) if c.method.name == name && c.args.is_empty() => c.object.as_ref(),
        Kind::Property(p) if p.name == name && p.args.is_empty() => p.object.as_ref(),
        _ => None,
    }
}

/// How many times some code names a variable.
fn count(code: &[Stmt], v: VarId) -> usize {
    let mut all = Vec::new();
    code.iter().for_each(|s| all_uses(s, &mut all));
    all.iter().filter(|w| **w == v).count()
}

/// Whether some code changes a variable, or could through its address.
fn changes(code: &[Stmt], v: VarId) -> bool {
    let mut found = false;
    let mut look = |e: &Expr| {
        found |= match &e.kind {
            Kind::Assign(place, _) | Kind::Compound { target: place, .. } | Kind::Step { target: place, .. } => root(place) == Some(v),
            Kind::Address(place) | Kind::Given(place) => root(place) == Some(v),
            _ => false,
        }
    };
    for s in code {
        s.walk(&mut |s| s.exprs().into_iter().for_each(|e| e.walk(&mut look)));
    }
    lambdas(code, &mut |l| found |= changes(&l.body, v));
    found
}

/// The variable that contains a place.
fn root(e: &Expr) -> Option<VarId> {
    match &e.kind {
        Kind::Var(v) => Some(*v),
        Kind::Field(Some(e), _) => root(e),
        _ => None,
    }
}

/// Replaces the only expression that `is` recognises, when it is read as a
/// value and not in another function.
fn replace_one(code: &mut [Stmt], is: &dyn Fn(&Expr) -> bool, by: Expr) -> bool {
    let mut count = 0;
    let mut wrong = false;
    let mut look = |e: &Expr| {
        count += usize::from(is(e));
        wrong |= match &e.kind {
            Kind::Assign(place, _) | Kind::Compound { target: place, .. } | Kind::Step { target: place, .. } | Kind::Address(place) | Kind::Given(place) => is(place),
            _ => false,
        };
    };
    for s in code.iter() {
        s.walk(&mut |s| s.exprs().into_iter().for_each(|e| e.walk(&mut look)));
    }
    if count != 1 || wrong {
        return false;
    }
    fn go(e: &mut Expr, is: &dyn Fn(&Expr) -> bool, by: &Expr) {
        if is(e) {
            *e = by.clone();
            return;
        }
        e.parts_mut().into_iter().for_each(|p| go(p, is, by));
    }
    fn all(code: &mut [Stmt], is: &dyn Fn(&Expr) -> bool, by: &Expr) {
        for s in code {
            s.exprs_mut().into_iter().for_each(|e| go(e, is, by));
            s.blocks_mut().into_iter().for_each(|b| all(b, is, by));
        }
    }
    all(code, is, &by);
    true
}

/// Uses another variable instead of one.
fn rename(code: &mut [Stmt], from: VarId, to: VarId) {
    for s in code {
        s.exprs_mut().into_iter().for_each(|e| move_vars(e, &|v| if v == from { to } else { v }));
        s.blocks_mut().into_iter().for_each(|b| rename(b, from, to));
    }
}

/// Gives `flag` and the object to `Monitor.Enter`.
fn enters(s: &Stmt) -> Option<&[Expr]> {
    match s {
        Stmt::Do(Expr { kind: Kind::Call(c), .. }) if c.method.name == "Enter" && c.object.is_none() && matches!(c.args.len(), 1 | 2) => Some(&c.args),
        _ => None,
    }
}

impl Sugar<'_, '_, '_> {
    /// Rewrites the statements of a list, from the inside.
    pub fn list(&mut self, code: &mut Vec<Stmt>) {
        code.iter_mut().flat_map(Stmt::blocks_mut).for_each(|b| self.list(b));
        let mut i = 0;
        while i < code.len() {
            // The rule gives where to look next, since a new statement can be
            // the start of another one.
            let changed = self.using(code, i) || self.lock(code, i) || self.array(code, i) || self.bare_loop(code, i);
            if !changed {
                i += 1;
            }
        }
    }

    /// `r = value; try { … } finally { if (r != null) r.Dispose(); }`
    fn using(&mut self, code: &mut Vec<Stmt>, i: usize) -> bool {
        let Some((r, value)) = code.get(i).and_then(filled) else { return false };
        let Some(Stmt::Try { body, catches, finally: Some(finally), fault: None }) = code.get(i + 1) else { return false };
        if !catches.is_empty() || matches!(value.kind, Kind::Null | Kind::Default) || changes(body, r) && self.a.is_value(&self.vars[r].ty) != Some(true) {
            return false;
        }
        // `using` does not let others change its variable.
        let waits = self.disposes(finally, r, true);
        if !waits && !self.disposes(finally, r, false) || lends(body, r) {
            return false;
        }
        let here = count(&code[i..i + 2], r);
        let walks = asked(value, if waits { "GetAsyncEnumerator" } else { "GetEnumerator" }).is_some();
        let r = match () {
            _ if here == self.times[r] => r,
            // Compilers use one variable for several loops. Once freed, nobody
            // reads it before it has another value.
            _ if walks && self.a.is_value(&self.vars[r].ty) == Some(true) && !self.vars[r].captured && self.vars[r].name.is_none() => {
                self.vars.push(self.vars[r].clone());
                self.times[r] -= here;
                self.times.push(here);
                let new = self.vars.len() - 1;
                rename(&mut code[i..i + 2], r, new);
                new
            }
            _ => return false,
        };
        let Stmt::Try { body, .. } = code.remove(i + 1) else { unreachable!() };
        let value = into_value(std::mem::replace(&mut code[i], Stmt::Break));
        code[i] = match self.each(r, value, body, waits) {
            Ok(s) => s,
            Err((value, body)) => {
                let named = count(&body, r) > 0;
                let (ty, at) = (value.ty.clone(), value.at);
                let value = if waits { Expr::new(Kind::Helper(AWAIT, vec![value]), ty, at) } else { value };
                Stmt::Using(named.then_some(r), value, body)
            }
        };
        true
    }

    /// Whether some code only frees a variable, and `waits` for that.
    fn disposes(&self, code: &[Stmt], r: VarId, waits: bool) -> bool {
        let freed = |e: &Expr, v: VarId| match waited(e).filter(|_| waits) {
            Some(e) => asked(e, "DisposeAsync").is_some_and(|o| is_var(o, v)),
            None => !waits && asked(e, "Dispose").is_some_and(|o| is_var(o, v)),
        };
        let frees = |s: &Stmt, v: VarId| matches!(s, Stmt::Do(e) if freed(e, v));
        let tested = |s: &Stmt, v: VarId| match s {
            Stmt::If(c, yes, no) if no.is_empty() => {
                let is_set = match &c.kind {
                    Kind::Truth(e) => is_var(e, v),
                    Kind::Compare { test: Test::Ne, left, right, .. } => is_var(left, v) && right.kind == Kind::Null,
                    _ => false,
                };
                is_set && matches!(&yes[..], [s] if frees(s, v))
            }
            _ => false,
        };
        match code {
            [s] if frees(s, r) && self.a.is_value(&self.vars[r].ty) == Some(true) || tested(s, r) => true,
            // `if (r is IDisposable d) d.Dispose()`, for old collections.
            [first, s] => {
                filled(first).is_some_and(|(d, value)| matches!(&value.kind, Kind::As(e) if is_var(e, r)) && tested(s, d))
            }
            _ => false,
        }
    }

    /// A loop on the values that an object gives one by one. Gives its parts
    /// back when it is something else.
    fn each(&mut self, r: VarId, value: Expr, mut body: Vec<Stmt>, waits: bool) -> Result<Stmt, (Expr, Vec<Stmt>)> {
        let steps = |c: &Expr| match waited(c).filter(|_| waits) {
            Some(c) => asked(c, "MoveNextAsync").is_some_and(|o| is_var(o, r)),
            None => !waits && asked(c, "MoveNext").is_some_and(|o| is_var(o, r)),
        };
        // The other one can receive what cancels the loop.
        let is_start = match &value.kind {
            Kind::Call(c) if waits => c.method.name == "GetAsyncEnumerator" && c.object.is_some() && matches!(&c.args[..], [] | [Expr { kind: Kind::Default, .. }]),
            _ => !waits && asked(&value, "GetEnumerator").is_some(),
        };
        let is_loop = match &body[..] {
            [Stmt::While(c, _)] => steps(c),
            [Stmt::If(c, yes, no)] => steps(c) && no.is_empty() && ends(yes) && !breaks(yes),
            _ => false,
        };
        if !is_loop || !is_start || self.vars[r].captured || count(&body, r) != 2 {
            return Err((value, body));
        }
        let current = |e: &Expr| asked(e, "Current").or(asked(e, "get_Current")).is_some_and(|o| is_var(o, r));
        let mut ty = None;
        body[0].blocks()[0].iter().for_each(|s| s.walk(&mut |s| s.exprs().into_iter().for_each(|e| e.walk(&mut |e| if current(e) { ty = Some(e.ty.clone()) }))));
        let Some(ty) = ty else { return Err((value, body)) };
        let mut inside = std::mem::take(body[0].blocks_mut().swap_remove(0));
        let Some(v) = self.item(&mut inside, &current, ty) else {
            *body[0].blocks_mut().swap_remove(0) = inside;
            return Err((value, body));
        };
        let at = value.at;
        let (list, owner) = match value.kind {
            Kind::Call(c) => (c.object.unwrap(), c.method.owner),
            _ => unreachable!("`asked` found it"),
        };
        let list = self.as_owner(list, owner, at);
        let ty = list.ty.clone();
        Ok(Stmt::Foreach(v, if waits { Expr::new(Kind::Helper(AWAIT, vec![list]), ty, at) } else { list }, inside))
    }

    /// The method of an interface is not always the one that `foreach` would
    /// take in the class of the object.
    fn as_owner(&self, list: Expr, owner: Type, at: u32) -> Expr {
        let list = if let Kind::Address(inner) = list.kind { *inner } else { list };
        let is_interface = |t: &Type| match t {
            Type::Named(TypeId::Own(i), _) => self.a.is_interface(*i),
            Type::Named(id, _) => {
                let name = self.a.names_of(*id).1;
                name.starts_with('I') && name[1..].starts_with(char::is_uppercase)
            }
            _ => false,
        };
        if is_interface(&owner) && !is_interface(&list.ty) && !matches!(list.ty, Type::Array(..)) { Expr::new(Kind::Cast(list.boxed()), owner, at) } else { list }
    }

    /// The variable of the loop, once its body no longer reads the value
    /// itself. `current` recognises the value.
    fn item(&mut self, body: &mut Vec<Stmt>, current: &dyn Fn(&Expr) -> bool, ty: Type) -> Option<VarId> {
        let first = body.iter().position(|s| !matches!(s, Stmt::Do(Expr { kind: Kind::Opens(_), .. }))).unwrap_or(0);
        if let Some((v, value)) = body.get(first).and_then(filled) {
            let inner = if let Kind::Cast(e) = &value.kind { e } else { value };
            let own = matches!(self.vars[v].origin, Origin::Local(_) | Origin::Slot);
            if own && current(inner) && value.ty == self.vars[v].ty && count(body, v) == self.times[v] && !changes(&body[first + 1..], v) {
                body.remove(first);
                return Some(v);
            }
        }
        let v = self.vars.len();
        if let Some(Stmt::Do(e)) = body.get(first) {
            // Nothing reads the value.
            if current(e) {
                body.remove(first);
                self.add(ty, 1);
                return Some(v);
            }
        }
        let by = Expr::new(Kind::Var(v), ty.clone(), 0);
        if !replace_one(body, current, by) {
            return None;
        }
        self.add(ty, 2);
        Some(v)
    }

    fn add(&mut self, ty: Type, times: usize) {
        self.vars.push(Var { origin: Origin::Slot, ty, shared: false, pinned: false, captured: false, temporary: false, name: None, names: Vec::new() });
        self.times.push(times);
    }

    /// `e = list.GetEnumerator(); while (e.MoveNext()) …`, when nothing frees `e`.
    fn bare_loop(&mut self, code: &mut Vec<Stmt>, i: usize) -> bool {
        let Some((r, _)) = code.get(i).and_then(filled) else { return false };
        if !matches!(code.get(i + 1), Some(Stmt::While(..))) || count(&code[i..i + 2], r) != self.times[r] || self.a.is_value(&self.vars[r].ty) != Some(true) {
            return false;
        }
        let body = vec![code.remove(i + 1)];
        let value = into_value(std::mem::replace(&mut code[i], Stmt::Break));
        match self.each(r, value, body, false) {
            Ok(s) => {
                code[i] = s;
                true
            }
            Err((value, mut body)) => {
                let place = Expr::new(Kind::Var(r), self.vars[r].ty.clone(), value.at);
                let (ty, at) = (place.ty.clone(), value.at);
                code[i] = Stmt::Do(Expr::new(Kind::Assign(place.boxed(), value.boxed()), ty, at));
                code.insert(i + 1, body.remove(0));
                false
            }
        }
    }

    /// `a = list; for (i = 0; i < a.Length; i++) { x = a[i]; … }`
    fn array(&mut self, code: &mut Vec<Stmt>, i: usize) -> bool {
        let Some((a, _)) = code.get(i).and_then(filled) else { return false };
        let Some(Stmt::For(start, Some(c), step, body)) = code.get(i + 1) else { return false };
        let ([Expr { kind: Kind::Assign(n, zero), .. }], [Expr { kind: Kind::Step { up: true, target, .. }, .. }]) = (&start[..], &step[..]) else { return false };
        let Kind::Var(n) = n.kind else { return false };
        let is_end = |e: &Expr| match &if let Kind::Convert { from, .. } = &e.kind { from } else { e }.kind {
            Kind::Length(e) => is_var(e, a),
            _ => asked(e, "Length").is_some_and(|o| is_var(o, a)),
        };
        let counts = matches!(&c.kind, Kind::Compare { test: Test::Lt, left, right, .. } if is_var(left, n) && is_end(right));
        let made = |v: VarId| matches!(self.vars[v].origin, Origin::Local(_) | Origin::Slot) && !self.vars[v].captured;
        if zero.kind != Kind::Int(0) || !is_var(target, n) || !counts || !made(a) || !made(n) || self.vars[a].name.is_some() || self.vars[n].name.is_some() {
            return false;
        }
        // The list, its length and its element, and nothing else.
        if self.times[a] != 3 || self.times[n] != 4 || count(body, a) != 1 || count(body, n) != 1 {
            return false;
        }
        let element = |e: &Expr| -> bool {
            let index = |all: &[Expr]| matches!(all, [e] if is_var(e, n));
            match &e.kind {
                Kind::Element(list, all) => is_var(list, a) && index(all),
                Kind::Property(p) => p.object.as_ref().is_some_and(|o| is_var(o, a)) && index(&p.args) && !matches!(p.method.signature.returns, Type::Ref(_)),
                Kind::Deref(e) => matches!(&e.kind, Kind::Property(p) if p.object.as_ref().is_some_and(|o| is_var(o, a)) && index(&p.args)),
                _ => false,
            }
        };
        let mut ty = None;
        body.iter().for_each(|s| s.walk(&mut |s| s.exprs().into_iter().for_each(|e| e.walk(&mut |e| if element(e) { ty = Some(e.ty.clone()) }))));
        let Some(ty) = ty else { return false };
        let mut body = body.clone();
        let Some(v) = self.item(&mut body, &element, ty) else { return false };
        code.remove(i + 1);
        let list = into_value(std::mem::replace(&mut code[i], Stmt::Break));
        code[i] = Stmt::Foreach(v, list, body);
        true
    }

    /// `o = value; taken = false; try { Monitor.Enter(o, ref taken); … }
    /// finally { if (taken) Monitor.Exit(o); }`, and the older form where
    /// `Monitor.Enter(o)` comes before the `try`.
    fn lock(&mut self, code: &mut Vec<Stmt>, i: usize) -> bool {
        let exits = |s: &Stmt, o: VarId| matches!(s, Stmt::Do(Expr { kind: Kind::Call(c), .. }) if c.method.name == "Exit" && matches!(&c.args[..], [e] if is_var(e, o)));
        let Some((o, _)) = code.get(i).and_then(filled) else { return false };
        // The new form.
        let flag = code.get(i + 1).and_then(filled).filter(|f| matches!(f.1.kind, Kind::Int(0) | Kind::Default)).map(|f| f.0);
        let size = if flag.is_some() { 3 } else { 2 };
        let entered = flag.is_none().then(|| code.get(i + 1).and_then(enters)).flatten().is_some_and(|a| matches!(a, [e] if is_var(e, o)));
        let size = if entered { 3 } else { size };
        let Some(Stmt::Try { body, catches, finally: Some(finally), fault: None }) = code.get(i + size - 1) else { return false };
        if !catches.is_empty() || count(&code[i..i + size], o) != self.times[o] || count(&code[i..i + size], o) != 3 {
            return false;
        }
        let first = if entered {
            matches!(&finally[..], [s] if exits(s, o)).then_some(0)
        } else {
            let Some(flag) = flag else { return false };
            let takes = body.first().and_then(enters).is_some_and(|a| matches!(a, [e, f] if is_var(e, o) && is_var(f, flag)));
            let frees = matches!(&finally[..], [Stmt::If(c, yes, no)] if no.is_empty() && is_var(c, flag) && matches!(&yes[..], [s] if exits(s, o)));
            // Several locks can share the flag, which each sets first.
            (takes && frees && count(&code[i..i + size], flag) == 3).then_some(1)
        };
        let Some(first) = first else { return false };
        let Stmt::Try { mut body, .. } = code.remove(i + size - 1) else { unreachable!() };
        code.drain(i + 1..i + size - 1);
        body.drain(..first);
        let value = into_value(std::mem::replace(&mut code[i], Stmt::Break));
        code[i] = Stmt::Lock(value, body);
        true
    }
}
