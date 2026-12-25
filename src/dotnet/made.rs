//! Objects that the code makes in several steps, which one expression of the
//! source describes: `new T { A = 1 }`, `new List<int> { 1, 2 }`,
//! `old with { A = 1 }` and `$"{value} text"`.

use super::lift::Lifted;
use super::signature::Type;
use super::simplify::{as_kept, filled, same, uses_var, Simplifier};
use super::tree::*;
use super::{Assembly, MethodRef};
use std::collections::{BTreeMap, BTreeSet};

/// The method that copies a record.
pub const CLONE: &str = "<Clone>$";

/// A part of a list of statements that makes one object.
struct Group {
    /// The statement that starts it, and the one after its last step.
    first: usize,
    next: usize,
    value: Expr,
}

fn is_var(e: &Expr, v: VarId) -> bool {
    match &e.kind {
        Kind::Var(w) => *w == v,
        Kind::Address(e) => is_var(e, v),
        _ => false,
    }
}

/// Whether a place is the variable, or something that it contains.
fn starts_at(a: &Assembly, e: &Expr, v: VarId) -> bool {
    match &e.kind {
        Kind::Field(Some(o), _) => starts_at(a, o, v),
        Kind::Property(p) => p.object.as_ref().is_some_and(|o| starts_at(a, o, v) && !skips(a, o, p.direct)) && !p.args.iter().any(|a| uses_var(a, v)),
        Kind::Address(e) => starts_at(a, e, v),
        _ => is_var(e, v),
    }
}

/// Whether a call goes to the method of a base class, although the object has
/// its own.
pub(super) fn skips(a: &Assembly, object: &Expr, direct: bool) -> bool {
    direct && a.is_value(&object.ty) != Some(true)
}

/// Puts `Itself` in place of the variable.
fn itself(e: &mut Expr, v: VarId) {
    if is_var(e, v) {
        e.kind = Kind::Itself;
        return;
    }
    if let Kind::Assign(place, _) = &mut e.kind {
        itself(place, v);
    }
    e.parts_mut().into_iter().for_each(|p| itself(p, v));
}

/// How many times an expression mentions the variable. What fills it whole
/// does not count.
fn count(e: &Expr, v: VarId) -> u32 {
    let mut n = 0;
    e.walk(&mut |e| n += u32::from(e.kind == Kind::Var(v)));
    n - u32::from(filled(e).is_some_and(|f| f.0 == v))
}

/// Whether an object is a list that accepts its content between braces.
fn is_list(a: &Assembly, ty: &Type) -> bool {
    let mut ty = ty.clone();
    for _ in 0..50 {
        let Some(def) = a.own(&ty) else {
            return !matches!(ty, Type::Object);
        };
        if def.interfaces.iter().any(|i| matches!(i, Type::Named(id, _) if a.names_of(*id).1.starts_with("IEnumerable"))) {
            return true;
        }
        let Some(base) = &def.base else { return false };
        ty = base.clone();
    }
    false
}

/// Whether some steps can be between the same braces: values of members, or
/// the content of a list.
fn fits(items: &[Expr], new: &Expr) -> bool {
    let adds = |e: &Expr| matches!(&e.kind, Kind::Call(c) if matches!(c.object, Some(Expr { kind: Kind::Itself, .. })));
    items.first().is_none_or(|first| adds(first) == adds(new))
}

impl Simplifier<'_, '_> {
    /// A step that completes the object of a variable, as it is written
    /// between braces.
    fn step_of(&self, e: &Expr, v: VarId) -> Option<Expr> {
        // What `Add` returns goes to a slot that nothing reads.
        let e = match filled(e) {
            Some((s, value)) if self.is_slot(s) && self.uses[s] == 0 => value,
            _ => e,
        };
        let good = match &e.kind {
            Kind::Assign(place, value) => {
                let is_event = matches!(&place.kind, Kind::Property(p) if p.method.name.starts_with("add_") || p.method.name.starts_with("remove_"));
                matches!(place.kind, Kind::Field(..) | Kind::Property(_)) && !is_event && starts_at(self.a, place, v) && !uses_var(value, v)
            }
            Kind::Call(c) => c.method.name == "Add" && !c.args.is_empty() && !c.args.iter().any(|a| uses_var(a, v)) && c.object.as_ref().is_some_and(|o| starts_at(self.a, o, v) && !skips(self.a, o, c.direct) && is_list(self.a, &o.ty)),
            _ => false,
        };
        if !good || count(e, v) != 1 {
            return None;
        }
        let mut e = e.clone();
        itself(&mut e, v);
        Some(e)
    }

