//! Programs that work with objects, as their source has them.
//!
//! The compiler calls a member of an object through a table, checks the error
//! that comes back, and receives the value of a property through an address.
//! With the classes that the language pack knows, a property is a value again:
//! `text = box->Text`. The functions of the runtime that only store, convert or
//! release a value disappear in the same way.
//!
//! A value of any type, or variant, takes four words: its type, then the value
//! in the third one. Here a variant is followed as a whole, by its first word.
//! One that the code fills in itself, only to pass it to a function, is replaced
//! with what it contains.

use super::ir::*;
use super::Context;
use crate::ctype::CType;
use crate::image::Image;
use crate::objects::{is_variant, Action, Described, Meaning, Member, Objects};
use crate::model::Function;
use std::collections::{BTreeMap, BTreeSet};

/// A call to a member of an object.
#[derive(Debug, Clone, PartialEq)]
pub struct Site {
    pub class: Option<usize>,
    /// Place of the member in the table of the class.
    pub place: u32,
    pub member: Option<Member>,
    /// Words that an unknown member seems to remove from the stack.
    pub taken: Option<usize>,
}

/// The first members of every table count the users of the object.
const COUNTS: [u32; 2] = [4, 8];

impl Site {
    /// Words that the called function removes from the stack, when it is known.
    pub fn slots(&self, word: u8) -> Option<usize> {
        self.member.as_ref().map(|m| m.slots(word)).or(self.taken)
    }

    pub fn callee(&self) -> Callee {
        match &self.member {
            Some(m) => Callee::Member { name: m.name.clone(), action: m.action, function: m.function, number: None },
            None => Callee::Member { name: format!("method_{:x}", self.place), action: Action::Call, function: None, number: None },
        }
    }
}

impl Context<'_> {
    pub fn objects(&self) -> Option<&Objects> {
        let outline = self.program.outline.as_ref()?;
        Some(&outline.objects).filter(|o| !o.classes.is_empty())
    }

    /// What the program says about one of its functions.
    pub fn described_method(&self, addr: u64) -> Option<&Described> {
        self.objects()?.functions.get(&addr)
    }

    fn is_unnamed(&self, class: usize) -> bool {
        self.objects().is_some_and(|o| o.unnamed == Some(class))
    }
}

/// Global variables that always have an object of the same class: the code makes
/// it at the first use.
pub fn instances<'f>(cx: &Context, functions: impl Iterator<Item = &'f Function>) -> BTreeMap<u64, usize> {
    let mut found: BTreeMap<u64, usize> = BTreeMap::new();
    let Some(objects) = cx.objects() else { return found };
    let image = &cx.program.image;
    for f in functions {
        // The last values given to a call.
        let mut last = [None; 2];
        for i in f.instructions() {
            match (i.name, &i.operands[..]) {
                ("push", [crate::x64::Operand::Imm(v)]) => last = [last[1], Some(*v as u64 & u64::from(u32::MAX))],
                ("call", _) => {
                    if let [Some(place), Some(description)] = last {
                        let global = image.section_at(place).is_some() && !image.is_code(place);
                        if let Some(class) = objects.described(image, description).filter(|_| global) {
                            found.insert(place, class);
                        }
                    }
                    last = [None; 2];
                }
                ("mov" | "lea", _) => {}
                _ => last = [None; 2],
            }
        }
    }
    found
}

/// The parameter whose address a function of the runtime also returns.
pub fn returned_address(cx: &Context, call: &Call) -> Option<usize> {
    let Callee::Import(name) = &call.callee else { return None };
    cx.objects()?;
    match cx.program.pack.meaning(name)? {
        Meaning::Store { to, variant: true, .. } | Meaning::Into { to, variant: true } => Some(to),
        Meaning::Call(object) => object.checked_sub(1),
        Meaning::Index => Some(0),
        Meaning::Operate { .. } if call.args.len() == 3 => Some(0),
        _ => None,
    }
}

/// What a variant in the stack holds.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Content {
    /// The code wrote this type in it, and the value next to it.
    Type(u16),
    /// A value of a type that nothing tells.
    Whole,
    /// It depends on how the code came here.
    Unclear,
}

const EMPTY: u16 = 0;
/// Where a variant has its value.
pub const VALUE: i64 = 8;
/// Added to the type of a value: an array, or the address of the value.
const ARRAY: u16 = 0x2000;
pub const REFERENCE: u16 = 0x4000;
/// Added to the type of a constant that is compared.
const COMPARED: u16 = 0x8000;
const ERROR: u16 = 10;
/// Error number of an argument that the source leaves out.
pub const MISSING: u64 = 0x8002_0004;

#[derive(Clone, Default, PartialEq)]
struct State {
    contents: BTreeMap<i64, Content>,
    /// Addresses and constants that the code wrote in the stack.
    written: BTreeMap<i64, Expr>,
    /// Variables that hold the object that the function belongs to.
    own: BTreeSet<VarId>,
    /// Variables that hold its lowest byte.
    own_bytes: BTreeSet<VarId>,
    /// Variables that hold a part of the stack that nothing wrote.
    unset: BTreeSet<VarId>,
    /// Places where the code copied such a part.
    unset_places: BTreeSet<i64>,
    /// Places written since the last call.
    fresh: BTreeSet<i64>,
    /// Variables that hold an object that a global variable always has.
    present: BTreeSet<VarId>,
    /// Variables that hold a copy of a place of the stack: what it contained.
    copies: BTreeMap<VarId, (Content, Option<Expr>)>,
}

