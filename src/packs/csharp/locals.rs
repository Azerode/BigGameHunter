//! Where local variables are declared, and their names.

use super::hidden::local_name;
use super::names::{bare, valid};
use super::tuples::PARTS;
use crate::dotnet::signature::Type;
use crate::dotnet::tree::*;
use crate::dotnet::Assembly;
use std::collections::{BTreeSet, HashSet};

/// What some code does first with a variable.
#[derive(Clone, Copy, PartialEq, Debug)]
enum First {
    Nothing,
    /// It has a value after this code, whatever happens.
    Written,
    /// It can be read before.
    Read,
}

fn then(a: First, b: impl FnOnce() -> First) -> First {
    if a == First::Nothing { b() } else { a }
}

/// One of several paths.
fn either(all: impl IntoIterator<Item = First>) -> First {
    let all: Vec<First> = all.into_iter().collect();
    match () {
        _ if all.contains(&First::Read) => First::Read,
        _ if !all.is_empty() && all.iter().all(|f| *f == First::Written) => First::Written,
        _ => First::Nothing,
    }
}

/// A variable, and whether functions inside the method use it.
#[derive(Clone, Copy)]
struct Wanted {
    var: VarId,
    captured: bool,
}

fn in_expr(e: &Expr, v: Wanted) -> First {
    let is = |e: &Expr| e.kind == Kind::Var(v.var);
    match &e.kind {
        Kind::Var(w) if *w == v.var => First::Read,
        Kind::Given(p) if is(p) => First::Written,
        // It can use all that it shares with the code around it.
        Kind::Call(c) if v.captured && local_name(&c.method.name).is_some() => First::Read,
        // The lambda can run at once.
        Kind::Lambda(l) => {
            if in_code(&l.body, v) == First::Read {
                First::Read
            } else {
                First::Nothing
            }
        }
        Kind::Assign(place, value) if matches!(place.kind, Kind::Helper(PARTS, _)) => then(in_expr(value, v), || in_expr(place, v)),
        Kind::Both(a, b) if when_true(a, v) == First::Written => in_expr(a, v),
        Kind::Both(a, b) | Kind::Either(a, b) | Kind::OrElse(a, b) | Kind::Unless(a, b) => then(in_expr(a, v), || if in_expr(b, v) == First::Read { First::Read } else { First::Nothing }),
        Kind::Choose(three) => then(in_expr(&three[0], v), || either([in_expr(&three[1], v), in_expr(&three[2], v)])),
        _ => {
            let mut first = First::Nothing;
            for p in e.parts() {
                first = then(first, || in_expr(p, v));
            }
            match &e.kind {
                Kind::Assign(place, _) if is(place) => then(first, || First::Written),
                Kind::Compound { target, .. } | Kind::Step { target, .. } if is(target) => First::Read,
                _ => first,
            }
        }
    }
}

/// The same, once a condition is known to be true.
fn when_true(e: &Expr, v: Wanted) -> First {
    match &e.kind {
        Kind::Both(a, b) => then(when_true(a, v), || when_true(b, v)),
        _ => in_expr(e, v),
    }
}

fn in_code(code: &[Stmt], v: Wanted) -> First {
    let mut first = First::Nothing;
    for s in code {
        first = then(first, || in_stmt(s, v));
        if first != First::Nothing {
            return first;
        }
        if s.ends() {
            // Nothing after it matters.
            return First::Written;
        }
    }
    first
}