    /// `s = new T(); s.A = 1` is `s = new T { A = 1 }`.
    pub(super) fn complete(&mut self, out: &mut [Expr], last: &Expr) -> bool {
        let Some((v, value)) = out.last().and_then(filled) else { return false };
        let starts = match &value.kind {
            Kind::New(m, args) => !matches!(args.last(), Some(Expr { kind: Kind::Function(..) | Kind::Lambda(_), .. })) || !self.a.own(&m.owner).is_some_and(|d| d.base.is_none()),
            Kind::Call(c) => c.method.name == CLONE,
            Kind::Filled(..) => true,
            _ => false,
        };
        if !starts || !self.is_slot(v) || self.defs[v] != 1 || self.uses[v] < 2 {
            return false;
        }
        let Some(item) = self.step_of(last, v) else { return false };
        if matches!(&value.kind, Kind::Filled(_, items) if !fits(items, &item)) {
            return false;
        }
        let Some(Kind::Assign(_, value)) = out.last_mut().map(|e| &mut e.kind) else { return false };
        add(value, item);
        if let Some((s, _)) = filled(last).filter(|(s, _)| self.is_slot(*s)) {
            self.defs[s] = self.defs[s].saturating_sub(1);
        }
        self.uses[v] -= 1;
        true
    }

    /// Structures are made in a variable, step by step. Whether something
    /// changed.
    pub(super) fn structures(&mut self, lifted: &mut Lifted, regions: &BTreeMap<u32, Vec<usize>>) -> bool {
        let starts: Vec<(u32, VarId)> = lifted.blocks.iter().flat_map(|(at, b)| b.stmts.iter().filter_map(|e| Some((*at, filled(e)?.0)))).filter(|(_, v)| self.can_be_made(*v)).collect();
        let mut changed = false;
        for (at, v) in starts {
            while self.structure(lifted, regions, at, v) {
                changed = true;
            }
        }
        if changed {
            self.recount(lifted);
        }
        changed
    }

    /// Whether a variable can be the place where a structure is made.
    fn can_be_made(&self, v: VarId) -> bool {
        let var = &self.vars[v];
        matches!(var.origin, Origin::Local(_)) && !var.captured && var.shared && self.a.is_value(&var.ty) == Some(true)
    }

    fn structure(&mut self, lifted: &mut Lifted, regions: &BTreeMap<u32, Vec<usize>>, at: u32, v: VarId) -> bool {
        let b = &lifted.blocks[&at];
        let group = (0..b.stmts.len()).find_map(|i| {
            let (_, value) = filled(&b.stmts[i]).filter(|f| f.0 == v)?;
            self.group(&b.stmts, b.end.expr(), i, v, value)
        });
        let Some(g) = group.filter(|g| is_over(self.a, lifted, regions, at, g.next, v)) else { return false };
        // What a text and its reader both receive was in a variable for that.
        if let (Kind::Interpolated(_), Some((_, Expr { kind: Kind::New(_, args), .. }))) = (&g.value.kind, filled(&b.stmts[g.first])) {
            for w in args.iter().filter_map(|a| if let Kind::Var(w) = a.kind { Some(w) } else { None }) {
                if !self.vars[w].shared && self.defs[w] == 1 && self.uses[w] == 2 && matches!(self.vars[w].origin, Origin::Local(_)) {
                    self.vars[w].origin = Origin::Slot;
                }
            }
        }
        let b = lifted.blocks.get_mut(&at).unwrap();
        let slot = self.vars.len();
        let (ty, from) = (g.value.ty.clone(), g.value.at);
        self.vars.push(Var { origin: Origin::Slot, ty: ty.clone(), shared: false, pinned: false, captured: false, temporary: true, name: None, names: Vec::new() });
        self.uses.push(1);
        self.defs.push(1);
        let by = Expr::new(Kind::Var(slot), ty.clone(), from);
        let target = if g.next < b.stmts.len() { &mut b.stmts[g.next] } else { b.end.expr_mut().unwrap() };
        read(target, v, &by);
        b.stmts[g.first] = Expr::new(Kind::Assign(by.boxed(), g.value.boxed()), ty, from);
        b.stmts.drain(g.first + 1..g.next);
        true
    }

