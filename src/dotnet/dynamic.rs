//! Operations that only choose what to do when the program runs: those on
//! `dynamic` values. For each one, the compiler keeps a description in a field,
//! fills it the first time that the code comes by, then calls it. Here the
//! description goes with the call, and the rest disappears.

use super::code::{Body, Insn, Op, Operand};
use super::needs::OPERATOR;
use super::signature::{Type, TypeId};
use super::{tables, Assembly, Member, MethodRef};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// What an operation does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    GetMember,
    SetMember,
    GetIndex,
    SetIndex,
    InvokeMember,
    /// Calls the value itself.
    Invoke,
    New,
    Convert,
    /// With the number that .NET gives to the operator.
    Binary(i64),
    Unary(i64),
    /// Whether the member is an event.
    IsEvent,
}

/// What is known about an argument.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Argument {
    flags: i64,
    pub name: Option<String>,
}

impl Argument {
    /// Its type is the one that the code gives, and not that of its value.
    pub fn is_typed(&self) -> bool {
        self.flags & 1 != 0 || self.is_type()
    }

    pub fn is_out(&self) -> bool {
        self.flags & 16 != 0
    }

    /// It is a type, whose static members are used.
    pub fn is_type(&self) -> bool {
        self.flags & 32 != 0
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Site {
    pub action: Action,
    pub flags: i64,
    pub name: String,
    pub types: Vec<Type>,
    pub args: Vec<Argument>,
}

impl Site {
    /// The names that .NET looks for. Those of operators only have their start.
    pub fn names(&self) -> Vec<&str> {
        match self.action {
            Action::GetIndex | Action::SetIndex => vec!["Item"],
            Action::New => vec![".ctor"],
            Action::Binary(_) | Action::Unary(_) | Action::Convert => vec![OPERATOR],
            Action::Invoke => Vec::new(),
            _ => vec![&self.name],
        }
    }

    pub fn is_checked(&self) -> bool {
        self.flags & 1 != 0
    }
}

fn token(i: &Insn) -> Option<u32> {
    if let Operand::Token(t) = i.operand { Some(t) } else { None }
}

fn number(i: &Insn) -> Option<i64> {
    match (i.op, &i.operand) {
        (Op::LdcS | Op::Ldc, Operand::Int(n)) => Some(*n),
        (Op::LdcM1 | Op::Ldc0 | Op::Ldc1 | Op::Ldc2 | Op::Ldc3 | Op::Ldc4 | Op::Ldc5 | Op::Ldc6 | Op::Ldc7 | Op::Ldc8, _) => Some(i.op as i64 - Op::Ldc0 as i64),
        _ => None,
    }
}

struct Reader<'a, 'b> {
    a: &'a Assembly<'b>,
    code: &'a [Insn],
}

impl Reader<'_, '_> {
    fn name(&self, ty: &Type) -> &str {
        if let Type::Named(id, _) = ty { self.a.names_of(*id).1 } else { "" }
    }

    fn method(&self, i: &Insn) -> Option<MethodRef> {
        match self.a.member(token(i).filter(|_| matches!(i.op, Op::Call | Op::Callvirt))?)? {
            Member::Method(m) => Some(m),
            _ => None,
        }
    }

    /// The field with a description that an instruction uses, and the function
    /// that it describes.
    fn field(&self, n: usize, op: Op) -> Option<(u32, Type)> {
        let i = self.code.get(n).filter(|i| i.op == op)?;
        let token = token(i)?;
        let Member::Field(f) = self.a.member(token)? else { return None };
        self.a.is(&f.ty, "System.Runtime.CompilerServices", "CallSite`1").then(|| Some((token, f.ty.generic_args().first()?.clone())))?
    }

    /// Whether a field of the object contains a description, and not its function.
    fn is_site(&self, token: u32) -> bool {
        matches!(self.a.member(token), Some(Member::Field(f)) if self.name(&f.ty) == "CallSite`1")
    }

    /// The part that fills a field, which starts here. Gives the place of the
    /// first instruction after it.
    fn start(&self, n: usize) -> Option<(usize, u32, Site)> {
        let (field, _) = self.field(n, Op::Ldsfld)?;
        let place = |at: u32| self.code.binary_search_by_key(&at, |i| i.at).ok();
        let test = self.code.get(n + 1)?;
        let Operand::Jump(to) = test.operand else { return None };
        let (first, end) = match test.op {
            Op::Brtrue | Op::BrtrueS => (n + 2, place(to)?),
            Op::Brfalse | Op::BrfalseS => {
                let over = self.code.get(n + 2).filter(|i| matches!(i.op, Op::Br | Op::BrS))?;
                let Operand::Jump(end) = over.operand else { return None };
                (place(to).filter(|p| *p == n + 3)?, place(end)?)
            }
            _ => return None,
        };
        let mut last = end.checked_sub(1).filter(|l| *l > first)?;
        if matches!(self.code[last].op, Op::Br | Op::BrS) {
            last -= 1;
        }
        let (filled, _) = self.field(last, Op::Stsfld)?;
        let site = self.site(&self.code[first..last])?;
        (filled == field).then_some((end, field, site))
    }

    /// Reads the instructions that make a description.
    fn site(&self, code: &[Insn]) -> Option<Site> {
        let calls: Vec<(usize, MethodRef)> = code.iter().enumerate().filter_map(|(n, i)| Some((n, self.method(i)?))).collect();
        let binder = calls.iter().find(|c| self.name(&c.1.owner) == "Binder")?;
        let about: Vec<usize> = calls.iter().filter(|c| self.name(&c.1.owner).ends_with("ArgumentInfo")).map(|c| c.0).collect();
        let args = about.iter().map(|n| {
            let (flags, name) = (code.get(n.checked_sub(2)?)?, &code[n - 1]);
            Some(Argument { flags: number(flags)?, name: self.a.string_of(name).map(|n| String::from_utf16_lossy(&n)) })
        });
        let args: Vec<Argument> = args.collect::<Option<_>>()?;
        let before = &code[..about.first().copied().unwrap_or(binder.0)];
        let mut numbers = before.iter().filter_map(number);
        let flags = numbers.next()?;
        let types = before.iter().filter(|i| i.op == Op::Ldtoken).filter_map(token).filter_map(|t| match self.a.member(t)? {
            Member::Type(t) => Some(t),
            _ => None,
        });
        let mut types: Vec<Type> = types.collect();
        // The last one is the class where the code is.
        types.pop()?;
        let action = match binder.1.name.as_str() {
            "GetMember" => Action::GetMember,
            "SetMember" => Action::SetMember,
            "GetIndex" => Action::GetIndex,
            "SetIndex" => Action::SetIndex,
            "InvokeMember" => Action::InvokeMember,
            "Invoke" => Action::Invoke,
            "InvokeConstructor" => Action::New,
            "Convert" => Action::Convert,
            "BinaryOperation" => Action::Binary(numbers.next()?),
            "UnaryOperation" => Action::Unary(numbers.next()?),
            "IsEvent" => Action::IsEvent,
            _ => return None,
        };
        let name = before.iter().find_map(|i| self.a.string_of(i)).map(|n| String::from_utf16_lossy(&n)).unwrap_or_default();
        Some(Site { action, flags, name, types, args })
    }
}

/// Whether some code fills a description.
fn describes(a: &Assembly, body: &Body) -> bool {
    body.code.iter().any(|i| i.op == Op::Stsfld && Reader { a, code: std::slice::from_ref(i) }.field(0, Op::Stsfld).is_some())
}

/// Puts the descriptions with the calls. A method where something is not as
/// expected stays as it is.
pub fn prepare(a: &Assembly, body: Body) -> Body {
    if !a.has_sites() || !describes(a, &body) {
        return body;
    }
    match replaced(a, &body) {
        Some((code, sites)) => Body { code, sites, ..body },
        None => body,
    }
}

type Replaced = (Vec<Insn>, BTreeMap<u32, Rc<Site>>);

fn replaced(a: &Assembly, body: &Body) -> Option<Replaced> {
    let r = Reader { a, code: &body.code };
    let mut out = Vec::with_capacity(body.code.len());
    let mut known: BTreeMap<u32, Rc<Site>> = BTreeMap::new();
    let mut sites = BTreeMap::new();
    // Those whose arguments are being computed.
    let mut open: Vec<(Type, Rc<Site>)> = Vec::new();
    // Jumps can lead to what disappears, so something stays there.
    let nothing = |from: &Insn, to: u32| Insn { at: from.at, size: to - from.at, op: Op::Nop, operand: Operand::None };
    // Methods that wait put them in fields of the object in the meantime.
    let mut stored: BTreeMap<u32, (Type, Rc<Site>)> = BTreeMap::new();
    let is_object = |i: &Insn| i.op == Op::Ldarg0;
    let mut n = 0;
    while let Some(i) = body.code.get(n) {
        if let Some((end, field, site)) = r.start(n) {
            known.insert(field, Rc::new(site));
            out.push(nothing(i, body.code.get(end)?.at));
            n = end;
            continue;
        }
        let next = body.code.get(n + 1);
        if let Some(place) = next.filter(|next| is_object(i) && next.op == Op::Ldfld).and_then(token).filter(|t| stored.contains_key(t)) {
            if !r.is_site(place) {
                open.push(stored[&place].clone());
            }
            out.push(nothing(i, body.code.get(n + 2)?.at));
            n += 2;
            continue;
        }
        if let Some((field, function)) = r.field(n + 1, Op::Ldsfld).filter(|_| is_object(i)) {
            let end = if body.code.get(n + 2)?.op == Op::Ldfld { n + 3 } else { n + 2 };
            if let Some(place) = body.code.get(end).filter(|i| i.op == Op::Stfld).and_then(token) {
                stored.insert(place, (function, known.get(&field)?.clone()));
                out.push(nothing(i, body.code.get(end + 1)?.at));
                n = end + 1;
                continue;
            }
        }
        if let Some((field, function)) = r.field(n, Op::Ldsfld) {
            // The function, then the description that it takes first.
            let (again, _) = r.field(n + 2, Op::Ldsfld).filter(|_| body.code[n + 1].op == Op::Ldfld)?;
            open.push((function, known.get(&field).filter(|_| again == field)?.clone()));
            out.push(nothing(i, body.code.get(n + 3)?.at));
            n += 3;
            continue;
        }
        if let Some(m) = r.method(i).filter(|m| m.name == "Invoke" && open.last().is_some_and(|o| o.0 == m.owner)) {
            let (_, site) = open.pop()?;
            // The description itself comes first.
            let count = m.signature.params.len().checked_sub(1)?;
            let is_right = matches!(site.action, Action::IsEvent | Action::Convert) || site.args.len() == count;
            sites.insert(i.at, is_right.then_some(site)?);
        }
        out.push(i.clone());
        n += 1;
    }
    open.is_empty().then_some((out, sites))
}

/// Puts `dynamic` in a type, as an attribute says for each of its parts.
pub fn mark(ty: &mut Type, flags: &mut dyn Iterator<Item = bool>) {
    let is_dynamic = flags.next().unwrap_or(false);
    match ty {
        Type::Object if is_dynamic => *ty = Type::Dynamic,
        Type::Named(_, args) => args.iter_mut().for_each(|t| mark(t, flags)),
        Type::Array(t, _) | Type::Ref(t) | Type::Pointer(t) => mark(t, flags),
        Type::Function(s) => std::iter::once(&mut s.returns).chain(&mut s.params).for_each(|t| mark(t, flags)),
        _ => {}
    }
}

/// Gives their names to values that go together, as an attribute lists them:
/// those of one type first, then those of the types inside.
fn name_parts(a: &Assembly, ty: &mut Type, names: &mut dyn Iterator<Item = Option<String>>) {
    match ty {
        Type::Named(id, args) => {
            let (space, name, _) = a.names_of(*id);
            if space == "System" && name.starts_with("ValueTuple`") {
                // The last of eight has the others inside.
                let mut own = args.len();
                let mut rest = args.get(7);
                while let Some(Type::Named(_, more)) = rest {
                    own += more.len() - 1;
                    rest = more.get(7);
                }
                let own: Vec<Option<String>> = names.take(own).collect();
                args.set_names(own.into_iter().take(args.len()).collect());
            }
            args.iter_mut().for_each(|t| name_parts(a, t, names));
        }
        Type::Array(t, _) | Type::Ref(t) | Type::Pointer(t) => name_parts(a, t, names),
        _ => {}
    }
}

/// What the attributes of a declaration add to its type.
struct Told {
    dynamic: Option<Vec<bool>>,
    names: Option<Vec<Option<String>>>,
}

impl Told {
    fn add(self, a: &Assembly, ty: &mut Type) {
        if let Some(flags) = self.dynamic {
            mark(ty, &mut flags.into_iter());
        }
        if let Some(names) = self.names {
            name_parts(a, ty, &mut names.into_iter());
        }
    }
}

impl Assembly<'_> {
    /// Whether the program uses this at all.
    fn has_sites(&self) -> bool {
        self.library_types.iter().any(|t| t.name == "CallSite`1")
    }

    /// Finds the types that disappear with `prepare`.
    pub(super) fn find_described(&mut self) {
        if !self.has_sites() {
            return;
        }
        let is_holder = |t: usize| self.types[t].name.starts_with("<>o__");
        let is_function = |t: usize| self.types[t].name.starts_with("<>A{") || self.types[t].name.starts_with("<>F{");
        let own = |ty: &Type| {
            let mut out = Vec::new();
            ty.walk(&mut |t| if let Type::Named(TypeId::Own(i), _) = t { out.push(*i); });
            out
        };
        let mut found: BTreeSet<usize> = (0..self.types.len()).filter(|t| is_holder(*t) || is_function(*t)).collect();
        if found.is_empty() {
            return;
        }
        let (mut kept, mut late) = (BTreeSet::new(), BTreeSet::new());
        for f in self.fields.iter().filter(|f| !is_holder(f.owner)) {
            kept.extend(own(&f.ty));
        }
        for m in 0..self.methods.len() {
            let Some(body) = self.body(m) else { continue };
            let sites = if describes(self, &body) { replaced(self, &body) } else { Some(Replaced::default()) };
            let stays = sites.is_none();
            for site in sites.iter().flat_map(|s| s.1.values()) {
                late.extend(site.names().into_iter().map(String::from).chain(site.args.iter().filter_map(|a| a.name.clone())));
            }
            for i in &body.code {
                match (i.op, token(i).and_then(|t| self.member(t))) {
                    (Op::Newobj, Some(Member::Method(m))) => kept.extend(own(&m.owner)),
                    (Op::Stsfld, Some(Member::Field(f))) if stays => kept.extend(own(&f.owner).into_iter().chain(own(&f.ty))),
                    _ => {}
                }
            }
        }
        found.retain(|t| !kept.contains(t));
        self.described = found;
        self.late = late;
    }

    /// What the attributes say about the type of something.
    fn told(&self, table: u8, row: u32) -> Option<Told> {
        use super::attributes::Value;
        let of = |name: &str| self.has_attribute(table, row, "System.Runtime.CompilerServices", name);
        let (is_dynamic, is_named) = (of("DynamicAttribute"), of("TupleElementNamesAttribute"));
        if row == 0 || !is_dynamic && !is_named {
            return None;
        }
        let all = self.attributes(table, row);
        let find = |name: &str| all.iter().find(|m| self.is(&m.made_by.owner, "System.Runtime.CompilerServices", name)).map(|m| m.values.first());
        let dynamic = find("DynamicAttribute").map(|v| match v {
            Some(Value::List(_, items)) => items.iter().map(|v| matches!(v, Value::Bool(true))).collect(),
            _ => vec![true],
        });
        let names = find("TupleElementNamesAttribute").and_then(|v| match v {
            Some(Value::List(_, items)) => Some(items.iter().map(|v| if let Value::Text(t) = v { Some(t.clone()) } else { None }).collect()),
            _ => None,
        });
        Some(Told { dynamic, names })
    }

    /// Finds the types that the source called `dynamic`, and the names of the
    /// values that go together.
    pub(super) fn complete_types(&mut self) {
        if !self.library_types.iter().any(|t| matches!(t.name.as_str(), "DynamicAttribute" | "TupleElementNamesAttribute")) {
            return;
        }
        for i in 0..self.fields.len() {
            if let Some(told) = self.told(tables::FIELD, i as u32 + 1) {
                let mut ty = self.fields[i].ty.clone();
                told.add(self, &mut ty);
                self.fields[i].ty = ty;
            }
        }
        for i in 0..self.methods.len() {
            for n in 0..self.methods[i].signature.params.len() {
                let row = self.methods[i].params.get(n).map_or(0, |p| p.row);
                if let Some(told) = self.told(tables::PARAM, row) {
                    let mut ty = self.methods[i].signature.params[n].clone();
                    told.add(self, &mut ty);
                    self.methods[i].signature.params[n] = ty;
                }
            }
            let row = self.methods[i].result.as_ref().map_or(0, |p| p.row);
            if let Some(told) = self.told(tables::PARAM, row) {
                let mut ty = self.methods[i].signature.returns.clone();
                told.add(self, &mut ty);
                self.methods[i].signature.returns = ty;
            }
        }
        // Each row gives one interface to a type, in the order of its list.
        let mut before: BTreeMap<usize, usize> = BTreeMap::new();
        for row in 1..=self.tables.count(tables::INTERFACE) {
            let owner = (self.tables.cell(tables::INTERFACE, row, 0) as usize).wrapping_sub(1);
            let n = before.entry(owner).or_insert(0);
            let known = self.types.get(owner).and_then(|t| t.interfaces.get(*n)).cloned();
            *n += 1;
            if let (Some(told), Some(mut ty)) = (self.told(tables::INTERFACE, row), known) {
                told.add(self, &mut ty);
                self.types[owner].interfaces[*n - 1] = ty;
            }
        }
        // What answers for an interface names it again.
        for t in &mut self.types {
            t.overrides.iter_mut().for_each(|o| t.interfaces.iter().for_each(|i| drop(o.1.owner.learn(i))));
        }
        for t in 0..self.types.len() {
            if let (Some(told), Some(mut base)) = (self.told(tables::TYPE_DEF, t as u32 + 1), self.types[t].base.clone()) {
                told.add(self, &mut base);
                self.types[t].base = Some(base);
            }
            for n in 0..self.types[t].properties.len() {
                let p = &self.types[t].properties[n];
                if let Some(told) = self.told(tables::PROPERTY, p.row) {
                    let mut ty = p.signature.returns.clone();
                    told.add(self, &mut ty);
                    self.types[t].properties[n].signature.returns = ty;
                }
            }
            for n in 0..self.types[t].events.len() {
                let e = &self.types[t].events[n];
                if let Some(told) = self.told(tables::EVENT, e.row) {
                    let mut ty = e.ty.clone();
                    told.add(self, &mut ty);
                    self.types[t].events[n].ty = ty;
                }
            }
        }
    }
}