fn in_stmt(s: &Stmt, v: Wanted) -> First {
    // What runs only sometimes gives nothing for sure.
    let maybe = |f: First| if f == First::Read { First::Read } else { First::Nothing };
    match s {
        Stmt::If(c, yes, no) => then(in_expr(c, v), || either([then(when_true(c, v), || in_code(yes, v)), in_code(no, v)])),
        Stmt::While(c, body) => then(in_expr(c, v), || maybe(then(when_true(c, v), || in_code(body, v)))),
        Stmt::DoWhile(body, c) => then(maybe(in_code(body, v)), || maybe(in_expr(c, v))),
        Stmt::Loop(body) => maybe(in_code(body, v)),
        Stmt::For(start, c, step, body) => {
            let mut first = First::Nothing;
            for e in start.iter().chain(c) {
                first = then(first, || in_expr(e, v));
            }
            then(first, || maybe(either([in_code(body, v), either(step.iter().map(|e| in_expr(e, v)))])))
        }
        Stmt::Switch(e, sections) => then(in_expr(e, v), || {
            let all = either(sections.iter().map(|s| in_code(&s.body, v)));
            if sections.iter().any(|s| s.default) { all } else { maybe(all) }
        }),
        Stmt::Try { body, catches, finally, fault } => {
            let answers: Vec<First> = catches.iter().map(|c| then(c.when.as_ref().map_or(First::Nothing, |w| in_expr(w, v)), || in_code(&c.body, v))).collect();
            let all = either(std::iter::once(in_code(body, v)).chain(answers));
            let last = finally.iter().chain(fault).map(|f| in_code(f, v)).fold(First::Nothing, |a, b| then(a, || b));
            if all == First::Read || last == First::Read { First::Read } else { then(all, || last) }
        }
        Stmt::Fixed(_, e, body) | Stmt::Using(_, e, body) | Stmt::Lock(e, body) => then(in_expr(e, v), || in_code(body, v)),
        Stmt::Foreach(_, e, body) => then(in_expr(e, v), || maybe(in_code(body, v))),
        s => s.exprs().first().map_or(First::Nothing, |e| in_expr(e, v)),
    }
}

/// Whether a list gives its first value to a variable, whatever happened
/// before it.
pub fn starts_with(code: &[Stmt], v: VarId, vars: &[Var]) -> bool {
    in_code(code, Wanted { var: v, captured: vars[v].captured }) == First::Written
}

/// The variables of a statement, those inside included.
pub fn mentioned(s: &Stmt, out: &mut BTreeSet<VarId>) {
    s.walk(&mut |s| {
        s.exprs().into_iter().for_each(|e| mentioned_by(e, out));
        if let Stmt::Local(l) = s {
            mentioned_in(&l.body, out);
        }
        if let Stmt::Try { catches, .. } = s {
            out.extend(catches.iter().filter_map(|c| c.var));
        }
        if let Stmt::Fixed(v, ..) | Stmt::Declare(v, _) | Stmt::Foreach(v, ..) | Stmt::Using(Some(v), ..) = s {
            out.insert(*v);
        }
    });
}

pub fn mentioned_in(code: &[Stmt], out: &mut BTreeSet<VarId>) {
    code.iter().for_each(|s| mentioned(s, out));
}

fn mentioned_by(e: &Expr, out: &mut BTreeSet<VarId>) {
    e.walk(&mut |e| match &e.kind {
        Kind::Var(v) | Kind::Fresh(Some(v)) => drop(out.insert(*v)),
        Kind::Lambda(l) => mentioned_in(&l.body, out),
        _ => {}
    });
}

fn mentions(s: &Stmt, v: VarId) -> bool {
    let mut all = BTreeSet::new();
    mentioned(s, &mut all);
    all.contains(&v)
}

/// The variable that a statement only gives a value to.
fn given(s: &Stmt) -> Option<(VarId, &Expr)> {
    match s {
        Stmt::Do(Expr { kind: Kind::Assign(place, value), .. }) => if let Kind::Var(v) = place.kind { Some((v, value)) } else { None },
        _ => None,
    }
}

pub struct Places<'a> {
    /// Jumps make the order of the statements unreliable.
    pub jumps: bool,
    /// Variables declared by a `for`.
    pub in_for: BTreeSet<VarId>,
    pub vars: &'a [Var],
}