    /// Only `with` can give some members of a structure another value.
    pub(super) fn copied_with(&mut self, lifted: &mut Lifted) {
        for b in lifted.blocks.values_mut() {
            let mut out: Vec<Expr> = Vec::with_capacity(b.stmts.len());
            for e in std::mem::take(&mut b.stmts) {
                let Some((v, ty, item)) = self.only_first(&e) else {
                    out.push(e);
                    continue;
                };
                if let Some(Kind::Assign(place, value)) = out.last_mut().map(|e| &mut e.kind) {
                    let is_new = matches!(&value.kind, Kind::New(..) | Kind::Default) || matches!(&value.kind, Kind::Filled(_, items) if fits(items, &item));
                    if place.kind == Kind::Var(v) && is_new {
                        add(value, item);
                        continue;
                    }
                }
                let object = Expr::new(Kind::Var(v), ty.clone(), e.at);
                let value = Expr::new(Kind::Filled(object.clone().boxed(), vec![item]), ty.clone(), e.at);
                out.push(Expr::new(Kind::Assign(object.boxed(), value.boxed()), ty, e.at));
            }
            b.stmts = out;
        }
    }

    /// The variable and the step of a statement that sets such a member.
    fn only_first(&self, e: &Expr) -> Option<(VarId, Type, Expr)> {
        let Kind::Assign(place, _) = &e.kind else { return None };
        let Kind::Property(p) = &place.kind else { return None };
        let Some(Expr { kind: Kind::Var(v), ty, .. }) = &p.object else { return None };
        let var = &self.vars[*v];
        let fits = self.is_only_first(&p.method) && matches!(var.origin, Origin::Local(_) | Origin::Param(_)) && self.a.is_value(&var.ty) == Some(true);
        self.step_of(e, *v).filter(|_| fits).map(|item| (*v, ty.clone(), item))
    }

    /// Whether a member only takes a value when its object is made.
    fn is_only_first(&self, m: &MethodRef) -> bool {
        m.signature.marks.iter().any(|t| self.a.names_of(*t).1 == "IsExternalInit")
    }

    /// `v = f(); v.g()` is `f().g()` when the variable then takes another value:
    /// it was only there to have a place for a structure.
    pub(super) fn passing(&mut self, lifted: &mut Lifted, regions: &BTreeMap<u32, Vec<usize>>) -> bool {
        let mut changed = false;
        let all: Vec<u32> = lifted.blocks.keys().copied().collect();
        for at in all {
            let mut i = 0;
            while i < lifted.blocks[&at].stmts.len() {
                let b = &lifted.blocks[&at];
                let next = b.stmts.get(i + 1).or(b.end.expr());
                let var = filled(&b.stmts[i]).filter(|(v, value)| self.can_be_made(*v) && self.defs[*v] > 1 && !matches!(value.kind, Kind::Var(_) | Kind::Field(..) | Kind::Element(..) | Kind::Deref(_) | Kind::Default) && !uses_var(value, *v));
                let Some((v, _)) = var.filter(|(v, _)| next.is_some_and(|e| count(e, *v) == 1 && is_object(e, *v))) else {
                    i += 1;
                    continue;
                };
                if is_over(self.a, lifted, regions, at, i + 1, v) {
                    let slot = self.vars.len();
                    self.vars.push(Var { origin: Origin::Slot, shared: false, temporary: true, name: None, ..self.vars[v].clone() });
                    self.uses.push(1);
                    self.defs.push(1);
                    let b = lifted.blocks.get_mut(&at).unwrap();
                    let by = Expr::new(Kind::Var(slot), self.vars[v].ty.clone(), b.stmts[i].at);
                    let target = if i + 1 < b.stmts.len() { &mut b.stmts[i + 1] } else { b.end.expr_mut().unwrap() };
                    read(target, v, &by);
                    if let Kind::Assign(place, value) = &mut b.stmts[i].kind {
                        **place = by;
                        **value = as_kept(&self.vars[slot].ty, std::mem::replace(value, Expr::int(0, 0)));
                    }
                    changed = true;
                }
                i += 1;
            }
        }
        if changed {
            self.recount(lifted);
        }
        changed
    }