impl State {
    /// Keeps what both agree on. Returns whether something changed.
    fn merge(&mut self, other: &State) -> bool {
        let before = self.clone();
        for (k, c) in &mut self.contents {
            *c = match (*c, other.contents.get(k)) {
                (a, Some(b)) if a == *b => a,
                // Nothing is a value like the others.
                (Content::Whole | Content::Type(EMPTY), Some(Content::Whole | Content::Type(EMPTY))) => Content::Whole,
                _ => Content::Unclear,
            };
        }
        for k in other.contents.keys() {
            self.contents.entry(*k).or_insert(Content::Unclear);
        }
        self.written.retain(|k, e| other.written.get(k) == Some(e));
        self.own.retain(|v| other.own.contains(v));
        self.own_bytes.retain(|v| other.own_bytes.contains(v));
        self.fresh.clear();
        self.present.retain(|v| other.present.contains(v));
        self.unset.retain(|v| other.unset.contains(v));
        self.unset_places.retain(|k| other.unset_places.contains(k));
        self.copies.retain(|v, c| other.copies.get(v) == Some(c));
        *self != before
    }

    /// Whether a value has no meaning for the program.
    fn is_unset(&self, e: &Expr) -> bool {
        match e {
            Expr::Var(v) => self.unset.contains(v),
            Expr::Load { addr, size: 4, .. } => matches!(**addr, Expr::Stack(k) if self.unset_places.contains(&k) || k < 0 && !self.contents.contains_key(&k)),
            _ => false,
        }
    }

    /// What a value copies from the stack.
    fn copied(&self, e: &Expr) -> Option<(Content, Option<Expr>)> {
        match e {
            Expr::Var(v) => self.copies.get(v).cloned(),
            Expr::Load { addr, size: 4, .. } => match **addr {
                Expr::Stack(k) => Some((*self.contents.get(&k)?, self.written.get(&k).cloned())),
                _ => None,
            },
            _ => None,
        }
    }

    fn store(&mut self, k: i64, size: u8, value: &Expr) {
        let copied = self.copied(value).filter(|_| size == 4);
        if self.is_unset(value) {
            self.unset_places.insert(k);
        } else {
            self.unset_places.remove(&k);
        }
        self.fresh.insert(k);
        let end = k + i64::from(size);
        self.written.retain(|&at, _| at >= end || at + 4 <= k);
        if matches!(value, Expr::Stack(_) | Expr::Addr(_) | Expr::Const(..)) {
            self.written.insert(k, value.clone());
        }
        if let Some((content, written)) = copied {
            self.written.extend(written.map(|e| (k, e)));
            self.contents.insert(k, content);
            return;
        }
        let content = match value.as_const() {
            Some(t) if size == 2 || size == 4 => Content::Type(t as u16),
            _ => Content::Whole,
        };
        self.contents.insert(k, content);
    }
}

struct Pass<'a> {
    cx: &'a Context<'a>,
    /// The function belongs to an object, its first parameter.
    method: bool,
    /// Places that nothing but the members of objects changes.
    outputs: BTreeSet<i64>,
    /// What the code reads where an unknown member can write its result, by the
    /// address of the call: size, and whether it is a floating point number.
    read: BTreeMap<u64, (u8, bool)>,
}

/// Rewrites a function whose stack addresses are known. `handlers` are the
/// blocks where an error leads. Returns whether the program works with objects.
pub fn simplify(cx: &Context, func: &mut Func, handlers: &BTreeSet<BlockId>) -> bool {
    if cx.objects().is_none() {
        return false;
    }
    drop_checks(cx, func);
    drop_runtime_frame(func);
    let pass = Pass { cx, method: cx.described_method(func.addr).is_some_and(|d| d.class.is_some()), outputs: outputs(cx, func), read: read_results(cx, func) };
    let mut whole: BTreeSet<i64> = BTreeSet::new();
    let mut inputs = pass.states(func, handlers, &whole);
    if !handlers.is_empty() {
        // An error can happen after any of the changes.
        let states = inputs.iter().flatten();
        whole = states.flat_map(|s| &s.contents).filter(|c| *c.1 != Content::Type(EMPTY)).map(|c| *c.0).collect();
        inputs = pass.states(func, handlers, &whole);
    }
    for (b, input) in inputs.into_iter().enumerate() {
        let mut state = input.unwrap_or_default();
        let stmts = std::mem::take(&mut func.blocks[b].stmts);
        let mut out = Vec::with_capacity(stmts.len());
        for s in stmts {
            pass.step(&mut state, s, func, &mut out);
        }
        func.blocks[b].stmts = out;
        let mut term = std::mem::replace(&mut func.blocks[b].term, Term::Stop);
        for e in term.exprs_mut() {
            e.visit_mut(&mut |e| pass.show_present(&state, e));
            pass.clean(&state, e);
        }
        func.blocks[b].term = term;
    }
    true
}

