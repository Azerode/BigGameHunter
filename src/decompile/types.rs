//! Gives each variable the C type that its uses suggest.

use super::ir::*;
use super::signature::{Place, Returns};
use super::{Body, Context};
use crate::ctype::{CType, HANDLE};
use crate::objects::{is_variant, variant};
use crate::progress;
use crate::symbols::Part;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

/// Types that functions agree on.
#[derive(Default)]
pub struct Shared {
    pub params: BTreeMap<(u64, usize), CType>,
    pub results: BTreeMap<u64, CType>,
    /// Pointer types that callers pass, used when a function shows nothing.
    hints: BTreeMap<(u64, usize), CType>,
    /// Structures that all the callers pass, in programs that describe their
    /// types. Nothing when they do not agree.
    agreed: BTreeMap<(u64, usize), Option<CType>>,
    /// Element type of global data.
    pub globals: BTreeMap<u64, Usage>,
    /// Types of the values that objects of the program keep.
    pub fields: Fields,
}

/// Something in `Shared` that other functions can change.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Fact {
    Param(u64, usize),
    Result(u64),
    Field((String, i64)),
}

thread_local! {
    /// What the function at work on this thread asks, when that is of interest.
    static ASKED: RefCell<Option<BTreeSet<Fact>>> = const { RefCell::new(None) };
}

fn note_asked(fact: impl FnOnce() -> Fact) {
    ASKED.with_borrow_mut(|asked| {
        if let Some(asked) = asked {
            asked.insert(fact());
        }
    });
}

impl Shared {
    pub fn param(&self, function: u64, i: usize) -> Option<&CType> {
        note_asked(|| Fact::Param(function, i));
        self.params.get(&(function, i))
    }

    pub fn result(&self, function: u64) -> Option<&CType> {
        note_asked(|| Fact::Result(function));
        self.results.get(&function)
    }

    fn field(&self, field: (String, i64)) -> Option<&CType> {
        let found = self.fields.get(&field);
        note_asked(|| Fact::Field(field));
        found
    }

    /// Adds what one function shows, and notes what is new.
    fn learn(&mut self, body: &Body, t: &Typed, cx: &Context, new: &mut BTreeSet<Fact>) {
        for (i, p) in body.params.iter().enumerate() {
            let role = cx.declaration(body.addr);
            let role = role.and_then(|r| r.params.get(i).cloned());
            let kind = match body.param_vars.get(i).copied().flatten() {
                Some(v) => t.vars[v].clone(),
                None if p.float => CType::Float(p.size),
                None => role.filter(|r| r.size(body.func.word) == p.size).unwrap_or(CType::Int(p.size, true)),
            };
            if self.params.get(&(body.addr, i)) != Some(&kind) {
                new.insert(Fact::Param(body.addr, i));
                self.params.insert((body.addr, i), kind);
            }
        }
        if self.results.get(&body.addr) != Some(&t.result) {
            new.insert(Fact::Result(body.addr));
            self.results.insert(body.addr, t.result.clone());
        }
        for (field, t) in &t.fields {
            if !self.fields.contains_key(field) {
                new.insert(Fact::Field(field.clone()));
                self.fields.insert(field.clone(), t.clone());
            }
        }
    }
}

/// By the name of the class and the distance from the start of the object.
type Fields = BTreeMap<(String, i64), CType>;

/// How a piece of global memory is used.
#[derive(Default, Clone, Debug)]
pub struct Usage {
    /// Copied with a size that shows it is more than a text.
    pub binary: bool,
    pub sizes: Vec<(u8, bool)>,
    pub element: Option<CType>,
    /// Its address is used, or it is accessed with an index.
    pub indexed: bool,
}

#[derive(Clone)]
pub struct Typed {
    pub vars: Vec<CType>,
    /// Element type of each stack object.
    pub objects: Vec<CType>,
    pub result: CType,
    /// What the function shows about the fields of objects.
    fields: Vec<((String, i64), CType)>,
}

/// An address split into a base, a constant and scaled terms.
pub struct Parts<'a> {
    pub base: Option<&'a Expr>,
    pub offset: i64,
    pub terms: Vec<(&'a Expr, u64)>,
}

/// Splits an address. `is_pointer` recognises the term that is the base.
pub fn split<'a>(e: &'a Expr, is_pointer: &dyn Fn(&Expr) -> bool) -> Parts<'a> {
    let mut parts = Parts { base: None, offset: 0, terms: Vec::new() };
    fn walk<'a>(e: &'a Expr, scale: u64, parts: &mut Parts<'a>) {
        match e {
            Expr::Const(c, size) => {
                parts.offset = parts.offset.wrapping_add(sign_extend(*c, *size).wrapping_mul(scale as i64));
            }
            Expr::Bin(Bin::Add, 4 | 8, a, b) => {
                walk(a, scale, parts);
                walk(b, scale, parts);
            }
            Expr::Bin(Bin::Sub, 4 | 8, a, b) if b.as_const().is_some() => {
                walk(a, scale, parts);
                walk(b, scale.wrapping_neg(), parts);
            }
            Expr::Bin(Bin::Mul, 4 | 8, a, b) if b.as_const().is_some() => {
                walk(a, scale.wrapping_mul(b.as_const().unwrap_or(1)), parts);
            }
            Expr::Bin(Bin::Shl, 4 | 8, a, b) if b.as_const().is_some_and(|n| n < 32) => {
                walk(a, scale.wrapping_mul(1 << b.as_const().unwrap_or(0)), parts);
            }
            _ => parts.terms.push((e, scale)),
        }
    }
    walk(e, 1, &mut parts);
    let fixed = |e: &Expr| matches!(e, Expr::Stack(_) | Expr::Addr(_));
    let find = |parts: &Parts, test: &dyn Fn(&Expr) -> bool| parts.terms.iter().position(|t| t.1 == 1 && test(t.0));
    let at = find(&parts, &fixed).or_else(|| find(&parts, is_pointer));
    if let Some(i) = at {
        parts.base = Some(parts.terms.remove(i).0);
    }
    parts
}

