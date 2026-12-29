//! From instructions to expressions. The code works on a stack; here each value
//! goes into a variable of its own, and `simplify` then puts the value back
//! where it is used.

use super::code::{Body, Insn, Op as O, Operand, Protection};
use super::dynamic::{Action, Site};
use super::signature::{Signature, Type, DYNAMIC};
use super::tree::*;
use super::{Assembly, Member, MethodRef};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// How a block ends.
#[derive(Debug, Clone)]
pub enum End {
    Goto(u32),
    /// Condition, and where to go when it is true or false.
    Test(Expr, u32, u32),
    /// Value, places for 0, 1, 2 and so on, and the one for the others.
    Switch(Expr, Vec<u32>, u32),
    Return(Option<Expr>, u32),
    Throw(Option<Expr>, u32),
    /// The end of a `finally`.
    Finished,
    /// The answer of a filter.
    Answer(Expr),
    /// The code stops without saying where to go.
    Nowhere,
}

impl End {
    pub fn exits(&self) -> Vec<u32> {
        let mut out = match self {
            End::Goto(t) => vec![*t],
            End::Test(_, a, b) => vec![*a, *b],
            End::Switch(_, all, other) => all.iter().chain([other]).copied().collect(),
            _ => Vec::new(),
        };
        out.sort_unstable();
        out.dedup();
        out
    }

    pub fn expr(&self) -> Option<&Expr> {
        match self {
            End::Test(e, ..) | End::Switch(e, ..) | End::Return(Some(e), _) | End::Throw(Some(e), _) | End::Answer(e) => Some(e),
            _ => None,
        }
    }