impl Places<'_> {
    fn wanted(&self, v: VarId) -> Wanted {
        Wanted { var: v, captured: self.vars[v].captured }
    }

    /// Declares a variable as close as possible to its first use.
    pub fn declare(&mut self, code: &mut Vec<Stmt>, v: VarId) {
        if self.vars[v].captured && self.declare_opened(code, v) {
            return;
        }
        let used: Vec<usize> = (0..code.len()).filter(|i| mentions(&code[*i], v)).collect();
        let Some(&first) = used.first() else { return };
        if !self.jumps && used.iter().all(|i| self.is_apart(&code[*i], v)) {
            for i in used {
                if let Stmt::For(start, ..) = &code[i] {
                    if start.iter().any(|e| matches!(&e.kind, Kind::Assign(p, _) if p.kind == Kind::Var(v))) {
                        self.in_for.insert(v);
                        continue;
                    }
                }
                for b in code[i].blocks_mut() {
                    self.declare(b, v);
                }
            }
            return;
        }
        self.declare_at(code, first, v);
    }

    /// Declares a variable that several methods share in the block where it
    /// starts to exist, since each turn of a loop has its own. Whether that
    /// block was found.
    fn declare_opened(&mut self, code: &mut Vec<Stmt>, v: VarId) -> bool {
        for s in code.iter_mut() {
            if let Stmt::Do(Expr { kind: Kind::Opens(all), .. }) = s {
                if let Some(i) = all.iter().position(|w| *w == v) {
                    all.remove(i);
                    if let Some(first) = code.iter().position(|s| mentions(s, v)) {
                        self.declare_at(code, first, v);
                    }
                    return true;
                }
            }
        }
        code.iter_mut().flat_map(Stmt::blocks_mut).any(|b| self.declare_opened(b, v))
    }

    /// Declares a variable in a list, where a statement uses it first.
    fn declare_at(&mut self, code: &mut Vec<Stmt>, first: usize, v: VarId) {
        let direct = given(&code[first]).is_some_and(|(w, value)| w == v && in_expr(value, self.wanted(v)) == First::Nothing);
        if direct && !self.jumps {
            let Stmt::Do(Expr { kind: Kind::Assign(_, value), .. }) = std::mem::replace(&mut code[first], Stmt::Break) else { unreachable!() };
            code[first] = Stmt::Declare(v, Some(*value));
            return;
        }
        let is_ref = matches!(self.vars[v].ty, Type::Ref(_));
        let known = !self.jumps && !is_ref && in_code(&code[first..], self.wanted(v)) == First::Written;
        let value = (!known).then(|| {
            let ty = self.vars[v].ty.clone();
            let kind = if is_ref { Kind::Helper("NullRef", Vec::new()) } else { Kind::Default };
            Expr::new(kind, ty, 0)
        });
        code.insert(if self.jumps { 0 } else { first }, Stmt::Declare(v, value));
    }

    /// Whether what a statement does with a variable does not depend on what
    /// comes before, and can have a variable of its own.
    fn is_apart(&self, s: &Stmt, v: VarId) -> bool {
        if let Stmt::For(start, c, step, body) = s {
            if start.iter().any(|e| matches!(&e.kind, Kind::Assign(p, value) if p.kind == Kind::Var(v) && in_expr(value, self.wanted(v)) == First::Nothing)) {
                return !matches!(self.vars[v].ty, Type::Ref(_));
            }
            let _ = (c, step, body);
        }
        let own = s.exprs().iter().any(|e| in_expr(e, self.wanted(v)) != First::Nothing || mentions_expr(e, v));
        !own && !s.blocks().is_empty() && s.blocks().iter().all(|b| in_code(b, self.wanted(v)) == First::Written || b.iter().filter(|s| mentions(s, v)).all(|s| self.is_apart(s, v)))
    }
}

/// How many times some code mentions a variable.
fn count(code: &[Stmt], v: VarId) -> usize {
    let mut n = 0;
    let mut all = |e: &Expr| {
        e.walk(&mut |e| match &e.kind {
            Kind::Var(w) if *w == v => n += 1,
            Kind::Lambda(l) => n += count(&l.body, v),
            _ => {}
        });
    };
    code.iter().for_each(|s| s.walk(&mut |s| s.exprs().into_iter().for_each(&mut all)));
    let mut inside = 0;
    code.iter().for_each(|s| {
        s.walk(&mut |s| {
            if let Stmt::Local(l) = s {
                inside += count(&l.body, v);
            }
        })
    });
    n + inside
}