/// The variable that must be the base of an address, if one stands out.
fn base_variable(e: &Expr, vars: &[Evidence]) -> Option<VarId> {
    let known = |e: &Expr| matches!(e, Expr::Var(v) if vars[*v].pointer.is_some());
    let parts = split(e, &known);
    match parts.base {
        Some(Expr::Var(v)) => return Some(*v),
        Some(_) => return None,
        None => {}
    }
    let mut candidates = parts.terms.iter().filter(|t| t.1 == 1 && matches!(t.0, Expr::Var(_)));
    match (candidates.next(), candidates.next()) {
        (Some((Expr::Var(v), _)), None) => Some(*v),
        _ => None,
    }
}

#[derive(Default, Clone, PartialEq)]
struct Evidence {
    /// Element type when the variable is a pointer.
    pointer: Option<CType>,
    /// Set when accesses through the pointer have different sizes.
    mixed: bool,
    /// Type from a declared function, which wins over guesses.
    declared: Option<CType>,
    /// A function of the system wants it or gives it, without a word on what
    /// it leads to.
    handle: bool,
    signed: i32,
}

fn handle() -> CType {
    CType::Value(HANDLE.to_string())
}

struct Inference<'a> {
    /// Only uses what the symbols describe.
    certain: bool,
    /// Then only follows structures: a few declarations by the user must not
    /// change the rest of the program.
    structures: bool,
    body: &'a Body,
    cx: &'a Context<'a>,
    shared: &'a Shared,
    vars: Vec<Evidence>,
    objects: Vec<Evidence>,
    object_sizes: Vec<Vec<(u8, bool)>>,
    /// Variables that cannot lead to a table of methods.
    not_tables: BTreeSet<VarId>,
    /// The furthest place that the code computes from each variable.
    furthest: Vec<u64>,
    /// Variables that the code computes with.
    numbers: Vec<bool>,
}

/// The largest distance that is added to each variable, and whether the code
/// computes with it, as nobody does with what only the system follows.
fn computed(func: &Func) -> (Vec<u64>, Vec<bool>) {
    let mut furthest = vec![0; func.vars.len()];
    let mut number = vec![false; func.vars.len()];
    func.for_each_expr(&mut |e| {
        e.visit(&mut |e| {
            let Expr::Bin(op, size, a, b) = e else { return };
            for side in [a, b].into_iter().filter(|_| !matches!(op, Bin::Eq | Bin::Ne)) {
                if let Expr::Var(v) = **side {
                    number[v] = true;
                }
            }
            if let (Bin::Add, Expr::Var(v), Some(by)) = (op, &**a, b.as_const().filter(|by| sign_extend(*by, *size) > 0)) {
                furthest[*v] = by.max(furthest[*v]);
            }
        });
    });
    for s in func.blocks.iter().flat_map(|b| &b.stmts) {
        if let Stmt::Assign(v, Expr::Bin(..), _) = s {
            number[*v] = true;
        }
    }
    (furthest, number)
}

/// Whether a type leads to a table of methods, in programs where a table is
/// apart from the object.
fn is_table(cx: &Context, t: &CType) -> bool {
    cx.program.image.told.types.table.is_some() && matches!(t, CType::Pointer(t) if matches!(&**t, CType::Record(n) if n.contains("_methods")))
}

/// Whether a type leads to an object of the included library, that was followed
/// from one function to the next before.
fn is_followed(cx: &Context, t: &CType) -> bool {
    match t {
        CType::Record(n) => cx.program.image.told.types.short.contains_key(n),
        CType::Pointer(t) | CType::Array(t, _) => is_followed(cx, t),
        _ => false,
    }
}

/// Whether a type leads to a structure.
fn of_record(t: &CType) -> bool {
    match t {
        CType::Record(_) => true,
        CType::Pointer(t) | CType::Array(t, _) => of_record(t),
        _ => false,
    }
}

pub fn element(size: u8, float: bool) -> CType {
    match (float, size) {
        (true, _) => CType::Float(size),
        (_, 1) => CType::Char,
        _ => CType::Int(size, true),
    }
}

/// Type of a described place in memory: the stack, a global variable, or what a
/// pointer leads to. `value` is the size and kind of what is read there; without
/// it, the result is the type of the address.
fn part_type(cx: &Context, t: &CType, parts: &Parts, delta: i64, value: Option<(u8, bool)>) -> Option<CType> {
    let symbols = &cx.program.symbols;
    let unit = symbols.size(t);
    if unit == 0 {
        return None;
    }
    let offset = parts.offset.wrapping_add(delta);
    if parts.terms.is_empty() && cx.is_outside(t, offset) {
        return None;
    }
    let open = symbols.is_open(t) && offset >= unit as i64;
    let scales: Vec<u64> = parts.terms.iter().map(|x| x.1).filter(|s| open || s % unit != 0).collect();
    let offset = if open { offset } else { offset.rem_euclid(unit as i64) } as u64;
    if value.is_none() && offset == 0 && scales.is_empty() {
        return Some(t.clone().pointer());
    }
    let (_, found) = symbols.path(t, offset, &scales, value.map_or(Part::Address, |v| Part::Value(v.0, v.1)))?;
    Some(match (value, found) {
        (Some(_), t) => t,
        (None, CType::Array(t, _)) => t.pointer(),
        (None, t) => t.pointer(),
    })
}

/// One element of a variable, which is all of it unless it is an array.
pub fn element_of(t: &CType) -> &CType {
    if let CType::Array(t, _) = t { t } else { t }
}

fn is_plain(t: &CType) -> bool {
    matches!(t, CType::Int(..) | CType::Char | CType::Float(_) | CType::Void)
}