/// The compiler checks numbers and positions in arrays. When something is wrong,
/// the code calls a function that never returns.
fn drop_checks(cx: &Context, func: &mut Func) {
    let pack = cx.program.pack;
    let fails = |b: &Block| {
        let call = b.stmts.iter().find_map(|s| match s {
            Stmt::Assign(_, Expr::Call(c), _) | Stmt::Eval(Expr::Call(c), _) => Some(c),
            _ => None,
        });
        let name = match call.map(|c| &c.callee) {
            Some(Callee::Import(name)) => name,
            _ => return false,
        };
        matches!(b.term, Term::Stop) && pack.never_returns(name) && pack.meaning(name) == Some(Meaning::Nothing)
    };
    let fails: Vec<bool> = func.blocks.iter().map(fails).collect();
    for b in &mut func.blocks {
        let next = match &b.term {
            Term::Branch(_, yes, no) if fails[*yes] && !fails[*no] => *no,
            Term::Branch(_, yes, no) if fails[*no] && !fails[*yes] => *yes,
            _ => continue,
        };
        b.term = Term::Jump(next);
    }
}

fn calls(func: &Func) -> impl Iterator<Item = (BlockId, usize, &Call)> {
    let all = func.blocks.iter().enumerate().flat_map(|(b, block)| block.stmts.iter().enumerate().map(move |(i, s)| (b, i, s)));
    all.filter_map(|(b, i, s)| match s {
        Stmt::Assign(_, Expr::Call(c), _) | Stmt::Eval(Expr::Call(c), _) => Some((b, i, &**c)),
        _ => None,
    })
}

/// Where an unknown member can write its result: its last argument.
fn output(cx: &Context, c: &Call) -> Option<i64> {
    let unknown = matches!(c.callee, Callee::Member { .. }) && cx.calls.members.get(&c.site)?.member.is_none();
    match c.args.last() {
        Some(Expr::Stack(k)) if unknown && c.args.len() > 1 => Some(*k),
        _ => None,
    }
}

fn outputs(cx: &Context, func: &Func) -> BTreeSet<i64> {
    let calls: Vec<&Call> = calls(func).map(|c| c.2).collect();
    let mut found: BTreeSet<i64> = calls.iter().filter_map(|c| output(cx, c)).collect();
    for s in func.blocks.iter().flat_map(|b| &b.stmts) {
        if let Stmt::Store { addr: Expr::Stack(k), value, .. } = s {
            if !value.is_const(0) {
                found.remove(k);
            }
        }
    }
    for c in calls {
        let frees = matches!(&c.callee, Callee::Import(n) if matches!(cx.program.pack.meaning(n), Some(Meaning::Free { .. })));
        let own = output(cx, c);
        for a in c.args.iter().filter(|_| !frees) {
            if let Expr::Stack(k) = a {
                if own != Some(*k) {
                    found.remove(k);
                }
            }
        }
    }
    found
}

fn read_results(cx: &Context, func: &Func) -> BTreeMap<u64, (u8, bool)> {
    let sites = calls(func).filter_map(|(b, i, c)| Some((c.site, b, i, output(cx, c)?)));
    sites.filter_map(|(site, b, i, k)| Some((site, first_read(func, b, i + 1, k)?))).collect()
}

/// How the code reads a place of the stack next, after a statement.
fn first_read(func: &Func, block: BlockId, after: usize, k: i64) -> Option<(u8, bool)> {
    /// Blocks to look at. The value is read at once, or after a check.
    const NEAR: usize = 12;
    let mut queue = std::collections::VecDeque::from([(block, after)]);
    let mut seen: BTreeSet<BlockId> = BTreeSet::new();
    for _ in 0..NEAR {
        let (b, from) = queue.pop_front()?;
        let mut found = None;
        let mut look = |e: &Expr| {
            e.visit(&mut |e| match e {
                Expr::Load { addr, size, float } if **addr == Expr::Stack(k) => found = found.or(Some((*size, *float))),
                _ => {}
            })
        };
        let mut replaced = false;
        for s in &func.blocks[b].stmts[from..] {
            s.exprs().into_iter().for_each(&mut look);
            replaced = matches!(s, Stmt::Store { addr: Expr::Stack(x), .. } if *x == k);
            if replaced {
                break;
            }
        }
        if !replaced {
            func.blocks[b].term.exprs().into_iter().for_each(&mut look);
        }
        if found.is_some() {
            return found;
        }
        if !replaced {
            queue.extend(func.blocks[b].term.targets().into_iter().filter(|t| seen.insert(*t)).map(|t| (t, 0)));
        }
    }
    None
}

/// The runtime keeps where an error leads between the local variables and the
/// frame pointer of the caller. The start of the function tells the system where.
fn drop_runtime_frame(func: &mut Func) {
    /// Where the function saves the frame pointer.
    const END: i64 = -4;
    let start = func.blocks.iter().flat_map(|b| &b.stmts).find_map(|s| match s {
        Stmt::Store { addr: Expr::Thread(_), value: Expr::Stack(k), .. } => Some(*k),
        _ => None,
    });
    let Some(start) = start.filter(|s| *s < END) else { return };
    for b in &mut func.blocks {
        b.stmts.retain(|s| !matches!(s, Stmt::Store { addr: Expr::Stack(k), .. } if (start..END).contains(k)));
    }
}