    /// The steps that follow the start of a structure, when the next statement
    /// then reads it once.
    fn group(&self, stmts: &[Expr], end: Option<&Expr>, first: usize, v: VarId, value: &Expr) -> Option<Group> {
        let is_text = matches!(&self.vars[v].ty, Type::Named(id, _) if self.a.names_of(*id).1.ends_with("InterpolatedStringHandler"));
        let mut next = first + 1;
        if is_text {
            // The number of characters and of values, then what the method
            // that reads the text gives.
            let Kind::New(_, args) = &value.kind else { return None };
            let more = args.get(2..)?;
            let mut pieces = Vec::new();
            while let Some(p) = stmts.get(next).and_then(|e| piece(e, v)) {
                pieces.push(p);
                next += 1;
            }
            let target = stmts.get(next).or(end)?;
            let mut ends = false;
            target.walk(&mut |e| ends |= more.is_empty() && is_text_of(e, v) || takes_text(e, v, more));
            return (ends && count(target, v) == 1).then(|| Group { first, next, value: Expr::new(Kind::Interpolated(pieces), Type::Text, value.at) });
        }
        let mut made = value.clone();
        while let Some(item) = stmts.get(next).and_then(|e| self.step_of(e, v)) {
            if matches!(&made.kind, Kind::Filled(_, items) if !fits(items, &item)) {
                return None;
            }
            add(&mut made, item);
            next += 1;
        }
        // `with` for a structure only when nothing else could set the member.
        let only_there = |e: &Expr| matches!(&e.kind, Kind::Assign(place, _) if matches!(&place.kind, Kind::Property(p) if self.is_only_first(&p.method)));
        let is_new = matches!(value.kind, Kind::Default | Kind::New(..));
        let copies = matches!(&made.kind, Kind::Filled(_, items) if items.iter().any(only_there));
        if next == first + 1 || !is_new && !copies {
            return None;
        }
        let target = stmts.get(next).or(end)?;
        let mut reads = 0;
        reads_of(target, v, &mut reads);
        (reads == 1 && count(target, v) == 1).then_some(Group { first, next, value: made })
    }
}

/// Whether nothing reads a variable after a statement of a block.
fn is_over(a: &Assembly, lifted: &Lifted, regions: &BTreeMap<u32, Vec<usize>>, at: u32, last: usize, v: VarId) -> bool {
    // Somebody else could keep its address.
    let mut is_known = false;
    for (n, b) in &lifted.blocks {
        for e in b.stmts.iter().chain(b.end.expr()) {
            is_known |= uses_var(e, v) && (keeps_address(a, e, v) || regions[n].iter().any(|p| p % 3 != 0) && regions[n] != regions[&at]);
        }
    }
    if is_known {
        return false;
    }
    // Whether the statements read it, or give it another value first.
    let reads = |stmts: &[Expr], end: Option<&Expr>| {
        for e in stmts.iter().chain(end) {
            match filled(e) {
                Some((w, value)) if w == v && !uses_var(value, v) => return Some(false),
                _ if uses_var(e, v) => return Some(true),
                _ => {}
            }
        }
        None
    };
    let b = &lifted.blocks[&at];
    if last < b.stmts.len() {
        // The statement that takes the structure can fill the variable again.
        if filled(&b.stmts[last]).is_some_and(|f| f.0 == v) {
            return true;
        }
        if let Some(answer) = reads(&b.stmts[last + 1..], b.end.expr()) {
            return !answer;
        }
    }
    let mut seen = BTreeSet::new();
    let mut waiting = b.end.exits();
    while let Some(next) = waiting.pop() {
        let Some(b) = lifted.blocks.get(&next).filter(|_| seen.insert(next)) else { continue };
        match reads(&b.stmts, b.end.expr()) {
            Some(true) => return false,
            Some(false) => {}
            None => waiting.extend(b.end.exits()),
        }
    }
    true
}