impl Inference<'_> {
    fn object_at(&self, k: i64) -> Option<usize> {
        self.body.object_index(k)
    }

    /// Element of the described memory an address leads to, and the distance
    /// from its start.
    fn described(&self, base: &Expr) -> Option<(CType, i64)> {
        match base {
            Expr::Stack(k) => {
                let i = self.object_at(*k)?;
                let l = self.body.local_object(i)?;
                Some((element_of(&l.t).clone(), k - l.start))
            }
            Expr::Addr(a) => {
                let start = self.cx.program.object_containing(*a)?;
                let v = self.cx.program.symbols.variables.get(&start)?;
                Some((element_of(&v.t).clone(), (a - start) as i64))
            }
            _ => match self.type_of(base)? {
                CType::Pointer(t) if matches!(*t, CType::Record(_) | CType::Array(..)) => Some((*t, 0)),
                _ => None,
            },
        }
    }

    /// Type of an expression, when something more than its size is known.
    fn type_of(&self, e: &Expr) -> Option<CType> {
        match e {
            Expr::Load { addr, size, float } if self.cx.symbols() => {
                let known = |e: &Expr| self.type_of(e).is_some_and(|t| t.is_pointer());
                let parts = split(addr, &known);
                match parts.base.and_then(|b| self.described(b)) {
                    Some((t, delta)) => {
                        // A field can lead to different things, but not here.
                        let own = match &t {
                            CType::Record(name) if parts.terms.is_empty() => self.cx.program.structs.loads.get(&(self.body.addr, name.clone(), delta + parts.offset)),
                            _ => None,
                        };
                        own.cloned().or_else(|| part_type(self.cx, &t, &parts, delta, Some((*size, *float))))
                    }
                    None => self.loaded(addr, *size, *float),
                }
            }
            Expr::Load { addr, size, float } => self.loaded(addr, *size, *float),
            Expr::Stack(_) | Expr::Addr(_) | Expr::Bin(Bin::Add | Bin::Sub, ..)
                if self.cx.symbols() && self.body.func.size_of(e) == self.body.func.word =>
            {
                let known = |x: &Expr| !std::ptr::eq(x, e) && self.type_of(x).is_some_and(|t| t.is_pointer());
                let parts = split(e, &known);
                match parts.base.and_then(|b| self.described(b)) {
                    Some((t, delta)) => part_type(self.cx, &t, &parts, delta, None),
                    None => self.guessed(e),
                }
            }
            _ => self.guessed(e),
        }
    }

    fn guessed(&self, e: &Expr) -> Option<CType> {
        match e {
            Expr::Var(v) => {
                let var = &self.vars[*v];
                var.declared.clone().or_else(|| var.pointer.clone().map(CType::pointer)).or_else(|| var.handle.then(handle))
            }
            Expr::Addr(a) => {
                let program = self.cx.program;
                if program.functions.contains_key(a) {
                    return Some(CType::Function);
                }
                if program.image.texts.contains_key(a) {
                    return Some(super::emit::wide_text());
                }
                super::emit::string_at(&program.image, *a).map(|_| CType::Char.pointer())
            }
            Expr::Stack(k) => {
                let i = self.object_at(*k)?;
                self.objects[i].pointer.clone().map(CType::pointer)
            }
            Expr::Cast(Cast::Boxed, ..) => Some(variant()),
            Expr::Call(c) if c.result.is_some() => c.result.clone(),
            Expr::Call(c) => match &c.callee {
                Callee::Address(a) => self.shared.result(*a).cloned(),
                Callee::Import(name) => self.cx.library(name)?.prototype.map(|p| p.result),
                Callee::Pointer(p) => match self.type_of(p) {
                    Some(CType::Method(result)) => Some(*result).filter(|t| *t != CType::Void),
                    _ => self.cx.virtual_result(c.site, self.shared).filter(|t| *t != CType::Void),
                },
                Callee::Member { .. } | Callee::Value(_) | Callee::Same | Callee::Result(_) | Callee::Caught(_) | Callee::Throw { .. } | Callee::New(_) | Callee::Delete | Callee::Start | Callee::Later => None,
            },
            Expr::Bin(Bin::Add | Bin::Sub, size, a, b) if *size == self.body.func.word => {
                let a = self.type_of(a).filter(|t| t.is_pointer());
                a.or_else(|| self.type_of(b).filter(|t| t.is_pointer()))
            }
            Expr::Cast(Cast::Trunc | Cast::Sext, _, to, x) => match self.type_of(x) {
                Some(CType::Truth(_)) => Some(CType::Truth(*to)),
                _ => None,
            },
            Expr::Select(_, a, b, _) => self.type_of(a).or_else(|| self.type_of(b)),
            _ => None,
        }
    }

    fn loaded(&self, addr: &Expr, size: u8, float: bool) -> Option<CType> {
        if float || size != self.body.func.word {
            return None;
        }
        let known = |e: &Expr| self.type_of(e).is_some_and(|t| t.is_pointer());
        let parts = split(addr, &known);
        let base = parts.base?;
        if let Some((class, offset)) = self.field(addr) {
            let objects = self.cx.objects()?;
            let named = objects.named(&class).and_then(|c| objects.classes[c].fields.get(&offset)).map(|f| &f.1);
            if let Some(t) = named.or_else(|| self.shared.field((class, offset))) {
                return Some(t.clone());
            }
        }
        if let Expr::Addr(a) = base {
            let name = self.cx.program.objects.get(a).map(|o| o.0.as_str()).unwrap_or_default();
            if let Some((_, t)) = self.cx.program.pack.library_object(name) {
                return Some(t);
            }
        }
        match self.type_of(base)? {
            CType::Pointer(inner) if inner.is_pointer() => Some(*inner),
            _ => None,
        }
    }

    /// The field of an object that is at an address.
    fn field(&self, addr: &Expr) -> Option<(String, i64)> {
        let objects = self.cx.objects()?;
        let Expr::Bin(Bin::Add, 4, base, offset) = addr else { return None };
        let class = objects.of_type(&self.type_of(base)?)?;
        Some((objects.classes[class].name.clone(), offset.as_const()? as i64))
    }

    /// Types that the uses of the fields of objects show.
    fn fields(&self) -> Vec<((String, i64), CType)> {
        let mut found = Vec::new();
        if self.cx.objects().is_none() {
            return found;
        }
        let mut note = |e: &Expr, t: Option<CType>| {
            let Expr::Load { addr, size, .. } = e else { return };
            if let (Some(field), Some(t)) = (self.field(addr), t.filter(|t| !is_plain(t) && (is_variant(t) || t.size(4) == *size))) {
                found.push((field, t));
            }
        };
        self.body.func.for_each_expr(&mut |e| {
            e.visit(&mut |e| {
                let Expr::Call(c) = e else { return };
                for (i, a) in c.args.iter().enumerate() {
                    note(a, c.declared(i).cloned());
                }
            })
        });
        for s in self.body.func.blocks.iter().flat_map(|b| &b.stmts) {
            match s {
                Stmt::Store { addr, size, float, value, .. } => {
                    note(&Expr::Load { addr: Box::new(addr.clone()), size: *size, float: *float }, self.type_of(value));
                }
                Stmt::Assign(v, e, _) => note(e, self.type_of(&Expr::Var(*v))),
                _ => {}
            }
        }
        found
    }

    fn set_declared(&mut self, e: &Expr, t: &CType) {
        if self.certain && self.structures && !of_record(t) {
            return;
        }
        if matches!(e, Expr::Var(v) if self.not_tables.contains(v)) && is_table(self.cx, t) {
            return;
        }
        // A structure of a library can be the start of a larger one.
        if let (Expr::Var(v), CType::Pointer(inner)) = (e, t) {
            let program = self.cx.program;
            let library = matches!(&**inner, CType::Record(n) if program.pack.library_type(n, &program.image).is_some());
            if library && self.furthest[*v] >= program.symbols.size(inner).max(1) {
                return;
            }
        }
        // What a function receives was followed too.
        if matches!(e, Expr::Var(v) if self.body.param_vars.contains(&Some(*v)) && self.vars[*v].declared.as_ref() != Some(t)) && is_followed(self.cx, t) {
            return;
        }
        match e {
            Expr::Var(v) if self.body.func.vars[*v].size == t.size(self.body.func.word) && self.body.func.vars[*v].float == t.is_float() => {
                let var = &mut self.vars[*v];
                match t {
                    CType::Pointer(inner) if **inner != CType::Void => {
                        // `char` says more than an integer guess of the same size.
                        let better = var.pointer.as_ref().is_none_or(|p| is_plain(p) && (!is_plain(inner) || **inner == CType::Char && p.size(8) == 1));
                        if better && var.declared.is_none() {
                            var.pointer = Some((**inner).clone());
                        }
                        if !is_plain(inner) && var.declared.is_none() {
                            var.declared = Some(t.clone());
                        }
                    }
                    CType::Pointer(_) => {}
                    t if t.is_handle() => var.handle = !self.numbers[*v],
                    CType::Function | CType::Value(_) | CType::Truth(_) | CType::Listed(..) => var.declared = var.declared.take().or_else(|| Some(t.clone())),
                    CType::Int(_, signed) => var.signed += if *signed { 1 } else { -1 },
                    CType::Char => var.signed += 1,
                    _ => {}
                }
            }
            Expr::Stack(k) => {
                if let (Some(i), CType::Pointer(inner)) = (self.object_at(*k), t) {
                    if **inner != CType::Void && self.body.local_object(i).is_none() {
                        self.objects[i].pointer.get_or_insert_with(|| (**inner).clone());
                        if **inner == CType::Char {
                            self.objects[i].pointer = Some(CType::Char);
                        }
                    }
                }
            }
            Expr::Bin(Bin::Add, _, a, b) if t.is_pointer() => {
                // A structure inside another one says nothing about it.
                if let (CType::Pointer(inner), Some(n)) = (t, b.as_const()) {
                    let size = self.cx.program.symbols.size(inner);
                    if matches!(**inner, CType::Record(_)) && (size == 0 || n % size != 0) {
                        return;
                    }
                }
                // Only the base can be the pointer.
                if self.type_of(a).is_some_and(|t| t.is_pointer()) || !matches!(**a, Expr::Cast(..)) && b.as_const().is_some() {
                    self.set_declared(a, t);
                }
            }
            _ => {}
        }
    }

    fn access(&mut self, addr: &Expr, size: u8, float: bool, value: Option<CType>) {
        // A whole object has its own type.
        if self.certain || size > LARGEST_NUMBER && !float {
            return;
        }
        // Next to the address of a table there is something else.
        let value = value.filter(|t| !is_table(self.cx, t));
        let known = |_: &Expr| false;
        if let Some(Expr::Stack(k)) = split(addr, &known).base {
            if let Some(i) = self.object_at(*k).filter(|i| self.body.local_object(*i).is_none()) {
                if !self.object_sizes[i].contains(&(size, float)) {
                    self.object_sizes[i].push((size, float));
                }
                if let Some(t) = value.filter(|t| t.is_pointer() || is_variant(t)) {
                    let object = &mut self.objects[i];
                    let both = object.pointer.as_ref().and_then(|old| self.cx.program.classes.common_type(old, &t));
                    // An object can have functions next to other values.
                    object.mixed |= object.pointer.as_ref().is_some_and(|old| (*old == CType::Function) != (t == CType::Function));
                    object.pointer = Some(if object.mixed { CType::Void.pointer() } else { both.unwrap_or(t) });
                }
            }
            return;
        }
        let Some(v) = base_variable(addr, &self.vars) else { return };
        let word = self.body.func.word;
        if self.body.func.vars[v].size != word || self.vars[v].declared.as_ref().is_some_and(|t| !t.is_pointer()) {
            return;
        }
        let new = value.filter(|t| t.is_pointer() && size == word).unwrap_or_else(|| element(size, float));
        let var = &mut self.vars[v];
        match &var.pointer {
            None => var.pointer = Some(new),
            Some(old) if old.size(word) != size || old.is_float() != float => {
                var.mixed = true;
            }
            Some(old) if is_plain(old) && !is_plain(&new) => var.pointer = Some(new),
            _ => {}
        }
    }

    fn sign(&mut self, e: &Expr, signed: bool, weight: i32) {
        match e {
            Expr::Var(v) => self.vars[*v].signed += if signed { weight } else { -weight },
            Expr::Load { addr, size, float: false } if *size < 8 => {
                let word = self.body.func.word;
                // Bytes read through a pointer: text or raw data.
                if let Some(v) = base_variable(addr, &self.vars) {
                    if let Some(t) = &mut self.vars[v].pointer {
                        if t.size(word) == *size && is_plain(t) && !signed {
                            *t = CType::Int(*size, false);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn walk(&mut self, e: &Expr) {
        match e {
            Expr::Load { addr, size, float } => self.access(addr, *size, *float, None),
            Expr::Bin(op, _, a, b) => {
                let signed = match op {
                    Bin::SLt | Bin::SLe | Bin::SDiv | Bin::SRem => Some(true),
                    Bin::ULt | Bin::ULe | Bin::UDiv | Bin::URem => Some(false),
                    _ => None,
                };
                if let Some(s) = signed {
                    self.sign(a, s, 4);
                    self.sign(b, s, 4);
                }
                match op {
                    Bin::Sar => self.sign(a, true, 4),
                    Bin::Shr => self.sign(a, false, 4),
                    Bin::Eq | Bin::Ne => {
                        let (x, y) = (self.type_of(a), self.type_of(b));
                        if let Some(t) = x.filter(|t| t.is_pointer()) {
                            self.set_declared(b, &t);
                        } else if let Some(t) = y.filter(|t| t.is_pointer()) {
                            self.set_declared(a, &t);
                        }
                    }
                    _ => {}
                }
            }
            Expr::Cast(Cast::Sext | Cast::SIntToFloat, from, _, x) => {
                self.sign(x, true, if *from < 4 { 8 } else { 2 });
            }
            Expr::Cast(Cast::Zext, from, _, x) => self.sign(x, false, if *from < 4 { 8 } else { 1 }),
            Expr::Call(c) => {
                for (i, a) in c.args.iter().enumerate() {
                    let known = match (&c.callee, c.declared(i)) {
                        (_, Some(t)) => Some(t.clone()),
                        (Callee::Address(f), _) => self.shared.param(*f, i).cloned(),
                        (Callee::Pointer(_), _) => self.cx.virtual_parameter(c.site, i, self.shared),
                        _ => None,
                    };
                    if let Some(t) = known {
                        self.set_declared(a, &t);
                    }
                }
                if let Callee::Pointer(p) = &c.callee {
                    self.set_declared(p, &CType::Function);
                }
            }
            _ => {}
        }
        e.children().into_iter().for_each(|c| self.walk(c));
    }

    fn round(&mut self) {
        let body = self.body;
        let described = self.cx.program.described(body.addr).and_then(|f| f.result.clone());
        let result = described.filter(|t| t.is_pointer());
        for b in &body.func.blocks {
            for s in &b.stmts {
                s.exprs().into_iter().for_each(|e| self.walk(e));
                match s {
                    Stmt::Assign(v, e, _) => {
                        // New memory has the class of what is created there.
                        if let (Expr::Call(c), true) = (e, self.cx.shows_objects()) {
                            if let Some(l) = self.cx.program.classes.flow.results.get(&c.site) {
                                self.set_declared(&Expr::Var(*v), &self.cx.program.classes.lead_type(l));
                            }
                        }
                        if let Some(t) = if let Expr::Call(c) = e { self.cx.program.structs.results.get(&c.site) } else { None } {
                            self.set_declared(&Expr::Var(*v), t);
                        }
                        if let Some(t) = self.type_of(e) {
                            self.set_declared(&Expr::Var(*v), &t);
                        }
                        if let Some(t) = self.type_of(&Expr::Var(*v)) {
                            self.set_declared(e, &t);
                        }
                        // A pointer read from memory makes that memory hold pointers.
                        if let (Expr::Load { addr, size, .. }, Some(t)) = (e, self.type_of(&Expr::Var(*v))) {
                            if *size == body.func.word {
                                self.access(addr, *size, false, Some(t));
                            }
                        }
                    }
                    Stmt::Store { addr, size, float, value, .. } => {
                        let t = self.type_of(value);
                        self.access(addr, *size, *float || self.body.func_is_float(value), t);
                        if self.cx.symbols() {
                            let place = Expr::Load { addr: Box::new(addr.clone()), size: *size, float: *float };
                            let known = |e: &Expr| self.type_of(e).is_some_and(|t| t.is_pointer());
                            let described = split(addr, &known).base.is_some_and(|b| self.described(b).is_some());
                            if let Some(t) = self.type_of(&place).filter(|t| described && t.is_pointer()) {
                                self.set_declared(value, &t);
                            }
                        }
                    }
                    _ => {}
                }
            }
            b.term.exprs().into_iter().for_each(|e| self.walk(e));
            if let (Term::Return(v), Some(t)) = (&b.term, &result) {
                v.iter().take(1).for_each(|e| self.set_declared(e, t));
            }
        }
    }
}

impl Body {
    /// The stack object that contains an address, or that ends right there.
    pub fn object_index(&self, k: i64) -> Option<usize> {
        let inside = self.objects.iter().position(|o| k >= o.start && k < o.end);
        inside.or_else(|| self.objects.iter().position(|o| k == o.end))
    }

    /// True for expressions that produce a floating point value.
    pub fn func_is_float(&self, e: &Expr) -> bool {
        match e {
            Expr::Float(..) => true,
            Expr::Var(v) => self.func.vars[*v].float,
            Expr::Load { float, .. } => *float,
            Expr::Un(op, ..) => op.is_float(),
            Expr::Bin(op, ..) => op.is_float() && !op.is_compare(),
            Expr::Cast(kind, _, _, _) => {
                matches!(kind, Cast::BitsToFloat | Cast::FloatToFloat | Cast::SIntToFloat | Cast::UIntToFloat)
            }
            Expr::Select(_, a, _, _) => self.func_is_float(a),
            Expr::Call(c) => c.float,
            _ => false,
        }
    }
}

pub fn infer(body: &Body, cx: &Context, shared: &Shared) -> Typed {
    let count = body.func.vars.len();
    let (furthest, numbers) = computed(&body.func);
    let mut state = Inference {
        body,
        cx,
        shared,
        vars: vec![Evidence::default(); count],
        objects: vec![Evidence::default(); body.objects.len()],
        object_sizes: vec![Vec::new(); body.objects.len()],
        certain: cx.symbols(),
        structures: !cx.program.has_symbols,
        not_tables: if cx.program.image.told.types.table.is_some() { super::tables::others(&body.func, cx) } else { BTreeSet::new() },
        furthest,
        numbers,
    };
    let role = cx.declaration(body.addr);
    let described = cx.program.described(body.addr).is_some();
    let same = |v: VarId, t: &CType| {
        let var = &body.func.vars[v];
        var.size == t.size(body.func.word) && var.float == t.is_float()
    };
    for (i, v) in body.param_vars.iter().enumerate() {
        let Some(v) = *v else { continue };
        if let Some(t) = role.as_ref().and_then(|p| p.params.get(i)) {
            state.set_declared(&Expr::Var(v), t);
            if t.is_pointer() || described && same(v, t) {
                state.vars[v].declared = Some(t.clone());
            }
        }
    }
    for (p, v) in body.params.iter().zip(&body.param_vars) {
        if let (Some(v), Some(t)) = (*v, cx.received(body.addr, p.place)) {
            if same(v, &t) {
                state.vars[v].declared = Some(t);
            }
        }
    }
    for (i, v) in body.param_vars.iter().enumerate() {
        if let (Some(v), Some(Some(t))) = (*v, shared.agreed.get(&(body.addr, i))) {
            if same(v, t) && !(state.not_tables.contains(&v) && is_table(cx, t)) {
                state.vars[v].declared.get_or_insert_with(|| t.clone());
            }
        }
    }
    for (v, var) in body.func.vars.iter().enumerate() {
        let (Origin::StackSlot(k) | Origin::Named(k)) = var.origin else { continue };
        if let Some(l) = body.local_at(k).filter(|l| same(v, &l.t)) {
            state.vars[v].declared.get_or_insert_with(|| l.t.clone());
        }
    }
    let moving = cx.program.symbols.functions.get(&body.addr).map_or(&[][..], |f| &f.moving);
    let of_sources = |state: &mut Inference, inner: bool| {
        for (v, var) in body.func.vars.iter().enumerate() {
            if let Some(m) = var.source.and_then(|s| moving.get(s.variable as usize)).filter(|m| (m.inner > 0) == inner && !(inner && var.param.is_some()) && same(v, &m.t)) {
                state.vars[v].declared.get_or_insert_with(|| m.t.clone());
            }
        }
    };
    of_sources(&mut state, false);
    // What the symbols say comes before guesses.
    for _ in 0..if state.certain { 3 } else { 0 } {
        state.round();
    }
    if std::mem::take(&mut state.certain) {
        state.vars.iter_mut().for_each(|v| v.signed = 0);
    }
    for _ in 0..4 {
        let before = state.vars.clone();
        state.round();
        let same = |(a, b): (&Evidence, &Evidence)| a.pointer == b.pointer && a.declared == b.declared && a.handle == b.handle;
        if before.iter().zip(&state.vars).all(same) {
            break;
        }
    }
    // A function copied inside this one can see an address as the first field
    // of what it is here.
    if moving.iter().any(|m| m.inner > 0) {
        of_sources(&mut state, true);
        state.round();
    }
    // What the code calls says less than a type that comes from somewhere.
    if let Some(table) = &cx.program.image.told.types.table {
        let found: Vec<VarId> = super::tables::variables(&body.func).into_iter().filter(|v| state.vars[*v].declared.is_none()).collect();
        for v in &found {
            state.vars[*v].declared = Some(CType::Record(table.clone()).pointer());
        }
        if !found.is_empty() {
            state.round();
        }
    }
    for (i, v) in body.param_vars.iter().enumerate() {
        let Some(v) = *v else { continue };
        if state.vars[v].pointer.is_none() && state.vars[v].declared.is_none() && !state.vars[v].handle {
            if let Some(t) = shared.hints.get(&(body.addr, i)) {
                state.set_declared(&Expr::Var(v), &t.clone());
            }
        }
    }
    let word = body.func.word;
    let giving = giving_results(&body.func);
    let vars = (0..count)
        .map(|v| {
            let (var, e) = (&body.func.vars[v], &state.vars[v]);
            if var.float {
                return CType::Float(var.size);
            }
            if let Some(t) = &e.declared {
                let result = giving.get(&v).filter(|_| *t == CType::Function);
                return result.map_or(t.clone(), |r| CType::Method(Box::new(r.clone())));
            }
            if let Some(t) = e.pointer.as_ref().filter(|_| var.size == word) {
                return if e.mixed { CType::Int(1, false) } else { t.clone() }.pointer();
            }
            match var.size {
                s if e.handle && s == word => handle(),
                1 if e.signed > 0 => CType::Char,
                1 => CType::Int(1, false),
                s => CType::Int(s, e.signed >= 0),
            }
        })
        .collect();
    let objects = (0..body.objects.len())
        .map(|i| {
            if let Some(l) = body.local_object(i) {
                return element_of(&l.t).clone();
            }
            let length = body.objects[i].end - body.objects[i].start;
            let t = match (&state.object_sizes[i][..], &state.objects[i].pointer) {
                (_, Some(CType::Char)) => CType::Char,
                ([], Some(t)) => t.clone(),
                ([(size, float)], t) => match t {
                    Some(t) if t.size(word) == *size && t.is_float() == *float => t.clone(),
                    _ if *size == 1 => CType::Char,
                    _ => element(*size, *float),
                },
                ([], None) => CType::Int(1, false),
                (_, Some(t)) if state.object_sizes[i].contains(&(t.size(word), t.is_float())) => t.clone(),
                _ => CType::Int(1, false),
            };
            if t.size(word) == 0 || length % i64::from(t.size(word)) != 0 { CType::Int(1, false) } else { t }
        })
        .collect();
    let mut typed = Typed { vars, objects, result: CType::Void, fields: state.fields() };
    typed.result = result_type(&state, body, role.map(|p| p.result));
    if cx.signatures.get(&body.addr).is_some_and(|s| s.prototype.is_some()) {
        return typed;
    }
    if let CType::Int(size, signed) = &mut typed.result {
        // The result has the sign of what is returned.
        let mut kinds = body.func.blocks.iter().filter_map(|b| match &b.term {
            Term::Return(v) => match v.first()? {
                Expr::Var(v) => typed.vars[*v].is_signed().into(),
                Expr::Bin(Bin::UDiv | Bin::URem | Bin::Shr, ..) => Some(false),
                Expr::Const(..) => None,
                _ => Some(true),
            },
            _ => None,
        });
        *signed = if *size == 1 { false } else { !kinds.any(|k| !k) };
    }
    typed
}

fn result_type(state: &Inference, body: &Body, role: Option<CType>) -> CType {
    match body.returns {
        Returns::Nothing | Returns::Unknown => CType::Void,
        Returns::Float(s) => CType::Float(s),
        Returns::Int(size) => {
            if let Some(t) = role.filter(|t| t.size(body.func.word) == size) {
                return t;
            }
            let values = body.func.blocks.iter().filter_map(|b| match &b.term {
                Term::Return(v) => v.first(),
                _ => None,
            });
            let returned = state.cx.program.classes.flow.returns.get(&body.addr).filter(|_| state.cx.shows_objects() && size == body.func.word);
            if let Some(lead) = returned {
                return state.cx.program.classes.lead_type(lead);
            }
            if let Some(t) = state.cx.program.structs.returns.get(&body.addr).filter(|_| size == body.func.word) {
                return t.clone();
            }
            let pointer = values.filter_map(|e| state.type_of(e)).find(|t| t.is_pointer() && size == body.func.word);
            let mixed = |t: &CType| matches!(t, CType::Function);
            pointer.filter(|t| !mixed(t)).unwrap_or(CType::Int(size, true))
        }
    }
}

/// Functions whose types are found at the same time. It does not depend on the
/// computer, although the result would be the same.
const AT_ONCE: usize = 256;

/// Infers the types of some functions, each with what those before it show. They
/// are all read at once, then again when one of them changed what they asked.
fn infer_group(group: &[Body], cx: &Context, shared: &mut Shared, typed: &mut Vec<Typed>) {
    let size: usize = group.iter().map(|b| cx.program.functions[&b.addr].code.len()).sum();
    if size < super::SMALL {
        for body in group {
            let t = infer(body, cx, shared);
            shared.learn(body, &t, cx, &mut BTreeSet::new());
            typed.push(t);
        }
        return;
    }
    let all: Vec<u64> = (0..group.len() as u64).collect();
    let known = &*shared;
    let found = super::in_parallel(&all, |i| {
        ASKED.set(Some(BTreeSet::new()));
        let t = infer(&group[i as usize], cx, known);
        (t, ASKED.take().unwrap_or_default())
    });
    let mut new: BTreeSet<Fact> = BTreeSet::new();
    for (body, found) in group.iter().zip(found) {
        let t = match found {
            Some((t, asked)) if asked.is_disjoint(&new) => t,
            _ => {
                ASKED.set(None);
                infer(body, cx, shared)
            }
        };
        shared.learn(body, &t, cx, &mut new);
        typed.push(t);
    }
}

/// Runs the inference over the whole program until callers and callees agree.
pub fn infer_all(bodies: &[Body], cx: &Context) -> (Vec<Typed>, Shared) {
    let mut shared = Shared::default();
    let mut typed: Vec<Typed> = Vec::new();
    for round in 0..3 {
        typed.clear();
        for group in bodies.chunks(AT_ONCE) {
            progress::TYPES.reached(round * bodies.len() + typed.len(), 3 * bodies.len());
            infer_group(group, cx, &mut shared, &mut typed);
        }
        collect_hints(bodies, &typed, cx, &mut shared);
        if !cx.program.image.told.types.records.is_empty() {
            shared.agreed = agreed(bodies, &typed, cx);
        }
    }
    collect_globals(bodies, &typed, cx, &mut shared);
    (typed, shared)
}

fn simple_type(e: &Expr, typed: &Typed, body: &Body, cx: &Context) -> Option<CType> {
    match e {
        Expr::Var(v) => Some(typed.vars[*v].clone()),
        Expr::Stack(k) => {
            let i = body.object_index(*k)?;
            let start = body.local_object(i).is_none_or(|l| l.start == *k);
            start.then(|| typed.objects[i].clone().pointer())
        }
        Expr::Addr(a) => super::emit::string_at(&cx.program.image, *a).map(|_| CType::Char.pointer()),
        _ => None,
    }
}

fn collect_hints(bodies: &[Body], typed: &[Typed], cx: &Context, shared: &mut Shared) {
    for (body, t) in bodies.iter().zip(typed) {
        body.func.for_each_expr(&mut |e| {
            e.visit(&mut |e| {
                if let Expr::Call(c) = e {
                    if let Callee::Address(f) = c.callee {
                        for (i, a) in c.args.iter().enumerate() {
                            if let Some(kind) = simple_type(a, t, body, cx).filter(|t| t.is_pointer() && !is_table(cx, t) && !is_followed(cx, t)) {
                                shared.hints.entry((f, i)).or_insert(kind);
                            }
                        }
                    }
                }
            })
        });
    }
}

/// Finds the structures that all the callers of a function pass to it.
fn agreed(bodies: &[Body], typed: &[Typed], cx: &Context) -> BTreeMap<(u64, usize), Option<CType>> {
    let mut out: BTreeMap<(u64, usize), Option<CType>> = BTreeMap::new();
    let mut note = |f: u64, i: usize, t: CType| {
        if matches!(&t, CType::Pointer(inner) if matches!(**inner, CType::Record(_))) && !is_followed(cx, &t) {
            let known = out.entry((f, i)).or_insert_with(|| Some(t.clone()));
            if known.as_ref() != Some(&t) {
                *known = None;
            }
        }
    };
    let outer = cx.program.image.outer().map(Place::Register);
    for (body, typed) in bodies.iter().zip(typed) {
        let type_of = |e: &Expr| match e {
            Expr::Var(v) => Some(typed.vars[*v].clone()),
            Expr::Addr(a) => cx.program.symbols.variables.get(a).map(|v| v.t.clone().pointer()),
            _ => None,
        };
        body.func.for_each_expr(&mut |e| {
            e.visit(&mut |e| {
                let Expr::Call(c) = e else { return };
                if let (Callee::Start | Callee::Later, Some(Expr::Addr(f)), Some(t)) = (&c.callee, c.args.get(1), c.types.first()) {
                    note(*f, 0, t.clone());
                }
                let Callee::Address(f) = c.callee else { return };
                for (i, t) in c.args.iter().enumerate().filter_map(|(i, a)| Some((i, type_of(a)?))) {
                    note(f, i, t);
                }
            })
        });
        // A function that is kept with the variables that it uses receives them.
        for s in body.func.blocks.iter().flat_map(|b| &b.stmts) {
            let Stmt::Store { addr: Expr::Var(v), value: Expr::Addr(f), .. } = s else { continue };
            if outer.is_some() && cx.signatures.get(f).and_then(|s| s.params.first()).map(|p| p.place) == outer {
                note(*f, 0, typed.vars[*v].clone());
            }
        }
    }
    out
}

/// Variables that hold the address of a function whose result is used, with the
/// type of the result.
fn giving_results(func: &Func) -> BTreeMap<VarId, CType> {
    fn look(e: &Expr, used: bool, word: u8, out: &mut BTreeMap<VarId, CType>) {
        if let Expr::Call(c) = e {
            if let (Callee::Pointer(p), true) = (&c.callee, used && c.size > 0) {
                if let Expr::Var(v) = **p {
                    out.insert(v, if c.float { CType::Float(c.size) } else { CType::Int(word, true) });
                }
            }
        }
        e.children().into_iter().for_each(|x| look(x, true, word, out));
    }
    let mut out = BTreeMap::new();
    for b in &func.blocks {
        for s in &b.stmts {
            let used = !matches!(s, Stmt::Eval(..));
            s.exprs().into_iter().for_each(|e| look(e, used, func.word, &mut out));
        }
        b.term.exprs().into_iter().for_each(|e| look(e, true, func.word, &mut out));
    }
    out
}

fn collect_globals(bodies: &[Body], typed: &[Typed], cx: &Context, shared: &mut Shared) {
    let mut globals: BTreeMap<u64, Usage> = BTreeMap::new();
    let mut note = |base: u64, offset: i64, indexed: bool, access: Option<(u8, bool)>, t: Option<CType>| {
        // Accesses at a fixed distance inside a named object belong to it.
        let at = base.wrapping_add(offset as u64);
        // `table[x - 1]` starts at the base, not before it.
        let inside = if indexed && offset < 0 { base } else { at };
        // Several elements at once can be past the end of an object, when the
        // index starts below zero.
        let around = || cx.program.object_containing(base).filter(|_| indexed);
        let start = cx.program.object_containing(inside).or_else(around).unwrap_or(if indexed { base } else { at });
        let usage = globals.entry(start).or_default();
        if let Some(a) = access {
            if !usage.sizes.contains(&a) {
                usage.sizes.push(a);
            }
        }
        usage.indexed |= indexed || at != start;
        match t {
            // What it leads to is called.
            Some(t @ CType::Method(_)) => usage.element = Some(t),
            Some(t) => _ = usage.element.get_or_insert(t),
            None => {}
        }
    };
    let called = CType::Method(Box::new(CType::Int(cx.program.image.abi.word(), true)));
    for (body, t) in bodies.iter().zip(typed) {
        let pointer = |e: &Expr| matches!(e, Expr::Var(v) if t.vars[*v].is_pointer());
        let mut look = |e: &Expr, value: Option<CType>| {
            fn walk(
                e: &Expr,
                pointer: &dyn Fn(&Expr) -> bool,
                note: &mut dyn FnMut(u64, i64, bool, Option<(u8, bool)>, Option<CType>),
                t: Option<CType>,
                called: &CType,
            ) {
                match e {
                    Expr::Load { addr, size, float } => {
                        let parts = split(addr, pointer);
                        if let Some(Expr::Addr(a)) = parts.base {
                            note(*a, parts.offset, !parts.terms.is_empty(), Some((*size, *float)), t);
                            parts.terms.iter().for_each(|x| walk(x.0, pointer, note, None, called));
                            return;
                        }
                        walk(addr, pointer, note, None, called);
                    }
                    Expr::Addr(a) => note(*a, 0, true, None, None),
                    Expr::Call(c) => {
                        for (i, a) in c.args.iter().enumerate() {
                            if let (Expr::Addr(x), Some(CType::Pointer(p))) = (a, c.declared(i)) {
                                let known = (**p != CType::Void).then(|| (**p).clone());
                                note(*x, 0, true, None, known);
                            } else {
                                walk(a, pointer, note, c.declared(i).cloned(), called);
                            }
                        }
                        if let Callee::Pointer(p) = &c.callee {
                            walk(p, pointer, note, Some(called.clone()), called);
                        }
                    }
                    _ => e.children().into_iter().for_each(|c| walk(c, pointer, note, None, called)),
                }
            }
            walk(e, &pointer, &mut note, value.filter(|t| t.is_pointer()), &called);
        };
        for b in &body.func.blocks {
            for s in &b.stmts {
                match s {
                    Stmt::Store { addr, size, float, value, .. } => {
                        let float = *float || body.func_is_float(value);
                        let access = Expr::Load { addr: Box::new(addr.clone()), size: *size, float };
                        look(&access, simple_type(value, t, body, cx));
                        look(value, None);
                    }
                    Stmt::Assign(v, e, _) => look(e, Some(t.vars[*v].clone())),
                    _ => s.exprs().into_iter().for_each(|e| look(e, None)),
                }
            }
            b.term.exprs().into_iter().for_each(|e| look(e, None));
        }
    }
    for body in bodies {
        body.func.for_each_expr(&mut |e| {
            e.visit(&mut |e| {
                let Expr::Call(c) = e else { return };
                for (i, a) in c.args.iter().enumerate() {
                    let Expr::Addr(a) = a else { continue };
                    let Some(usage) = globals.get_mut(a) else { continue };
                    let text = cx.program.image.c_string(*a).map_or(0, |t| t.len() as u64 + 1);
                    usage.binary |= cx.argument_extent(c, i).is_some_and(|n| n > text + 3);
                }
            })
        });
    }
    shared.globals = globals;
}