impl Pass<'_> {
    fn states(&self, func: &mut Func, handlers: &BTreeSet<BlockId>, whole: &BTreeSet<i64>) -> Vec<Option<State>> {
        let mut inputs: Vec<Option<State>> = vec![None; func.blocks.len()];
        inputs[0] = Some(State::default());
        let vars = func.vars.len();
        let mut queue = vec![0];
        while let Some(b) = queue.pop() {
            let Some(mut state) = inputs[b].clone() else { continue };
            let mut out = Vec::new();
            for s in func.blocks[b].stmts.clone() {
                out.clear();
                self.step(&mut state, s, func, &mut out);
            }
            for t in func.blocks[b].term.targets() {
                let mut state = state.clone();
                if handlers.contains(&t) {
                    state.written.clear();
                    let changed = state.contents.iter_mut().filter(|c| whole.contains(c.0));
                    changed.for_each(|c| *c.1 = Content::Whole);
                }
                match &mut inputs[t] {
                    None => inputs[t] = Some(state),
                    Some(old) => {
                        if !old.merge(&state) {
                            continue;
                        }
                    }
                }
                queue.push(t);
            }
        }
        func.vars.truncate(vars);
        inputs
    }

    /// Whether a value is the object that the function belongs to.
    fn is_own(&self, state: &State, e: &Expr) -> bool {
        match e {
            Expr::Var(v) => state.own.contains(v),
            Expr::Load { addr, size: 4, .. } => self.method && **addr == Expr::Stack(4),
            _ => false,
        }
    }

    /// The lowest byte of that object, with its mark or without it.
    fn is_own_byte(&self, state: &State, e: &Expr) -> bool {
        match e {
            Expr::Var(v) => state.own_bytes.contains(v),
            Expr::Cast(Cast::Trunc, 4, 1, x) => self.is_own(state, x),
            Expr::Bin(Bin::And, 1, x, mask) => mask.is_const(0xfe) && self.is_own_byte(state, x),
            _ => false,
        }
    }

    /// Whether a value is an object that a global variable always has.
    fn is_present(&self, state: &State, e: &Expr) -> bool {
        match e {
            Expr::Var(v) => state.present.contains(v),
            Expr::Load { addr, size: 4, .. } => matches!(**addr, Expr::Addr(a) | Expr::Const(a, _) if self.cx.instances.contains_key(&a)),
            _ => false,
        }
    }

    /// Tests of an object that is always there have a known result.
    fn show_present(&self, state: &State, e: &mut Expr) {
        let Expr::Flags { op: FlagOp::Sub | FlagOp::Logic, a, b, result, .. } = &mut *e else { return };
        let present = |e: &Expr| match e {
            // Tests compare a value with itself.
            Expr::Bin(Bin::And, _, x, y) => self.is_present(state, x) && self.is_present(state, y),
            e => self.is_present(state, e),
        };
        if !present(a) || present(b) && a != b {
            return;
        }
        for x in [a, b, result] {
            x.visit_mut(&mut |x| {
                if self.is_present(state, x) {
                    *x = Expr::int(1, 4);
                }
            });
        }
    }

    /// The caller gives the object with a mark in its lowest bit. The data that
    /// the system keeps for errors is not in the source either.
    fn clean(&self, state: &State, e: &mut Expr) {
        e.visit_mut(&mut |e| match e {
            Expr::Bin(Bin::And, 4, x, mask) if self.is_own(state, x) => match mask.as_const() {
                Some(1) => *e = Expr::int(0, 4),
                Some(0xffff_fffe) => *e = std::mem::replace(&mut **x, Expr::int(0, 4)),
                _ => {}
            },
            // The same in the lowest byte of a register.
            Expr::Bin(Bin::Or, 4, high, low) => match (&**high, &**low) {
                (Expr::Bin(Bin::And, 4, x, kept), Expr::Cast(Cast::Zext, 1, 4, low))
                    if kept.is_const(0xffff_ff00) && self.is_own(state, x) && self.is_own_byte(state, low) =>
                {
                    *e = (**x).clone();
                }
                _ => {}
            },
            Expr::Load { addr, size, float: false } if matches!(**addr, Expr::Thread(_)) => *e = Expr::int(0, *size),
            _ => {}
        });
    }

    fn step(&self, state: &mut State, mut s: Stmt, func: &mut Func, out: &mut Vec<Stmt>) {
        for e in s.exprs_mut() {
            e.visit_mut(&mut |e| self.show_present(state, e));
            self.clean(state, e);
        }
        match s {
            Stmt::Store { addr: Expr::Thread(_), .. } => return,
            Stmt::Assign(result, Expr::Call(call), from) => return self.call(state, *call, Some(result), from, func, out),
            Stmt::Eval(Expr::Call(call), from) => return self.call(state, *call, None, from, func, out),
            _ => {}
        }
        self.note(state, &s);
        out.push(s);
    }

    fn note(&self, state: &mut State, s: &Stmt) {
        match s {
            Stmt::Store { addr: Expr::Stack(k), size, value, .. } => state.store(*k, *size, value),
            Stmt::Assign(v, e, _) => {
                match state.copied(e) {
                    Some(copy) => drop(state.copies.insert(*v, copy)),
                    None => drop(state.copies.remove(v)),
                }
                if state.is_unset(e) {
                    state.unset.insert(*v);
                } else {
                    state.unset.remove(v);
                }
                if self.is_present(state, e) {
                    state.present.insert(*v);
                } else {
                    state.present.remove(v);
                }
                if self.is_own_byte(state, e) {
                    state.own_bytes.insert(*v);
                } else {
                    state.own_bytes.remove(v);
                }
                if self.is_own(state, e) {
                    state.own.insert(*v);
                } else {
                    state.own.remove(v);
                }
            }
            _ => {}
        }
    }

    fn call(&self, state: &mut State, mut call: Call, result: Option<VarId>, from: Origins, func: &mut Func, out: &mut Vec<Stmt>) {
        let mut out = Written { pass: self, state, func, out, result, from };
        match &call.callee {
            Callee::Member { .. } => {
                let Some(site) = self.cx.calls.members.get(&call.site) else { return out.keep(call) };
                out.member(call, site);
            }
            Callee::Import(name) => match self.cx.program.pack.meaning(name) {
                Some(meaning) => out.library(call, meaning),
                None => {
                    out.values(&mut call, None);
                    out.keep(call);
                }
            },
            _ => {
                out.temporaries(&mut call);
                out.guess(&mut call);
                out.keep(call);
            }
        }
    }
}