/// The first mention of a variable in an expression, when it is the place that
/// a method fills.
fn filled_first(e: &mut Expr, v: VarId) -> Option<&mut Expr> {
    if matches!(&e.kind, Kind::Given(p) if p.kind == Kind::Var(v)) {
        let Kind::Given(p) = &mut e.kind else { unreachable!() };
        return Some(p);
    }
    if matches!(e.kind, Kind::Lambda(_)) || matches!(&e.kind, Kind::Assign(p, _) | Kind::Compound { target: p, .. } | Kind::Step { target: p, .. } if p.kind == Kind::Var(v)) {
        return None;
    }
    e.parts_mut().into_iter().find(|p| mentions_expr(p, v)).and_then(|p| filled_first(p, v))
}

/// `int n; f(out n);` is `f(out int n);`.
pub fn declare_inside(code: &mut Vec<Stmt>) {
    let mut i = code.len();
    while i > 0 {
        i -= 1;
        let Stmt::Declare(v, None) = code[i] else { continue };
        let Some(next) = (i + 1..code.len()).find(|n| !matches!(code[*n], Stmt::Declare(_, None))) else { continue };
        // The others only declare for themselves.
        let for_all = matches!(code[next], Stmt::Do(_) | Stmt::If(..) | Stmt::Declare(..) | Stmt::Return(..) | Stmt::Throw(..));
        let alone = for_all || matches!(code[next], Stmt::While(..) | Stmt::Switch(..) | Stmt::Foreach(..) | Stmt::Using(..) | Stmt::Lock(..)) && count(&code[next + 1..], v) == 0;
        if !alone {
            continue;
        }
        let once = count(&code[next..], v) == 1;
        if let Some(place) = code[next].exprs_mut().into_iter().next().and_then(|e| filled_first(e, v)) {
            place.kind = Kind::Fresh(Some(v).filter(|_| !once));
            code.remove(i);
        }
    }
    code.iter_mut().flat_map(Stmt::blocks_mut).for_each(declare_inside);
}

fn mentions_expr(e: &Expr, v: VarId) -> bool {
    let mut all = BTreeSet::new();
    mentioned_by(e, &mut all);
    all.contains(&v)
}

/// A name that tells what a variable contains.
pub fn natural(a: &Assembly, t: &Type) -> String {
    let name = match t {
        Type::Bool => "flag",
        Type::Char => "c",
        Type::Text => "text",
        Type::Object | Type::Dynamic | Type::Null | Type::Unknown => "obj",
        Type::Array(..) => "array",
        Type::Pointer(_) | Type::Function(_) => "ptr",
        Type::Ref(_) => "reference",
        Type::Var(_) | Type::MethodVar(_) => "val",
        Type::Named(id, _) => {
            let name = a.names_of(*id).1;
            if name.contains("__Anon") {
                return "item".into();
            }
            let name = valid(bare(name).0);
            if name.ends_with("Exception") {
                return "ex".into();
            }
            // Interfaces start with an I that says nothing here.
            let mut letters: Vec<char> = name.chars().filter(|c| *c != '_').collect();
            if letters.len() > 2 && letters[0] == 'I' && letters[1].is_uppercase() {
                letters.remove(0);
            }
            if letters.is_empty() {
                return "value".into();
            }
            // `XMLReader` gives `xmlReader`.
            let capitals = letters.iter().take_while(|c| c.is_uppercase()).count();
            let lower = if capitals > 1 && capitals < letters.len() { capitals - 1 } else { capitals };
            for l in &mut letters[..lower] {
                *l = l.to_lowercase().next().unwrap_or(*l);
            }
            return letters.into_iter().collect();
        }
        _ => "num",
    };
    name.to_string()
}

/// A name that nothing else has.
pub fn unique(wanted: &str, taken: &mut HashSet<String>) -> String {
    let mut name = valid(wanted);
    let mut n = 1;
    while name.starts_with('@') || taken.contains(&name) {
        n += 1;
        name = format!("{}{n}", valid(wanted).trim_start_matches('@'));
    }
    taken.insert(name.clone());
    name
}