/// Whether the address of a variable could stay somewhere.
fn keeps_address(a: &Assembly, e: &Expr, v: VarId) -> bool {
    let is_given = |e: &Expr| matches!(&e.kind, Kind::Address(p) | Kind::Given(p) if starts_at(a, p, v));
    let found = match &e.kind {
        Kind::Call(c) => c.args.iter().any(is_given) && matches!(e.ty, Type::Ref(_) | Type::Pointer(_)),
        Kind::Address(p) => matches!(p.kind, Kind::Var(w) if w == v) && matches!(e.ty, Type::Pointer(_)),
        Kind::Assign(_, value) => is_given(value),
        _ => is_given(e) && matches!(e.kind, Kind::Cast(_)),
    };
    found || e.parts().into_iter().any(|p| keeps_address(a, p, v))
}

/// Whether an expression calls a method of a variable.
fn is_object(e: &Expr, v: VarId) -> bool {
    let object = match &e.kind {
        Kind::Call(c) => c.object.as_ref(),
        Kind::Property(p) => p.object.as_ref(),
        _ => None,
    };
    object.is_some_and(|o| o.kind == Kind::Var(v)) || e.parts().into_iter().any(|p| is_object(p, v))
}

/// How many times an expression reads the whole variable.
fn reads_of(e: &Expr, v: VarId, out: &mut usize) {
    if e.kind == Kind::Var(v) {
        *out += 1;
    }
    if matches!(&e.kind, Kind::Address(p) | Kind::Given(p) if p.kind == Kind::Var(v)) {
        return;
    }
    // A method can change the structure itself.
    let object = match &e.kind {
        Kind::Call(c) => c.object.as_ref(),
        Kind::Property(p) => p.object.as_ref(),
        _ => None,
    };
    if object.is_some_and(|o| is_var(o, v)) {
        return;
    }
    e.parts().into_iter().for_each(|p| reads_of(p, v, out));
}

fn is_text_of(e: &Expr, v: VarId) -> bool {
    matches!(&e.kind, Kind::Call(c) if c.method.name == "ToStringAndClear" && c.object.as_ref().is_some_and(|o| is_var(o, v)))
}

/// Whether a method receives the text, and all that its parts were given too.
fn takes_text(e: &Expr, v: VarId, more: &[Expr]) -> bool {
    let Kind::Call(c) = &e.kind else { return false };
    c.args.iter().any(|a| is_lent(a, v)) && more.iter().all(|m| c.object.iter().chain(&c.args).any(|a| same(a, m)))
}

fn is_lent(e: &Expr, v: VarId) -> bool {
    matches!(&e.kind, Kind::Address(p) | Kind::Given(p) if p.kind == Kind::Var(v))
}

/// Replaces the variable, or the text that comes from it.
fn read(e: &mut Expr, v: VarId, by: &Expr) {
    if e.kind == Kind::Var(v) || is_text_of(e, v) || is_lent(e, v) {
        *e = by.clone();
        return;
    }
    e.parts_mut().into_iter().for_each(|p| read(p, v, by));
}

fn add(value: &mut Expr, item: Expr) {
    if let Kind::Filled(_, items) = &mut value.kind {
        items.push(item);
        return;
    }
    let base = std::mem::replace(value, Expr::int(0, 0));
    let (ty, at) = (base.ty.clone(), base.at);
    *value = Expr::new(Kind::Filled(base.boxed(), vec![item]), ty, at);
}

/// One part of an interpolated text.
fn piece(e: &Expr, v: VarId) -> Option<Piece> {
    let Kind::Call(c) = &e.kind else { return None };
    if !c.object.as_ref().is_some_and(|o| is_var(o, v)) || c.args.iter().any(|a| uses_var(a, v)) {
        return None;
    }
    match (c.method.name.as_str(), &c.args[..]) {
        ("AppendLiteral", [Expr { kind: Kind::Text(t), .. }]) => Some(Piece::Text(t.clone())),
        ("AppendFormatted", [value, more @ ..]) => {
            let ty = c.method.used().params.first()?.clone();
            let (mut width, mut format) = (0, None);
            for m in more {
                match &m.kind {
                    Kind::Int(n) => width = *n,
                    Kind::Text(t) => format = Some(t.clone()),
                    Kind::Null => {}
                    _ => return None,
                }
            }
            Some(Piece::Value { value: value.clone(), ty, width, format })
        }
        _ => None,
    }
}