/// Where the statements that replace a call go.
struct Written<'p, 'c, 'o> {
    pass: &'p Pass<'c>,
    state: &'o mut State,
    func: &'o mut Func,
    out: &'o mut Vec<Stmt>,
    result: Option<VarId>,
    from: Origins,
}

impl Written<'_, '_, '_> {
    fn push(&mut self, s: Stmt) {
        self.pass.note(self.state, &s);
        self.out.push(s);
    }

    fn keep(&mut self, mut call: Call) {
        if let (Callee::Import(name), None) = (&call.callee, &call.result) {
            let declared = self.pass.cx.program.pack.prototype(name, &self.pass.cx.program.image).map(|p| p.result);
            call.result = declared.filter(|t| matches!(t, CType::Truth(_)));
        }
        self.state.fresh.clear();
        let call = Expr::Call(Box::new(call));
        self.push(match self.result {
            Some(v) => Stmt::Assign(v, call, self.from.clone()),
            None => Stmt::Eval(call, self.from.clone()),
        });
    }

    /// Gives the result of the call another value.
    fn finish(&mut self, value: Expr) {
        if let Some(v) = self.result {
            self.push(Stmt::Assign(v, value, Origins::default()));
        }
    }

    /// Writes the result of a call where an address leads.
    fn receive(&mut self, to: Expr, mut call: Call, t: CType) {
        let word = self.func.word;
        // Nothing tells what it is when the type is `void`: it takes one word.
        (call.size, call.float) = (if t == CType::Void { word } else { t.size(word) }, t.is_float());
        let whole = is_variant(&t);
        call.result = Some(t).filter(|t| *t != CType::Void);
        let v = self.func.new_var(call.size, Origin::Temp);
        self.func.vars[v].float = call.float;
        let (size, float) = (call.size, call.float);
        self.push(Stmt::Assign(v, Expr::Call(Box::new(call)), self.from.clone()));
        self.push(Stmt::Store { addr: to.clone(), size, float, value: Expr::Var(v), from: self.from.clone() });
        if let (Expr::Stack(k), true) = (to, whole) {
            self.state.contents.insert(k, Content::Whole);
        }
    }

    /// The value of the variant at an address, with its type.
    fn variant(&self, addr: &Expr) -> Option<(Expr, CType)> {
        let whole = || Some((Expr::load(addr.clone(), 4), crate::objects::variant()));
        let Expr::Stack(k) = addr else { return whole() };
        let known = |at: i64| self.state.written.get(&at).cloned();
        // The memory of the caller has nothing to do with this.
        let content = self.state.contents.get(k).copied().unwrap_or(if *k >= 0 { Content::Whole } else { Content::Unclear });
        let t = match content {
            Content::Unclear => return None,
            Content::Whole | Content::Type(EMPTY) => return whole(),
            Content::Type(t) => t & !COMPARED,
        };
        let place = Expr::Stack(k + VALUE);
        if t & REFERENCE == 0 {
            let missing = known(k + VALUE).filter(|e| t == ERROR && e.is_const(MISSING));
            return missing.map(|e| (e, crate::objects::variant())).or_else(|| typed(place, t));
        }
        let to = known(k + VALUE).unwrap_or_else(|| Expr::load(place, 4));
        if t & !REFERENCE == 12 { self.variant(&to) } else { typed(to, t & !REFERENCE) }
    }

    /// Replaces the addresses of variants with their values. `except` is the
    /// parameter that receives the result.
    fn values(&self, call: &mut Call, except: Option<usize>) {
        for i in 0..call.args.len() {
            let variant = call.types.get(i).is_some_and(|t| is_variant(t) || matches!(t, CType::Pointer(t) if is_variant(t)));
            if !variant || except == Some(i) {
                continue;
            }
            if let Some((value, t)) = self.variant(&call.args[i]) {
                (call.args[i], call.types[i]) = (value, t);
            }
        }
        let missing = |a: &Expr| a.is_const(MISSING);
        while call.args.last().is_some_and(missing) {
            call.args.pop();
            call.types.pop();
        }
        call.guessed_from = call.guessed_from.min(call.args.len());
    }

    /// The same for a function of the program, which can also change what it
    /// receives: only variants made for the call are values.
    fn temporaries(&mut self, call: &mut Call) {
        for i in 0..call.args.len() {
            let Expr::Stack(k) = call.args[i] else { continue };
            let filled = matches!(self.state.contents.get(&k), Some(Content::Type(t)) if *t != EMPTY);
            let variant = call.types.get(i).is_some_and(|t| matches!(t, CType::Pointer(t) if is_variant(t)));
            if let Some((value, t)) = self.variant(&call.args[i]).filter(|_| variant && filled) {
                (call.args[i], call.types[i]) = (value, t);
            } else if !filled {
                // The function can write there.
                self.state.contents.insert(k, Content::Whole);
            }
        }
    }

    /// Finds the variants that the code copied whole for a member that nothing
    /// describes: four words, where nothing wrote the second one and the last.
    fn copied(&self, call: &mut Call) {
        let mut i = 0;
        while i + 4 <= call.args.len() {
            let words = &call.args[i..i + 4];
            let t = words[0].as_const().filter(|t| (2..=u64::from(u16::MAX)).contains(t)).map(|t| t as u16 & !COMPARED);
            if let Some(t) = t.filter(|_| self.state.is_unset(&words[1]) && self.state.is_unset(&words[3])) {
                let value = words[2].clone();
                let t = match t {
                    ERROR if value.is_const(MISSING) => crate::objects::variant(),
                    8 => super::emit::wide_text(),
                    11 => CType::Truth(2),
                    2 => CType::Int(2, true),
                    _ => CType::Void,
                };
                call.args.splice(i..i + 4, [value]);
                call.types.resize(call.types.len().max(i + 4), CType::Void);
                call.types.splice(i..i + 4, [t]);
            }
            i += 1;
        }
    }

    /// Finds the variants given to a member that nothing describes: a type, then
    /// a value two words further, and nothing between them.
    fn guess(&self, call: &mut Call) {
        for (i, a) in call.args.iter_mut().enumerate() {
            let Expr::Stack(k) = *a else { continue };
            let filled = matches!(self.state.contents.get(&k), Some(Content::Type(t)) if *t != EMPTY);
            let fresh = |at: i64| self.state.fresh.contains(&at);
            let missing = || self.state.contents.get(&k) == Some(&Content::Type(ERROR)) && self.state.written.get(&(k + VALUE)).is_some_and(|e| e.is_const(MISSING));
            if !filled || !(missing() || fresh(k) && fresh(k + VALUE) && !fresh(k + 4)) {
                continue;
            }
            if let Some((value, t)) = self.variant(a) {
                call.types.resize(call.types.len().max(i + 1), CType::Void);
                (*a, call.types[i]) = (value, t);
            }
        }
    }

    /// Where an unknown member writes its result, with its type: the last
    /// argument is a place that holds nothing yet.
    fn output(&self, call: &Call) -> Option<(Expr, CType)> {
        let k = output(self.pass.cx, call)?;
        if self.state.contents.get(&k) != Some(&Content::Type(EMPTY)) && !self.pass.outputs.contains(&k) {
            return None;
        }
        let t = match self.pass.read.get(&call.site) {
            Some((size, true)) => CType::Float(*size),
            Some((size @ (1 | 2 | 8), false)) => CType::Int(*size, true),
            _ => CType::Void,
        };
        Some((Expr::Stack(k), t))
    }

    fn member(&mut self, mut call: Call, site: &Site) {
        if COUNTS.contains(&site.place) {
            return self.finish(Expr::int(0, 4));
        }
        let Some(member) = &site.member else {
            let output = self.output(&call);
            if output.is_some() {
                call.args.pop();
                call.types.truncate(call.args.len());
            }
            self.temporaries(&mut call);
            self.copied(&mut call);
            self.guess(&mut call);
            call.guessed_from = call.guessed_from.min(call.args.len());
            if let Some((to, t)) = output {
                self.receive(to, call, t);
                return self.finish(Expr::int(0, 4));
            }
            let result = self.result.take();
            self.keep(call);
            self.result = result;
            return self.finish(Expr::int(0, 4));
        };
        let unnamed = site.class.is_some_and(|c| self.pass.cx.is_unnamed(c));
        let output = member.result.clone().filter(|_| !member.direct);
        let to = output.as_ref().and_then(|_| {
            call.types.pop();
            call.args.pop()
        });
        self.values(&mut call, None);
        if unnamed && !call.args.is_empty() {
            call.args.remove(0);
            call.types.remove(0);
            call.callee = match member.action {
                Action::Get => Callee::Member { name: member.name.clone(), action: Action::Name, function: None, number: None },
                _ => Callee::Member { name: member.name.clone(), action: Action::Function, function: None, number: None },
            };
        }
        call.guessed_from = call.args.len();
        if member.direct {
            call.result = member.result.clone();
            return self.keep(call);
        }
        match (output, to) {
            (Some(t), Some(to)) => self.receive(to, call, t),
            _ => {
                let result = self.result.take();
                self.keep(call);
                self.result = result;
            }
        }
        self.finish(Expr::int(0, 4));
    }

    fn library(&mut self, mut call: Call, meaning: Meaning) {
        let image = &self.pass.cx.program.image;
        let objects = self.pass.cx.objects();
        let class = |e: Option<&Expr>| {
            let addr = match e? {
                Expr::Const(a, _) | Expr::Addr(a) => *a,
                _ => return None,
            };
            Some((objects?, addr))
        };
        match meaning {
            Meaning::Nothing => self.finish(Expr::Unknown(4, 0)),
            Meaning::Free { .. } => {
                for a in &call.args {
                    if let Expr::Stack(k) = a {
                        self.state.contents.insert(*k, Content::Type(EMPTY));
                    }
                }
                self.finish(Expr::Unknown(4, 0));
            }
            Meaning::Keep(i) => {
                self.values(&mut call, None);
                let Some(value) = call.args.get(i).cloned() else { return self.keep(call) };
                self.finish(value);
            }
            Meaning::Convert => {
                self.values(&mut call, None);
                let found = class(call.args.get(1)).and_then(|(o, addr)| Some(o.reference(o.identified(image, addr)?)));
                let Some(value) = call.args.first().cloned() else { return self.keep(call) };
                let size = self.func.size_of(&value);
                match found {
                    Some(t) if size == 4 => {
                        call.callee = Callee::Same;
                        (call.args, call.types, call.guessed_from) = (vec![value], vec![CType::Void], 1);
                        call.result = Some(t);
                        self.keep(call);
                    }
                    _ => self.finish(value),
                }
            }
            Meaning::New | Meaning::Create => {
                let found = class(call.args.first()).and_then(|(o, addr)| o.described(image, addr).map(|c| (o, c)));
                let (Some((objects, c)), to) = (found, call.args.get(1).cloned()) else { return self.keep(call) };
                call.callee = Callee::Member { name: objects.classes[c].name.clone(), action: Action::New, function: None, number: None };
                (call.args, call.types, call.guessed_from) = (Vec::new(), Vec::new(), 0);
                let t = objects.reference(c);
                match to.filter(|_| meaning == Meaning::Create) {
                    Some(Expr::Addr(a) | Expr::Const(a, _)) if self.pass.cx.instances.contains_key(&a) => self.finish(Expr::int(0, 4)),
                    Some(to) => {
                        self.receive(to, call, t);
                        self.finish(Expr::int(0, 4));
                    }
                    None => {
                        call.result = Some(t);
                        self.keep(call);
                    }
                }
            }
            Meaning::Operate { symbol } => {
                let to = (call.args.len() == 3).then(|| {
                    call.types.remove(0);
                    call.args.remove(0)
                });
                self.values(&mut call, None);
                if call.args.len() == 2 {
                    call.args.swap(0, 1);
                    call.types.swap(0, 1);
                }
                call.guessed_from = call.args.len();
                if !symbol.is_empty() {
                    call.callee = Callee::Member { name: symbol.to_string(), action: Action::Operator, function: None, number: None };
                    call.result = to.is_none().then_some(CType::Truth(4));
                }
                match to {
                    Some(to) => {
                        self.receive(to.clone(), call, crate::objects::variant());
                        self.finish(to);
                    }
                    None => self.keep(call),
                }
            }
            Meaning::Store { to, value, variant } => {
                let (Some(to), Some(from)) = (call.args.get(to).cloned(), call.args.get(value).cloned()) else { return self.keep(call) };
                if to.any(&mut |e| matches!(e, Expr::Unknown(..))) {
                    return self.keep(call);
                }
                if !variant {
                    let v = self.func.new_var(4, Origin::Temp);
                    self.push(Stmt::Assign(v, from, self.from.clone()));
                    self.push(Stmt::Store { addr: to, size: 4, float: false, value: Expr::Var(v), from: self.from.clone() });
                    return self.finish(Expr::Var(v));
                }
                let Some((value, _)) = self.variant(&from) else { return self.keep(call) };
                let size = self.func.size_of(&value);
                let value = if size == 4 && !matches!(value, Expr::Load { float: true, .. }) { value } else { Expr::Cast(Cast::Boxed, size, 4, Box::new(value)) };
                self.push(Stmt::Store { addr: to.clone(), size: 4, float: false, value, from: self.from.clone() });
                if let Expr::Stack(k) = to {
                    self.state.contents.insert(k, Content::Whole);
                }
                self.finish(to);
            }
            Meaning::Into { to, variant } => {
                let Some(place) = call.args.get(to).cloned() else { return self.keep(call) };
                self.values(&mut call, Some(to));
                if to < call.args.len() {
                    call.args.remove(to);
                    call.types.remove(to);
                }
                call.guessed_from = call.args.len();
                let own = match &call.callee {
                    Callee::Import(name) => self.pass.cx.library(name).and_then(|s| s.prototype).map(|p| p.result),
                    _ => None,
                };
                let t = if variant { crate::objects::variant() } else { own.unwrap_or(CType::Int(4, true)) };
                self.receive(place.clone(), call, t);
                let value = match (variant, self.out.last()) {
                    (false, Some(Stmt::Store { value, .. })) => value.clone(),
                    _ => place,
                };
                self.finish(value);
            }
            Meaning::Index => {
                let to = call.args.first().cloned();
                call.callee = Callee::Member { name: String::new(), action: Action::Get, function: None, number: None };
                self.late(call, 1, None, to);
            }
            Meaning::Call(object) | Meaning::Put(object) => {
                let to = object.checked_sub(1).and_then(|i| call.args.get(i).cloned());
                let name = match call.args.get(object + 1) {
                    Some(Expr::Addr(a) | Expr::Const(a, _)) => Some(match name_at(image, *a) {
                        Some(name) => (name, None),
                        None => (format!("member_{:x}", *a as u32), Some(*a as u32 as i32)),
                    }),
                    _ => None,
                };
                let Some((name, number)) = name else {
                    self.values(&mut call, object.checked_sub(1));
                    return self.keep(call);
                };
                let action = if meaning == Meaning::Put(object) { Action::Put } else { Action::Call };
                call.callee = Callee::Member { name, action, function: None, number };
                self.late(call, object, Some(object + 1), to);
            }
            Meaning::Raise => {
                let name = match call.args.get(1) {
                    Some(Expr::Const(id, _)) => format!("event_{id:x}"),
                    _ => return self.keep(call),
                };
                call.callee = Callee::Member { name, action: Action::Raise, function: None, number: None };
                self.late(call, 0, Some(1), None);
            }
        }
    }

    /// A call that tells the object at a position, the name of the member, how
    /// many values follow, and these values.
    fn late(&mut self, mut call: Call, object: usize, name: Option<usize>, to: Option<Expr>) {
        self.values(&mut call, to.as_ref().map(|_| object - 1));
        let first = match (name, &call.callee) {
            // Changing a property takes one value, without a count.
            (Some(n), Callee::Member { action: Action::Put, .. }) => n + 1,
            (Some(n), _) => n + 2,
            (None, _) => object + 2,
        };
        let kept = |i: &usize| *i == object || *i >= first;
        let args = std::mem::take(&mut call.args);
        call.args = args.into_iter().enumerate().filter(|a| kept(&a.0)).map(|a| a.1).collect();
        let types = std::mem::take(&mut call.types);
        call.types = types.into_iter().enumerate().filter(|t| kept(&t.0)).map(|t| t.1).collect();
        call.guessed_from = call.args.len();
        match to {
            Some(to) => {
                self.receive(to.clone(), call, crate::objects::variant());
                self.finish(to);
            }
            None => self.keep(call),
        }
    }
}