    pub fn expr_mut(&mut self) -> Option<&mut Expr> {
        match self {
            End::Test(e, ..) | End::Switch(e, ..) | End::Return(Some(e), _) | End::Throw(Some(e), _) | End::Answer(e) => Some(e),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Block {
    pub stmts: Vec<Expr>,
    pub end: End,
}

/// A method in blocks, known by the place of their first instruction.
pub struct Lifted {
    pub vars: Vec<Var>,
    pub blocks: BTreeMap<u32, Block>,
    /// Blocks where the code can start without a jump: the first one, and the
    /// answers to exceptions.
    pub starts: BTreeSet<u32>,
    /// The variable that receives the exception, by the place of the answer.
    pub caught: BTreeMap<u32, VarId>,
    pub notes: BTreeSet<String>,
}

/// Marks the block that starts a protected range again, from inside it.
pub const AGAIN: u32 = 1 << 31;

/// The protected ranges and answers that contain a block. Each is the number of
/// its clause times 3, plus 0 for the range, 1 for the answer, 2 for the filter.
pub fn regions(body: &Body, at: u32) -> Vec<usize> {
    let place = at & !AGAIN;
    let mut out = Vec::new();
    for (i, c) in body.clauses.iter().enumerate() {
        let filter = if let Protection::Filter(from, to) = c.kind { (from, to) } else { (0, 0) };
        let within = |r: (u32, u32)| (r.0..r.1).contains(&place);
        let parts = [within(c.body) && (at & AGAIN == 0 || c.body.0 != place), within(c.handler), within(filter)];
        out.extend((0..3).filter(|k| parts[*k]).map(|k| i * 3 + k));
    }
    out
}

struct Lifter<'a, 'b> {
    a: &'a Assembly<'b>,
    vars: Vec<Var>,
    /// First variable of the parameters, and of the local variables.
    params: usize,
    locals: usize,
    stack: Vec<Expr>,
    out: Vec<Expr>,
    at: u32,
    constrained: Option<Type>,
    returns: bool,
    notes: BTreeSet<String>,
    sites: &'a BTreeMap<u32, Rc<Site>>,
    /// Variables that say whether something is an event: never, since `+=`
    /// means both.
    events: BTreeSet<VarId>,
}

pub fn lift(a: &Assembly, method: usize, body: &Body) -> Lifted {
    let m = &a.methods[method];
    let mut vars = Vec::new();
    let var = |origin, ty| Var { origin, ty, shared: false, pinned: false, captured: false, temporary: false, name: None, names: Vec::new() };
    if m.signature.instance {
        let own = a.itself(m.owner);
        let by_address = a.is_value(&own) == Some(true);
        vars.push(var(Origin::This, if by_address { Type::Ref(Box::new(own)) } else { own }));
    }
    vars.extend(m.signature.params.iter().enumerate().map(|(i, t)| var(Origin::Param(i), t.clone())));
    let locals = vars.len();
    vars.extend(a.locals(body).into_iter().enumerate().map(|(i, (ty, pinned))| Var { pinned, names: a.names_of_local(method, i), ..var(Origin::Local(i), ty) }));
    let returns = m.signature.returns != Type::Void;
    let l = Lifter { a, vars, params: 0, locals, stack: Vec::new(), out: Vec::new(), at: 0, constrained: None, returns, notes: BTreeSet::new(), sites: &body.sites, events: BTreeSet::new() };
    l.run(body)
}

/// Stands for the answer of .NET that a member is no event.
const NO_EVENT: Kind = Kind::Int(-1);

/// The operator behind a number of `ExpressionType`, and whether it can be
/// checked.
fn operator(number: i64) -> Option<(Op, bool)> {
    Some(match number {
        0 | 1 | 63 | 74 => (Op::Add, true),
        2 | 3 | 64 => (Op::And, false),
        12 | 65 => (Op::Div, false),
        14 | 66 => (Op::Xor, false),
        19 | 67 => (Op::Shl, false),
        25 | 68 => (Op::Rem, false),
        26 | 27 | 69 | 75 => (Op::Mul, true),
        36 | 37 | 70 => (Op::Or, false),
        41 | 72 => (Op::Shr, false),
        42 | 43 | 73 | 76 => (Op::Sub, true),
        _ => return None,
    })
}

fn comparison(number: i64) -> Option<Test> {
    Some(match number {
        13 => Test::Eq,
        15 => Test::Gt,
        16 => Test::Ge,
        20 => Test::Lt,
        21 => Test::Le,
        35 => Test::Ne,
        _ => return None,
    })
}

/// Places where a block starts.
fn leaders(body: &Body) -> BTreeSet<u32> {
    let mut out = BTreeSet::from([0]);
    for i in &body.code {
        match &i.operand {
            Operand::Jump(t) => drop(out.insert(*t)),
            Operand::Jumps(t) => out.extend(t),
            _ => {}
        }
        if i.op.ends() || matches!(i.operand, Operand::Jump(_) | Operand::Jumps(_)) {
            out.insert(i.at + i.size);
        }
    }
    for c in &body.clauses {
        out.extend([c.body.0, c.body.1, c.handler.0, c.handler.1]);
        if let Protection::Filter(at, _) = c.kind {
            out.insert(at);
        }
    }
    let starts: BTreeSet<u32> = body.code.iter().map(|i| i.at).collect();
    out.retain(|t| starts.contains(t));
    out
}

impl Lifter<'_, '_> {
    fn run(mut self, body: &Body) -> Lifted {
        let leaders = leaders(body);
        let index: BTreeMap<u32, usize> = body.code.iter().enumerate().map(|(n, i)| (i.at, n)).collect();
        let mut entry: BTreeMap<u32, Vec<VarId>> = BTreeMap::from([(0, Vec::new())]);
        let mut caught = BTreeMap::new();
        let mut waiting = Vec::new();
        for c in &body.clauses {
            let (starts, ty): (Vec<u32>, Type) = match c.kind {
                Protection::Catch(token) => (vec![c.handler.0], self.type_token(token)),
                Protection::Filter(at, _) => (vec![c.handler.0, at], Type::Object),
                _ => {
                    entry.insert(c.handler.0, Vec::new());
                    waiting.push(c.handler.0);
                    continue;
                }
            };
            for start in starts {
                let var = self.slot(ty.clone());
                entry.insert(start, vec![var]);
                caught.insert(start, var);
                waiting.push(start);
            }
        }
        waiting.push(0);
        let mut blocks = BTreeMap::new();
        let starts: BTreeSet<u32> = waiting.iter().copied().filter(|s| index.contains_key(s)).collect();
        while let Some(start) = waiting.pop() {
            let Some(&first) = index.get(&start).filter(|_| !blocks.contains_key(&start)) else { continue };
            self.stack = entry.get(&start).into_iter().flatten().map(|v| Expr::new(Kind::Var(*v), self.vars[*v].ty.clone(), start)).collect();
            let mut end = None;
            let mut next = start;
            for i in &body.code[first..] {
                if i.at != start && leaders.contains(&i.at) {
                    break;
                }
                next = i.at + i.size;
                self.at = i.at;
                end = self.insn(i, next);
                if end.is_some() {
                    break;
                }
            }
            let end = end.unwrap_or(if index.contains_key(&next) { End::Goto(next) } else { End::Nowhere });
            let left = matches!(body.code[first..].iter().find(|i| i.at + i.size == next).map(|i| i.op), Some(O::Leave | O::LeaveS));
            let mut end = self.hand_over(end, left, &mut entry);
            if let End::Goto(t) = &mut end {
                if left && body.clauses.iter().any(|c| c.body.0 == *t && (c.body.0..c.body.1).contains(&start)) {
                    blocks.insert(*t | AGAIN, Block { stmts: Vec::new(), end: End::Goto(*t) });
                    waiting.push(*t);
                    *t |= AGAIN;
                }
            }
            waiting.extend(end.exits().into_iter().rev());
            blocks.insert(start, Block { stmts: std::mem::take(&mut self.out), end });
        }
        if body.damaged {
            self.notes.insert("a part of the code is not valid".into());
        }
        // A jump to a place that is not an instruction leads nowhere.
        let known: BTreeSet<u32> = blocks.keys().copied().collect();
        for b in blocks.values_mut() {
            if b.end.exits().iter().any(|t| !known.contains(t)) {
                b.end = End::Nowhere;
                self.notes.insert("a jump leads out of the code".into());
            }
        }
        Lifted { vars: self.vars, blocks, starts, caught, notes: self.notes }
    }

    /// Gives what is left on the stack to the blocks that follow.
    fn hand_over(&mut self, end: End, left: bool, entry: &mut BTreeMap<u32, Vec<VarId>>) -> End {
        let stack = if left { Vec::new() } else { std::mem::take(&mut self.stack) };
        let exits = end.exits();
        let known: Vec<Vec<VarId>> = exits.iter().filter_map(|t| entry.get(t).cloned()).collect();
        let fresh = match known.first() {
            Some(k) if k.len() == stack.len() => k.clone(),
            _ => stack.iter().map(|e| self.slot(e.ty.clone())).collect(),
        };
        for t in exits {
            entry.entry(t).or_insert_with(|| fresh.clone());
        }
        let mut targets = known;
        targets.push(fresh);
        targets.sort();
        targets.dedup();
        for list in targets {
            if list.len() != stack.len() {
                self.notes.insert("the stack does not have the same size on all paths".into());
                continue;
            }
            for (var, e) in list.iter().zip(&stack) {
                if e.kind == Kind::Var(*var) {
                    continue;
                }
                self.vars[*var].ty = self.join(&self.vars[*var].ty, &e.ty);
                self.assign(*var, e.clone());
            }
        }
        end
    }

    /// A type for two values that reach the same place.
    fn join(&self, a: &Type, b: &Type) -> Type {
        match (a, b) {
            (a, b) if a == b => a.clone(),
            (Type::Null | Type::Unknown, t) | (t, Type::Null | Type::Unknown) => t.clone(),
            // A constant 0 or 1 can also be false or true, and so on.
            (Type::I4, t) | (t, Type::I4) if !t.is_float() => t.clone(),
            (a, b) if self.a.is_value(a) == Some(false) && self.a.is_value(b) == Some(false) => self.shared_base(a, b),
            (a, _) => a.clone(),
        }
    }

    /// The closest class that both derive from.
    fn shared_base(&self, a: &Type, b: &Type) -> Type {
        let above = |t: &Type| {
            let mut out = vec![t.clone()];
            while let Some(base) = self.a.own(out.last().unwrap()).and_then(|d| d.base.as_ref()).filter(|_| out.len() < 50) {
                let base = base.with(out.last().unwrap().generic_args(), &[]);
                out.push(base);
            }
            out
        };
        let (first, second) = (above(a), above(b));
        first.into_iter().find(|t| second.contains(t)).unwrap_or(Type::Object)
    }

    fn slot(&mut self, ty: Type) -> VarId {
        self.vars.push(Var { origin: Origin::Slot, ty, shared: false, pinned: false, captured: false, temporary: false, name: None, names: Vec::new() });
        self.vars.len() - 1
    }

    fn assign(&mut self, var: VarId, value: Expr) {
        let ty = self.vars[var].ty.clone();
        let place = Expr::new(Kind::Var(var), ty.clone(), self.at);
        self.out.push(Expr::new(Kind::Assign(place.boxed(), value.boxed()), ty, self.at));
    }

    fn lost(&mut self, why: &str) -> Expr {
        self.notes.insert(why.to_string());
        Expr::new(Kind::Lost(why.to_string()), Type::Unknown, self.at)
    }

    fn pop(&mut self) -> Expr {
        match self.stack.pop() {
            Some(e) => e,
            None => self.lost("the stack is empty"),
        }
    }

    fn popped(&mut self, count: usize) -> Vec<Expr> {
        let mut out: Vec<Expr> = (0..count).map(|_| self.pop()).collect();
        out.reverse();
        out
    }

    /// Puts a value on the stack, through a variable unless nothing can change it.
    fn push(&mut self, kind: Kind, ty: Type) {
        let e = Expr::new(kind, ty, self.at);
        let own_address = matches!(&e.kind, Kind::Address(v) if matches!(v.kind, Kind::Var(_)));
        if e.is_constant() || own_address {
            return self.stack.push(e);
        }
        let var = self.slot(e.ty.clone());
        let ty = e.ty.clone();
        self.assign(var, e);
        self.stack.push(Expr::new(Kind::Var(var), ty, self.at));
    }

    fn effect(&mut self, e: Expr) {
        self.out.push(e);
    }

    fn type_token(&mut self, token: u32) -> Type {
        match self.a.member(token) {
            Some(Member::Type(t)) => t,
            _ => {
                self.notes.insert("a type is not valid".into());
                Type::Unknown
            }
        }
    }

    fn store(&mut self, place: Expr, value: Expr) {
        let ty = place.ty.clone();
        self.effect(Expr::new(Kind::Assign(place.boxed(), value.boxed()), ty, self.at));
    }

    /// What an address leads to. The type is that of the instruction when the
    /// address does not say more.
    fn deref(&mut self, address: Expr, ty: Option<Type>) -> Expr {
        let known = address.ty.target().filter(|t| !matches!(t, Type::Void | Type::Unknown)).cloned();
        // The same number of bytes read as something else needs the type of the instruction.
        let same = |k: &Type, t: &Type| !t.is_primitive() || k.size() == t.size() && k.is_float() == t.is_float() || !k.is_primitive();
        let wanted = match (known.clone(), ty) {
            (Some(k), Some(t)) if !same(&k, &t) => t,
            (Some(k), _) => k,
            (None, Some(t)) => t,
            (None, None) => Type::Object,
        };
        match address.kind {
            Kind::Address(place) if known.is_none_or(|k| k == wanted) => *place,
            kind => {
                let address = Expr { kind, ..address };
                let address = if address.ty.target() == Some(&wanted) {
                    address
                } else {
                    Expr::new(Kind::Cast(address.boxed()), Type::Pointer(Box::new(wanted.clone())), self.at)
                };
                Expr::new(Kind::Deref(address.boxed()), wanted, self.at)
            }
        }
    }

    fn take_address(&self, place: Expr) -> Expr {
        let ty = Type::Ref(Box::new(place.ty.clone()));
        match place.kind {
            Kind::Deref(address) if address.ty.target() == Some(&place.ty) => *address,
            kind => Expr::new(Kind::Address(Expr { kind, ..place }.boxed()), ty, self.at),
        }
    }

    fn var(&self, var: VarId) -> Option<Expr> {
        Some(Expr::new(Kind::Var(var), self.vars.get(var)?.ty.clone(), self.at))
    }

    fn load(&mut self, var: usize) {
        if self.events.contains(&var) {
            return self.push(NO_EVENT, Type::Bool);
        }
        match self.var(var) {
            Some(Expr { kind, ty, .. }) => self.push(kind, ty),
            None => {
                let e = self.lost("a variable does not exist");
                self.stack.push(e);
            }
        }
    }

    fn load_address(&mut self, var: usize) {
        match self.var(var) {
            Some(e) => {
                self.vars[var].shared = true;
                let e = self.take_address(e);
                self.push(e.kind, e.ty);
            }
            None => self.load(var),
        }
    }

    fn store_var(&mut self, var: usize) {
        let value = self.pop();
        if self.answer(&value) == Some(false) {
            self.events.insert(var);
            return;
        }
        match self.var(var) {
            Some(place) => self.store(place, value),
            None => drop(self.lost("a variable does not exist")),
        }
    }

    fn binary(&mut self, op: Op, unsigned: bool, checked: bool) {
        let (right, left) = (self.pop(), self.pop());
        let ty = binary_type(op, &left.ty, &right.ty, unsigned);
        self.push(Kind::Binary { op, unsigned, checked, left: left.boxed(), right: right.boxed() }, ty);
    }

    fn compare(&mut self, test: Test, unsigned: bool) -> Expr {
        let (right, left) = (self.pop(), self.pop());
        // The usual way to ask whether something is not null.
        let test = if unsigned && test == Test::Gt && right.kind == Kind::Null { Test::Ne } else { test };
        Expr::new(Kind::Compare { test, unsigned, left: left.boxed(), right: right.boxed() }, Type::Bool, self.at)
    }

    fn convert(&mut self, to: Type, unsigned: bool, checked: bool) {
        let from = self.pop();
        self.push(Kind::Convert { unsigned, checked, from: from.boxed() }, to);
    }

    fn element(&mut self, ty: Option<Type>) -> Expr {
        let (index, array) = (self.pop(), self.pop());
        let known = match &array.ty {
            Type::Array(t, _) => Some((**t).clone()),
            _ => None,
        };
        let ty = known.or(ty).unwrap_or(Type::Object);
        Expr::new(Kind::Element(array.boxed(), vec![index]), ty, self.at)
    }

    fn store_element(&mut self, ty: Option<Type>) {
        let value = self.pop();
        let place = self.element(ty.or(Some(value.ty.clone())));
        self.store(place, value);
    }

    fn field(&mut self, token: u32, with_object: bool) -> Expr {
        let object = with_object.then(|| self.pop());
        let Some(Member::Field(field)) = self.a.member(token) else { return self.lost("a field is not valid") };
        // An instruction for the fields of objects also works on static ones.
        let is_static = field.own.is_some_and(|f| self.a.fields[f].flags & 0x10 != 0);
        let object = object.filter(|_| !is_static).map(|o| self.receiver(o, &field.owner).boxed());
        let ty = field.ty.clone();
        Expr::new(Kind::Field(object, field), ty, self.at)
    }

    /// The object of a call or a field, instead of its address.
    fn receiver(&mut self, object: Expr, owner: &Type) -> Expr {
        match &object.ty {
            Type::Ref(_) => self.deref(object, None),
            Type::Pointer(_) | Type::I | Type::U if self.a.is_value(owner) == Some(true) => {
                let known = object.ty.target() == Some(owner);
                let object = if known { object } else { Expr::new(Kind::Cast(object.boxed()), Type::Pointer(Box::new(owner.clone())), self.at) };
                self.deref(object, Some(owner.clone()))
            }
            _ => object,
        }
    }

    fn call(&mut self, token: u32, direct: bool) {
        let constrained = self.constrained.take();
        let Some(Member::Method(method)) = self.a.member(token) else {
            let e = self.lost("a call is not valid");
            return self.effect(e);
        };
        let used = method.used();
        let args = self.popped(used.params.len());
        let object = used.instance.then(|| self.pop());
        let object = match (object, constrained) {
            (Some(o), Some(t)) => Some(self.deref(o, Some(t))),
            (Some(o), None) => Some(self.receiver(o, &method.owner)),
            // A static method that a generic type promises to have.
            (None, Some(t)) => Some(Expr::new(Kind::Token(Member::Type(t.clone())), t, self.at)),
            (None, None) => None,
        };
        let e = self.called(method, used.returns, object, args, direct);
        if e.ty == Type::Void || matches!(e.kind, Kind::Assign(..) | Kind::Compound { .. }) {
            self.effect(e);
        } else {
            self.push(e.kind, e.ty);
        }
    }

    /// A call, or what it stands for: an element of an array, a property.
    fn called(&mut self, method: MethodRef, returns: Type, object: Option<Expr>, mut args: Vec<Expr>, direct: bool) -> Expr {
        let at = self.at;
        if let (Type::Array(element, _), Some(array)) = (&method.owner, object.clone()) {
            let element = (**element).clone();
            match method.name.as_str() {
                "Get" => return Expr::new(Kind::Element(array.boxed(), args), element, at),
                "Address" => return self.take_address(Expr::new(Kind::Element(array.boxed(), args), element, at)),
                "Set" => {
                    let value = args.pop().unwrap_or(Expr::int(0, at));
                    let place = Expr::new(Kind::Element(array.boxed(), args), element.clone(), at);
                    return Expr::new(Kind::Assign(place.boxed(), value.boxed()), element, at);
                }
                _ => {}
            }
        }
        if let Some((name, role)) = self.a.property_of(&method) {
            let mut value = None;
            if role != Role::Get {
                value = args.pop();
            }
            let ty = value.as_ref().map_or(returns, |_| method.used().params.last().cloned().unwrap_or(Type::Unknown));
            let place = Expr::new(Kind::Property(Box::new(Access { name, method, object, args, direct })), ty.clone(), at).boxed();
            let kind = match (role, value) {
                (Role::Set, Some(value)) => Kind::Assign(place, value.boxed()),
                (Role::Add, Some(value)) => Kind::Compound { op: Op::Add, checked: false, target: place, value: value.boxed() },
                (Role::Remove, Some(value)) => Kind::Compound { op: Op::Sub, checked: false, target: place, value: value.boxed() },
                _ => return *place,
            };
            return Expr::new(kind, ty, at);
        }
        Expr::new(Kind::Call(Box::new(Call { method, object, args, direct })), returns, at)
    }

    /// What a condition about an event gives, or `None` for another one.
    fn answer(&self, e: &Expr) -> Option<bool> {
        match &e.kind {
            Kind::Not(e) => self.answer(e).map(|v| !v),
            Kind::Truth(e) => self.answer(e),
            kind => (*kind == NO_EVENT && e.ty == Type::Bool).then_some(false),
        }
    }

    /// The type that a value stands for, for its static members.
    fn type_of_value(&mut self, e: &Expr) -> Option<Type> {
        let Kind::Var(v) = e.kind else { return None };
        let place = self.out.iter().rposition(|s| matches!(&s.kind, Kind::Assign(p, _) if p.kind == Kind::Var(v)))?;
        let Kind::Assign(_, value) = &self.out[place].kind else { return None };
        let Kind::Call(c) = &value.kind else { return None };
        let Some(Kind::Token(Member::Type(t))) = c.args.first().map(|a| &a.kind) else { return None };
        let ty = t.clone();
        self.out.remove(place);
        Some(ty)
    }

    /// An operation that only chooses what to do when the program runs.
    fn dynamic(&mut self, token: u32) {
        let site = self.sites[&self.at].clone();
        let Some(Member::Method(method)) = self.a.member(token) else { return };
        let used = method.used();
        let mut args = self.popped(used.params.len().saturating_sub(1));
        let owner = if site.args.first().is_some_and(|a| a.is_type()) { args.first().cloned().and_then(|e| self.type_of_value(&e)) } else { None };
        if owner.is_some() {
            args.remove(0);
        }
        // The description comes first, then the type that has the members.
        let skipped = 1 + usize::from(owner.is_some());
        let mut params: Vec<Type> = used.params[skipped.min(used.params.len())..].to_vec();
        let about = site.args.iter().skip(skipped - 1);
        for ((e, ty), about) in args.iter_mut().zip(&mut params).zip(about) {
            if !about.is_typed() {
                *e = self.as_dynamic(e.clone());
                *ty = Type::Dynamic;
            }
            if about.is_out() {
                if let Kind::Address(place) = &e.kind {
                    e.kind = Kind::Given(place.clone());
                }
            }
            if let Some(name) = &about.name {
                *e = Expr::new(Kind::Named(name.clone(), e.clone().boxed()), e.ty.clone(), e.at);
            }
        }
        let returns = if used.returns == Type::Object { Type::Dynamic } else { used.returns };
        let e = self.operation(&site, owner, args, params, returns);
        if e.ty == Type::Void { self.effect(e) } else { self.push(e.kind, e.ty) }
    }

    fn as_dynamic(&self, e: Expr) -> Expr {
        let at = e.at;
        if e.ty.is_dynamic() || matches!(e.ty, Type::Ref(_)) { e } else { Expr::new(Kind::Cast(e.boxed()), Type::Dynamic, at) }
    }

    fn operation(&mut self, site: &Site, owner: Option<Type>, mut args: Vec<Expr>, mut params: Vec<Type>, returns: Type) -> Expr {
        let at = self.at;
        if args.is_empty() && owner.is_none() {
            return self.lost("an operation on a dynamic value has no value");
        }
        let checked = site.is_checked();
        let assigned = matches!(site.action, Action::SetMember | Action::SetIndex).then(|| args.pop()).flatten();
        let has_object = owner.is_none() && !matches!(site.action, Action::New | Action::Convert | Action::Binary(_) | Action::Unary(_));
        let object = if has_object && !args.is_empty() { params.remove(0); Some(args.remove(0)) } else { None };
        let instance = object.is_some();
        let owner = owner.or(object.as_ref().map(|o| o.ty.clone())).unwrap_or(Type::Dynamic);
        params.truncate(args.len());
        let fixed = params.len();
        let method = |name: &str| MethodRef {
            owner: owner.clone(),
            name: name.to_string(),
            signature: Signature { instance, convention: DYNAMIC, generics: site.types.len() as u32, returns: returns.clone(), params: params.clone(), fixed, marks: Vec::new() },
            args: site.types.clone(),
            own: None,
        };
        let kind = match site.action {
            Action::GetMember | Action::SetMember | Action::GetIndex | Action::SetIndex => {
                let name = if site.name.is_empty() { "Item" } else { &site.name };
                let place = Kind::Property(Box::new(Access { name: name.to_string(), method: method(name), object, args, direct: false }));
                match assigned {
                    Some(value) => Kind::Assign(Expr::new(place, Type::Dynamic, at).boxed(), value.boxed()),
                    None => place,
                }
            }
            Action::InvokeMember => Kind::Call(Box::new(Call { method: method(&site.name), object, args, direct: false })),
            Action::Invoke => Kind::Call(Box::new(Call { method: method(""), object, args, direct: false })),
            Action::New => return Expr::new(Kind::New(Box::new(method(".ctor")), args), owner.clone(), at),
            Action::Convert => Kind::Convert { unsigned: false, checked, from: args.remove(0).boxed() },
            Action::Unary(n) => return self.unary_operation(n, checked, args.remove(0)),
            Action::Binary(n) if args.len() == 2 => {
                let right = args.remove(1).boxed();
                let left = args.remove(0).boxed();
                match (operator(n), comparison(n)) {
                    (Some((op, overflow)), _) => Kind::Binary { op, unsigned: false, checked: checked && overflow, left, right },
                    (_, Some(test)) => Kind::Compare { test, unsigned: false, left, right },
                    _ => return self.lost("an operator on dynamic values is not known"),
                }
            }
            Action::Binary(_) => return self.lost("an operator on dynamic values is not known"),
            Action::IsEvent => return Expr::new(NO_EVENT, Type::Bool, at),
        };
        Expr::new(kind, returns, at)
    }

    fn unary_operation(&mut self, number: i64, checked: bool, e: Expr) -> Expr {
        let at = self.at;
        let one = || Expr::int(1, at).boxed();
        let kind = match number {
            28 | 30 => Kind::Neg(e.boxed()),
            34 => Kind::Not(e.boxed()),
            49 => Kind::Binary { op: Op::Sub, unsigned: false, checked, left: e.boxed(), right: one() },
            54 => Kind::Binary { op: Op::Add, unsigned: false, checked, left: e.boxed(), right: one() },
            82 => Kind::BitNot(e.boxed()),
            83 | 84 => {
                let e = Expr::new(Kind::Truth(Expr::new(Kind::Cast(e.boxed()), Type::Dynamic, at).boxed()), Type::Bool, at);
                return if number == 83 { e } else { Expr::new(Kind::Not(e.boxed()), Type::Bool, at) };
            }
            // `+x`
            29 => return Expr::new(Kind::Cast(e.boxed()), Type::Dynamic, at),
            _ => return self.lost("an operator on dynamic values is not known"),
        };
        Expr::new(kind, Type::Dynamic, at)
    }

    fn new_object(&mut self, token: u32) {
        let Some(Member::Method(method)) = self.a.member(token) else {
            let e = self.lost("a constructor is not valid");
            return self.stack.push(e);
        };
        let args = self.popped(method.used().params.len());
        let ty = method.owner.clone();
        match &ty {
            Type::Array(element, _) => self.push(Kind::NewArray((**element).clone(), args), ty.clone()),
            _ => self.push(Kind::New(Box::new(method), args), ty),
        }
    }

    fn jump(&mut self, i: &Insn, next: u32, condition: Expr) -> Option<End> {
        let Operand::Jump(t) = i.operand else { return None };
        if let Some(yes) = self.answer(&condition) {
            return Some(End::Goto(if yes { t } else { next }));
        }
        Some(if t == next { End::Goto(t) } else { End::Test(condition, t, next) })
    }

    fn jump_if(&mut self, i: &Insn, next: u32, test: Test, unsigned: bool) -> Option<End> {
        let c = self.compare(test, unsigned);
        self.jump(i, next, c)
    }

    /// Reads one instruction. The result is the end of the block, if it is one.
    fn insn(&mut self, i: &Insn, next: u32) -> Option<End> {
        let token = if let Operand::Token(t) = i.operand { t } else { 0 };
        let number = if let Operand::Int(n) = i.operand { n } else { 0 };
        let var = if let Operand::Var(n) = i.operand { usize::from(n) } else { 0 };
        let (params, locals) = (self.params, self.locals);
        match i.op {
            O::Nop | O::Break | O::Tail | O::Volatile | O::Unaligned | O::NoCheck | O::Readonly => {}
            O::Constrained => self.constrained = Some(self.type_token(token)),
            O::Ldarg0 | O::Ldarg1 | O::Ldarg2 | O::Ldarg3 => self.load(params + i.op as usize - O::Ldarg0 as usize),
            O::Ldloc0 | O::Ldloc1 | O::Ldloc2 | O::Ldloc3 => self.load(locals + i.op as usize - O::Ldloc0 as usize),
            O::Stloc0 | O::Stloc1 | O::Stloc2 | O::Stloc3 => self.store_var(locals + i.op as usize - O::Stloc0 as usize),
            O::LdargS | O::Ldarg => self.load(params + var),
            O::LdargaS | O::Ldarga => self.load_address(params + var),
            O::StargS | O::Starg => self.store_var(params + var),
            O::LdlocS | O::Ldloc => self.load(locals + var),
            O::LdlocaS | O::Ldloca => self.load_address(locals + var),
            O::StlocS | O::Stloc => self.store_var(locals + var),
            O::Ldnull => self.push(Kind::Null, Type::Null),
            O::LdcM1 | O::Ldc0 | O::Ldc1 | O::Ldc2 | O::Ldc3 | O::Ldc4 | O::Ldc5 | O::Ldc6 | O::Ldc7 | O::Ldc8 => {
                self.push(Kind::Int(i.op as i64 - O::Ldc0 as i64), Type::I4);
            }
            O::LdcS | O::Ldc => self.push(Kind::Int(number), Type::I4),
            O::LdcI8 => self.push(Kind::Int(number), Type::I8),
            O::LdcR4 | O::LdcR8 => {
                let n = if let Operand::Float(n) = i.operand { n } else { 0.0 };
                self.push(Kind::Float(n), if i.op == O::LdcR4 { Type::R4 } else { Type::R8 });
            }
            O::Ldstr => {
                let text = if let Operand::Text(t) = i.operand { self.a.tables.user_text(t) } else { Vec::new() };
                self.push(Kind::Text(text), Type::Text);
            }
            O::Dup => {
                let e = self.pop();
                self.stack.extend([e.clone(), e]);
            }
            O::Pop => {
                let e = self.pop();
                // A variable that nothing reads disappears later, but not what fills it.
                if !matches!(e.kind, Kind::Var(_)) {
                    self.effect(e);
                }
            }
            O::Jmp => drop(self.lost("a method replaces itself by another one")),
            O::Callvirt if self.sites.contains_key(&i.at) => self.dynamic(token),
            O::Call | O::Callvirt => self.call(token, i.op == O::Call),
            O::Calli => {
                let Some(s) = self.a.standalone(token) else {
                    let e = self.lost("a call through a pointer is not valid");
                    self.effect(e);
                    return None;
                };
                let function = self.pop();
                let args = self.popped(s.params.len() + usize::from(s.instance));
                let returns = s.returns.clone();
                let kind = Kind::CallPointer(function.boxed(), Box::new(s), args);
                if returns == Type::Void {
                    self.effect(Expr::new(kind, returns, i.at));
                } else {
                    self.push(kind, returns);
                }
            }
            O::Ret => {
                let value = self.returns.then(|| self.pop());
                self.stack.clear();
                return Some(End::Return(value, i.at));
            }
            O::Br | O::BrS | O::Leave | O::LeaveS => return if let Operand::Jump(t) = i.operand { Some(End::Goto(t)) } else { None },
            O::Brfalse | O::BrfalseS | O::Brtrue | O::BrtrueS => {
                let e = self.pop();
                let c = Expr::new(Kind::Truth(e.boxed()), Type::Bool, i.at);
                let c = if matches!(i.op, O::Brfalse | O::BrfalseS) { not(c) } else { c };
                return self.jump(i, next, c);
            }
            O::Beq | O::BeqS => return self.jump_if(i, next, Test::Eq, false),
            O::BneUn | O::BneUnS => return self.jump_if(i, next, Test::Ne, false),
            O::Bge | O::BgeS => return self.jump_if(i, next, Test::Ge, false),
            O::BgeUn | O::BgeUnS => return self.jump_if(i, next, Test::Ge, true),
            O::Bgt | O::BgtS => return self.jump_if(i, next, Test::Gt, false),
            O::BgtUn | O::BgtUnS => return self.jump_if(i, next, Test::Gt, true),
            O::Ble | O::BleS => return self.jump_if(i, next, Test::Le, false),
            O::BleUn | O::BleUnS => return self.jump_if(i, next, Test::Le, true),
            O::Blt | O::BltS => return self.jump_if(i, next, Test::Lt, false),
            O::BltUn | O::BltUnS => return self.jump_if(i, next, Test::Lt, true),
            O::Switch => {
                let e = self.pop();
                return if let Operand::Jumps(t) = &i.operand { Some(End::Switch(e, t.clone(), next)) } else { None };
            }
            O::Endfinally => {
                self.stack.clear();
                return Some(End::Finished);
            }
            O::Endfilter => return Some(End::Answer(self.pop())),
            O::Throw => {
                let e = self.pop();
                self.stack.clear();
                return Some(End::Throw(Some(e), i.at));
            }
            O::Rethrow => {
                self.stack.clear();
                return Some(End::Throw(None, i.at));
            }
            O::Ceq | O::Cgt | O::CgtUn | O::Clt | O::CltUn => {
                let (test, unsigned) = match i.op {
                    O::Ceq => (Test::Eq, false),
                    O::Cgt => (Test::Gt, false),
                    O::CgtUn => (Test::Gt, true),
                    O::Clt => (Test::Lt, false),
                    _ => (Test::Lt, true),
                };
                let e = self.compare(test, unsigned);
                self.push(e.kind, e.ty);
            }
            O::Add => self.binary(Op::Add, false, false),
            O::Sub => self.binary(Op::Sub, false, false),
            O::Mul => self.binary(Op::Mul, false, false),
            O::Div => self.binary(Op::Div, false, false),
            O::DivUn => self.binary(Op::Div, true, false),
            O::Rem => self.binary(Op::Rem, false, false),
            O::RemUn => self.binary(Op::Rem, true, false),
            O::And => self.binary(Op::And, false, false),
            O::Or => self.binary(Op::Or, false, false),
            O::Xor => self.binary(Op::Xor, false, false),
            O::Shl => self.binary(Op::Shl, false, false),
            O::Shr => self.binary(Op::Shr, false, false),
            O::ShrUn => self.binary(Op::Shr, true, false),
            O::AddOvf => self.binary(Op::Add, false, true),
            O::AddOvfUn => self.binary(Op::Add, true, true),
            O::SubOvf => self.binary(Op::Sub, false, true),
            O::SubOvfUn => self.binary(Op::Sub, true, true),
            O::MulOvf => self.binary(Op::Mul, false, true),
            O::MulOvfUn => self.binary(Op::Mul, true, true),
            O::Neg => {
                let e = self.pop();
                let ty = promoted(&e.ty);
                self.push(Kind::Neg(e.boxed()), ty);
            }
            O::Not => {
                let e = self.pop();
                let ty = promoted(&e.ty);
                self.push(Kind::BitNot(e.boxed()), ty);
            }
            O::Ldlen => {
                let e = self.pop();
                self.push(Kind::Length(e.boxed()), Type::I4);
            }
            O::Ckfinite => {
                let e = self.pop();
                let ty = e.ty.clone();
                self.push(Kind::Helper("CheckFinite", vec![e]), ty);
            }
            O::Localloc => {
                let e = self.pop();
                self.push(Kind::StackAlloc(e.boxed()), Type::Pointer(Box::new(Type::U1)));
            }
            O::Arglist => self.push(Kind::Helper("__arglist", Vec::new()), Type::Unknown),
            O::Cpblk | O::Initblk => {
                let args = self.popped(3);
                self.effect(Expr::new(Kind::Helper(if i.op == O::Cpblk { "CopyBlock" } else { "InitBlock" }, args), Type::Void, i.at));
            }
            O::Refanytype => {
                let e = self.pop();
                self.push(Kind::Helper("__reftype", vec![e]), Type::Unknown);
            }
            O::Newobj => self.new_object(token),
            O::Ldfld | O::Ldsfld => {
                let e = self.field(token, i.op == O::Ldfld);
                self.push(e.kind, e.ty);
            }
            O::Ldflda | O::Ldsflda => {
                let e = self.field(token, i.op == O::Ldflda);
                let e = self.take_address(e);
                self.push(e.kind, e.ty);
            }
            O::Stfld | O::Stsfld => {
                let value = self.pop();
                let place = self.field(token, i.op == O::Stfld);
                self.store(place, value);
            }
            O::Ldtoken => match self.a.member(token) {
                Some(m) => self.push(Kind::Token(m), Type::Unknown),
                None => {
                    let e = self.lost("a name is not valid");
                    self.stack.push(e);
                }
            },
            O::Ldftn | O::Ldvirtftn => {
                let object = (i.op == O::Ldvirtftn).then(|| self.pop().boxed());
                match self.a.member(token) {
                    Some(Member::Method(m)) => self.push(Kind::Function(object, Box::new(m)), Type::I),
                    _ => {
                        let e = self.lost("a method is not valid");
                        self.stack.push(e);
                    }
                }
            }
            O::Ldobj => {
                let ty = self.type_token(token);
                let address = self.pop();
                let e = self.deref(address, Some(ty));
                self.push(e.kind, e.ty);
            }
            O::Stobj => {
                let ty = self.type_token(token);
                let (value, address) = (self.pop(), self.pop());
                let place = self.deref(address, Some(ty));
                self.store(place, value);
            }
            O::Cpobj => {
                let ty = self.type_token(token);
                let (from, to) = (self.pop(), self.pop());
                let (from, to) = (self.deref(from, Some(ty.clone())), self.deref(to, Some(ty)));
                self.store(to, from);
            }
            O::Initobj => {
                let ty = self.type_token(token);
                let address = self.pop();
                let place = self.deref(address, Some(ty.clone()));
                self.store(place, Expr::new(Kind::Default, ty, i.at));
            }
            O::Sizeof => {
                let ty = self.type_token(token);
                self.push(Kind::SizeOf(ty), Type::I4);
            }
            O::Newarr => {
                let ty = self.type_token(token);
                let count = self.pop();
                self.push(Kind::NewArray(ty.clone(), vec![count]), Type::Array(Box::new(ty), 1));
            }
            O::Ldelem => {
                let ty = self.type_token(token);
                let e = self.element(Some(ty));
                self.push(e.kind, e.ty);
            }
            O::Ldelema => {
                let ty = self.type_token(token);
                let e = self.element(Some(ty));
                let e = self.take_address(e);
                self.push(e.kind, e.ty);
            }
            O::Stelem => {
                let ty = self.type_token(token);
                self.store_element(Some(ty));
            }
            O::Box => {
                let ty = self.type_token(token);
                let mut e = self.pop();
                // Numbers on the stack do not say whether they are characters or others.
                if e.ty != ty && (ty.is_primitive() || self.a.is_value(&ty) == Some(true)) {
                    e = Expr::new(Kind::Convert { unsigned: false, checked: false, from: e.boxed() }, ty.clone(), i.at);
                }
                self.push(Kind::Boxed(e.boxed()), Type::Object);
            }
            O::UnboxAny | O::Castclass => {
                let ty = self.type_token(token);
                let e = self.pop();
                self.push(Kind::Cast(e.boxed()), ty);
            }
            O::Unbox => {
                let ty = self.type_token(token);
                let e = self.pop();
                let e = self.take_address(Expr::new(Kind::Cast(e.boxed()), ty, i.at));
                self.push(e.kind, e.ty);
            }
            O::Isinst => {
                let ty = self.type_token(token);
                let e = self.pop();
                self.push(Kind::As(e.boxed()), ty);
            }
            O::Mkrefany => {
                self.type_token(token);
                let e = self.pop();
                self.push(Kind::Helper("__makeref", vec![e]), Type::Reference);
            }
            O::Refanyval => {
                let ty = self.type_token(token);
                let e = self.pop();
                self.push(Kind::Helper("__refvalue", vec![e]), Type::Ref(Box::new(ty)));
            }
            _ => self.by_suffix(i),
        }
        None
    }

    /// The families of instructions that differ only by a type.
    fn by_suffix(&mut self, i: &Insn) {
        let name = i.op.name();
        let of = |suffix: &str| match suffix {
            "i1" => Some(Type::I1),
            "u1" => Some(Type::U1),
            "i2" => Some(Type::I2),
            "u2" => Some(Type::U2),
            "i4" => Some(Type::I4),
            "u4" => Some(Type::U4),
            "i8" => Some(Type::I8),
            "u8" => Some(Type::U8),
            "r4" => Some(Type::R4),
            "r8" => Some(Type::R8),
            "i" => Some(Type::I),
            "u" => Some(Type::U),
            _ => None,
        };
        let (family, suffix) = name.split_once('.').unwrap_or((name, ""));
        match family {
            "ldind" => {
                let address = self.pop();
                let e = self.deref(address, of(suffix));
                self.push(e.kind, e.ty);
            }
            "stind" => {
                let (value, address) = (self.pop(), self.pop());
                let place = self.deref(address, of(suffix));
                self.store(place, value);
            }
            "ldelem" => {
                let e = self.element(of(suffix));
                self.push(e.kind, e.ty);
            }
            "stelem" => self.store_element(of(suffix)),
            "conv" => {
                let mut parts = suffix.split('.');
                let mut first = parts.next().unwrap_or("");
                let checked = first == "ovf";
                if checked {
                    first = parts.next().unwrap_or("");
                }
                let unsigned = parts.next() == Some("un");
                match first {
                    // Only tells that the number has no sign.
                    "r" => self.convert(Type::R8, true, false),
                    _ => {
                        let to = of(first).unwrap_or(Type::Unknown);
                        let unsigned = unsigned || !checked && matches!(to, Type::U8 | Type::U);
                        self.convert(to, unsigned, checked);
                    }
                }
            }
            _ => drop(self.lost(&format!("the instruction {name} is not supported"))),
        }
    }
}

/// The type that arithmetic gives to small numbers.
pub fn promoted(t: &Type) -> Type {
    match t {
        Type::I1 | Type::U1 | Type::I2 | Type::U2 | Type::Char | Type::Bool => Type::I4,
        t => t.clone(),
    }
}

/// The type of the result of an operation.
pub fn binary_type(op: Op, left: &Type, right: &Type, unsigned: bool) -> Type {
    let bits = matches!(op, Op::And | Op::Or | Op::Xor);
    if bits && left == right && !matches!(left, Type::I1 | Type::U1 | Type::I2 | Type::U2 | Type::Char) {
        return left.clone();
    }
    // The value of an enumeration combined with a constant.
    if bits {
        match (left, right) {
            (Type::Named(..), r) if r.is_integer() => return left.clone(),
            (l, Type::Named(..)) if l.is_integer() => return right.clone(),
            (Type::Bool, Type::I4) | (Type::I4, Type::Bool) => return Type::I4,
            _ => {}
        }
    }
    if left.target().is_some() || right.target().is_some() {
        return match (left.target().is_some(), right.target().is_some()) {
            (true, true) => Type::I8,
            (true, false) => left.clone(),
            _ => right.clone(),
        };
    }
    let (l, r) = (promoted(left), promoted(right));
    let ty = match op {
        Op::Shl | Op::Shr => l,
        _ if l == r => l,
        _ if l.is_float() || r.is_float() => Type::R8,
        _ => [Type::U, Type::I, Type::U8, Type::I8, Type::U4].into_iter().find(|t| l == *t || r == *t).unwrap_or(Type::I4),
    };
    match (unsigned, &ty) {
        (true, Type::I4) => Type::U4,
        (true, Type::I8) => Type::U8,
        (true, Type::I) => Type::U,
        _ => ty,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Get,
    Set,
    Add,
    Remove,
}

impl Assembly<'_> {
    /// The property or event that a method stands for, and what it does to it.
    pub fn property_of(&self, method: &MethodRef) -> Option<(String, Role)> {
        const SPECIAL: u32 = 0x800;
        if method.own.is_some_and(|m| self.methods[m].flags & SPECIAL == 0) || !method.args.is_empty() || method.signature.generics > 0 {
            return None;
        }
        // An interface can be in front of the name.
        let last = method.name.rfind('.').map_or(0, |i| i + 1);
        let (prefix, name) = method.name[last..].split_once('_')?;
        let count = method.signature.params.len();
        let role = match prefix {
            "get" if method.signature.returns != Type::Void => Role::Get,
            "set" if count > 0 => Role::Set,
            "add" if count == 1 => Role::Add,
            "remove" if count == 1 => Role::Remove,
            _ => return None,
        };
        let same = |m: Option<usize>| m.is_some() && m == method.own;
        if let Some(def) = self.own(&method.owner) {
            let found = def.properties.iter().any(|p| same(p.getter) || same(p.setter)) || def.events.iter().any(|e| same(e.add) || same(e.remove));
            found.then_some(())?;
        }
        Some((name.to_string(), role))
    }
}
