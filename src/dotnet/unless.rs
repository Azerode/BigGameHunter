//! `x?.f()`: an object that is only looked into when there is one.

use super::made::skips;
use super::signature::Type;
use super::simplify::{uses_var, Simplifier};
use super::tree::*;
use super::Assembly;

/// The object that a chain of calls and members starts from.
fn root<'e>(a: &Assembly, e: &'e mut Expr) -> Option<&'e mut Expr> {
    let known = match &e.kind {
        Kind::Call(c) => c.object.as_ref().is_some_and(|o| !skips(a, o, c.direct)),
        Kind::Property(p) => p.object.as_ref().is_some_and(|o| !skips(a, o, p.direct)),
        Kind::Field(o, _) => o.is_some(),
        _ => false,
    };
    if !known || is_value_of(e) {
        return Some(e);
    }
    match &mut e.kind {
        Kind::Call(c) => root(a, c.object.as_mut()?),
        Kind::Property(p) => root(a, p.object.as_mut()?),
        Kind::Field(o, _) => root(a, o.as_mut()?),
        _ => None,
    }
}

/// The value inside something that can be without one.
fn is_value_of(e: &Expr) -> bool {
    matches!(&e.kind, Kind::Call(c) if c.method.name == "GetValueOrDefault" && c.args.is_empty())
}

impl Simplifier<'_, '_> {
    /// Whether a condition looks for a value inside a structure, and not for
    /// an object.
    fn is_optional(&self, v: VarId) -> bool {
        self.a.is(&self.vars[v].ty, "System", "Nullable`1")
    }

    /// The variable that a condition compares with nothing, and whether the
    /// condition is true when there is something.
    fn tested(&self, c: &Expr) -> Option<(VarId, bool)> {
        let var = |e: &Expr| if let Kind::Var(v) = e.kind { Some(v) } else { None };
        match &c.kind {
            Kind::Truth(e) => Some((var(e)?, true)),
            Kind::Not(e) => self.tested(e).map(|(v, set)| (v, !set)),
            Kind::Compare { test: test @ (Test::Eq | Test::Ne), left, right, .. } if right.kind == Kind::Null => Some((var(left)?, *test == Test::Ne)),
            Kind::Property(p) if p.method.name == "get_HasValue" => var(p.object.as_ref()?).filter(|v| self.is_optional(*v)).map(|v| (v, true)),
            _ => None,
        }
    }

    /// Puts the object in place of the variable: `v.f()` is `x?.f()`.
    fn access(&mut self, v: VarId, mut access: Expr, ty: Type) -> Option<Expr> {
        let optional = self.is_optional(v);
        let first = root(self.a, &mut access)?;
        let fits = match &first.kind {
            Kind::Var(w) => !optional && *w == v,
            Kind::Call(c) => optional && is_value_of(first) && matches!(c.object, Some(Expr { kind: Kind::Var(w), .. }) if w == v),
            _ => false,
        };
        if !fits {
            return None;
        }
        first.kind = Kind::Itself;
        // Something must follow, and it cannot look at the object again.
        if access.kind == Kind::Itself || uses_var(&access, v) {
            return None;
        }
        self.uses[v] -= 1;
        let at = access.at;
        let object = Expr::new(Kind::Var(v), self.vars[v].ty.clone(), at);
        Some(Expr::new(Kind::Unless(object.boxed(), access.boxed()), ty, at))
    }

    /// `x == null ? null : x.f()` is `x?.f()`.
    pub(super) fn unless_null(&mut self, value: &mut Expr) {
        let Kind::Choose(three) = &value.kind else { return };
        let [c, yes, no] = &**three;
        let Some((v, set)) = self.tested(c) else { return };
        let (some, none) = if set { (yes, no) } else { (no, yes) };
        if !matches!(none.kind, Kind::Null | Kind::Default) {
            return;
        }
        let is_optional = |t: &Type| self.a.is(t, "System", "Nullable`1");
        let inner = match &some.kind {
            Kind::New(m, args) if args.len() == 1 && is_optional(&m.owner) => args[0].clone(),
            _ if self.a.is_value(&some.ty) == Some(false) => some.clone(),
            _ => return,
        };
        let ty = some.ty.clone();
        if let Some(e) = self.access(v, inner, ty) {
            *value = e;
        }
    }

    /// `if (x != null) x.f();` is `x?.f();` when the compiler made the
    /// variable for it.
    pub(super) fn call_unless_null(&mut self, c: &Expr, when: bool, step: &Expr) -> Option<Expr> {
        let (v, set) = self.tested(c)?;
        if set != when || !self.is_slot(v) || self.defs[v] != 1 || self.uses[v] != 2 || !matches!(step.kind, Kind::Call(_)) {
            return None;
        }
        self.access(v, step.clone(), Type::Void)
    }
}