/// The name of a member in the constants of the program.
fn name_at(image: &Image, addr: u64) -> Option<String> {
    /// Longest name of the language.
    const LONGEST: usize = 255;
    let units = image.bytes_at(addr).chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]]));
    let name: Vec<u16> = units.take(LONGEST + 1).take_while(|u| *u != 0).collect();
    let name = String::from_utf16(&name).ok()?;
    let valid = !name.is_empty() && name.len() <= LONGEST && name.chars().all(|c| c.is_alphanumeric() || c == '_');
    valid.then_some(name)
}

/// Bytes that a value takes, by the type that a variant gives it.
pub fn value_size(t: u16) -> i64 {
    match t {
        _ if t & ARRAY != 0 => 4,
        16 | 17 => 1,
        2 | 11 | 18 => 2,
        5..=7 => 8,
        12 | 14 => i64::from(crate::objects::VARIANT_SIZE),
        _ => 4,
    }
}

/// The value of a known type at an address.
fn typed(at: Expr, t: u16) -> Option<(Expr, CType)> {
    if t & ARRAY != 0 {
        return Some((Expr::load(at, 4), CType::Void));
    }
    let load = |t: CType| {
        let e = Expr::Load { addr: Box::new(at.clone()), size: t.size(4), float: t.is_float() };
        Some((e, t))
    };
    match t {
        1 => Some((Expr::int(0, 4), CType::Void.pointer())),
        2 => load(CType::Int(2, true)),
        11 => load(CType::Truth(2)),
        3 | 22 => load(CType::Int(4, true)),
        4 => load(CType::Float(4)),
        5 | 7 => load(CType::Float(8)),
        6 => load(CType::Int(8, true)),
        8 => load(super::emit::wide_text()),
        9 | ERROR | 13 => Some((Expr::load(at, 4), CType::Void)),
        17 => load(CType::Int(1, false)),
        _ => None,
    }
}
