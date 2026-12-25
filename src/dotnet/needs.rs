//! What some methods of a .NET program need to be read alone: the methods that
//! they call, the types that they use, and what these cannot do without.

use super::attributes::Value;
use super::code::{Op, Operand};
use super::dynamic::prepare;
use super::{tables, Assembly, Member, MethodRef, Type, TypeId};
use std::collections::{BTreeMap, BTreeSet};

/// What to write of a program.
#[derive(Debug, Clone, Default)]
pub struct Selection {
    pub methods: BTreeSet<usize>,
    /// Methods written without what they do.
    pub stubs: BTreeSet<usize>,
    /// Types and fields. `None` when only the methods matter.
    pub around: Option<Around>,
}

#[derive(Debug, Clone, Default)]
pub struct Around {
    pub types: BTreeSet<usize>,
    pub fields: BTreeSet<usize>,
    /// Types written with everything that they have.
    pub whole: BTreeSet<usize>,
}

impl Selection {
    pub fn of(methods: BTreeSet<usize>) -> Selection {
        Selection { methods, ..Selection::default() }
    }

    pub fn has_method(&self, method: usize) -> bool {
        self.methods.contains(&method) || self.stubs.contains(&method)
    }

    pub fn has_type(&self, index: usize) -> bool {
        self.around.as_ref().is_some_and(|a| a.types.contains(&index))
    }

    pub fn has_field(&self, field: usize) -> bool {
        self.around.as_ref().is_some_and(|a| a.fields.contains(&field))
    }

    pub fn is_whole(&self, index: usize) -> bool {
        self.around.as_ref().is_some_and(|a| a.whole.contains(&index))
    }
}

const STATIC: u32 = 0x10;
const PUBLIC: u32 = 6;
const VIRTUAL: u32 = 0x40;
const NEW: u32 = 0x100;
/// The static fields of a type get their values before anything needs them.
const EARLY: u32 = 0x10_0000;
/// The distance of a method that nothing calls, but that a type must have.
const UNUSED: usize = usize::MAX;
/// Order and place of the fields in memory.
const LAYOUT: u32 = 0x18;

/// How the names of the methods behind operators start.
pub const OPERATOR: &str = "op_";

/// Operators that a type must have together.
const PAIRS: &[(&str, &str)] = &[("op_Equality", "op_Inequality"), ("op_LessThan", "op_GreaterThan"), ("op_LessThanOrEqual", "op_GreaterThanOrEqual"), ("op_True", "op_False")];

struct Needs<'s, 'a> {
    a: &'s Assembly<'a>,
    depth: usize,
    out: Selection,
    around: Around,
    /// Methods to read, the closest first: the calls that led to each.
    waiting: BTreeSet<(usize, usize)>,
    /// How far each method is.
    distances: BTreeMap<usize, usize>,
    /// Static fields, and what the code that gives them their value uses.
    given: BTreeMap<usize, Vec<Member>>,
    /// Methods that replace each virtual method, and the replaced ones.
    down: BTreeMap<usize, Vec<usize>>,
    up: BTreeMap<usize, Vec<usize>>,
    /// Names that the code only looks for when it runs, and how far it is.
    late: BTreeMap<String, usize>,
}

/// Finds what some methods need. Calls are followed `depth` times at most.
pub fn needs(a: &Assembly, methods: &BTreeSet<usize>, depth: Option<usize>) -> Selection {
    let mut n = Needs { a, depth: depth.unwrap_or(usize::MAX).min(UNUSED - 1), out: Selection::default(), around: Around::default(), waiting: BTreeSet::new(), distances: BTreeMap::new(), given: BTreeMap::new(), down: BTreeMap::new(), up: BTreeMap::new(), late: BTreeMap::new() };
    n.families();
    for m in methods {
        n.method(*m, 0);
    }
    loop {
        while let Some((distance, m)) = n.waiting.pop_first() {
            n.read(m, distance);
        }
        n.late_members();
        if n.waiting.is_empty() {
            break;
        }
    }
    n.out.around = Some(n.around);
    n.out
}

/// A type that the compiler makes for one method or one expression.
fn is_made(a: &Assembly, index: usize) -> bool {
    a.types[index].name.starts_with('<')
}

/// The methods of these types are pieces of others, that share the type.
fn is_shared(a: &Assembly, index: usize) -> bool {
    let name = &a.types[index].name;
    name == "<>c" || name.starts_with("<>c__") || name.starts_with("<PrivateImplementationDetails>") || name == "<Module>"
}

/// Methods of the program that each virtual method replaces: those of its base
/// classes and of its interfaces.
pub fn replaced(a: &Assembly, method: usize) -> Vec<usize> {
    let m = &a.methods[method];
    let t = &a.types[m.owner];
    let mut out: Vec<usize> = t.overrides.iter().filter(|o| o.0 == method).filter_map(|o| o.1.own).collect();
    if m.flags & VIRTUAL == 0 {
        return out;
    }
    let same = |o: &usize| {
        let o = &a.methods[*o];
        o.flags & VIRTUAL != 0 && o.name == m.name && o.generics.len() == m.generics.len() && o.signature.params.len() == m.signature.params.len()
    };
    let own = |t: &Type| if let Type::Named(TypeId::Own(i), _) = t { Some(*i) } else { None };
    if m.flags & NEW == 0 {
        let mut next = t.base.as_ref().and_then(own);
        for _ in 0..super::setup::DEEPEST {
            let Some(base) = next else { break };
            if let Some(found) = a.types[base].methods.clone().find(same) {
                out.push(found);
                break;
            }
            next = a.types[base].base.as_ref().and_then(own);
        }
    }
    let mut seen: BTreeSet<usize> = BTreeSet::new();
    let mut waiting: Vec<usize> = t.interfaces.iter().filter_map(own).collect();
    while let Some(i) = waiting.pop() {
        if seen.insert(i) {
            out.extend(a.types[i].methods.clone().filter(same));
            waiting.extend(a.types[i].interfaces.iter().filter_map(own));
        }
    }
    out
}

impl Needs<'_, '_> {
    fn families(&mut self) {
        for m in 0..self.a.methods.len() {
            for above in replaced(self.a, m) {
                self.down.entry(above).or_default().push(m);
                self.up.entry(m).or_default().push(above);
            }
        }
    }

    /// Adds a method that is `distance` calls away.
    fn method(&mut self, method: usize, distance: usize) {
        if self.distances.get(&method).is_some_and(|d| *d <= distance) {
            return;
        }
        self.distances.insert(method, distance);
        let m = &self.a.methods[method];
        if distance > self.depth && m.body.is_some() {
            self.out.stubs.insert(method);
        } else {
            self.out.stubs.remove(&method);
            self.out.methods.insert(method);
            self.waiting.insert((distance, method));
        }
        self.kind(m.owner, distance);
        m.signature.params.iter().chain([&m.signature.returns]).for_each(|t| self.ty(t, distance));
        m.generics.iter().flat_map(|g| &g.constraints).for_each(|t| self.ty(t, distance));
        self.marks(tables::METHOD, method, distance);
        // `get` and `set` are written together.
        let t = &self.a.types[m.owner];
        let pairs = t.properties.iter().map(|p| [p.getter, p.setter]).chain(t.events.iter().map(|e| [e.add, e.remove]));
        for pair in pairs.filter(|p| p.contains(&Some(method))) {
            pair.into_iter().flatten().for_each(|m| self.method(m, distance));
        }
        if let Some(other) = PAIRS.iter().find_map(|(a, b)| if m.name == *a { Some(b) } else { (m.name == *b).then_some(a) }) {
            for o in t.methods.clone().filter(|o| self.a.methods[*o].name == *other) {
                self.method(o, distance.saturating_add(1));
            }
        }
        // A method that replaces another one only makes sense with it.
        for above in self.up.get(&method).cloned().unwrap_or_default() {
            self.method(above, distance.saturating_add(1));
        }
        for below in self.down.get(&method).cloned().unwrap_or_default() {
            if self.around.types.contains(&self.a.methods[below].owner) {
                self.method(below, distance.saturating_add(1));
            }
        }
        if m.name == ".ctor" && distance <= self.depth {
            self.required(m.owner, distance);
        }
    }

    fn ty(&mut self, ty: &Type, distance: usize) {
        match ty {
            Type::Named(id, args) => {
                if let TypeId::Own(i) = id {
                    self.kind(*i, distance);
                }
                args.iter().for_each(|t| self.ty(t, distance));
            }
            Type::Array(t, _) | Type::Ref(t) | Type::Pointer(t) => self.ty(t, distance),
            Type::Function(s) => s.params.iter().chain([&s.returns]).for_each(|t| self.ty(t, distance)),
            _ => {}
        }
    }

    /// Adds a type of the program, with what it cannot do without.
    fn kind(&mut self, index: usize, distance: usize) {
        if !self.around.types.insert(index) {
            return;
        }
        let t = &self.a.types[index];
        t.base.iter().chain(&t.interfaces).chain(t.generics.iter().flat_map(|g| &g.constraints)).for_each(|t| self.ty(t, distance));
        if let Some(outer) = t.outer {
            self.kind(outer, distance);
        }
        self.marks(tables::TYPE_DEF, index, distance);
        let is_record = t.methods.clone().any(|m| ["<Clone>$", "PrintMembers"].contains(&self.a.methods[m].name.as_str()));
        let is_simple = self.a.is_enum(index) || self.a.is_delegate(index);
        if is_simple || is_record || is_made(self.a, index) && !is_shared(self.a, index) {
            self.around.whole.insert(index);
            t.fields.clone().for_each(|f| self.field(f, distance));
            t.methods.clone().for_each(|m| self.method(m, distance.min(self.depth)));
        } else if self.a.is_struct(index) || t.flags & LAYOUT != 0 {
            t.fields.clone().filter(|f| self.a.fields[*f].flags & STATIC == 0).for_each(|f| self.field(f, distance));
        }
        // The methods of this type that others already need.
        for m in t.methods.clone() {
            if self.up.get(&m).is_some_and(|all| all.iter().any(|a| self.out.has_method(*a))) {
                self.method(m, distance.saturating_add(1));
            }
        }
        if !is_made(self.a, index) {
            // Nothing says yet that an object of this class exists. Structures
            // do not need a constructor.
            self.required(index, if self.a.is_struct(index) { distance } else { UNUSED });
        }
    }

    /// Methods that a library calls, or wants the type to have.
    fn required(&mut self, index: usize, distance: usize) {
        let t = &self.a.types[index];
        let from_library = |ty: &Type| !matches!(ty, Type::Named(TypeId::Own(_), _));
        for m in t.methods.clone() {
            let method = &self.a.methods[m];
            let explicit = t.overrides.iter().any(|o| o.0 == m && from_library(&o.1.owner));
            let replaces = method.flags & (VIRTUAL | NEW) == VIRTUAL;
            let answers = method.flags & (VIRTUAL | NEW | 7) == VIRTUAL | NEW | PUBLIC && t.interfaces.iter().any(from_library);
            if explicit || (replaces || answers) && !self.up.contains_key(&m) {
                self.method(m, distance.saturating_add(1));
            }
        }
    }

    /// The attributes that are types of the program, and the types that they name.
    fn marks(&mut self, table: u8, index: usize, distance: usize) {
        for mark in self.a.attributes(table, index as u32 + 1) {
            if let (Some(maker), Type::Named(TypeId::Own(_), _)) = (mark.made_by.own, &mark.made_by.owner) {
                self.method(maker, distance);
            }
            for value in mark.values.iter().chain(mark.named.iter().map(|n| &n.1)) {
                // Those that the compiler makes come with the code that uses them.
                match value {
                    Value::Type(Type::Named(TypeId::Own(t), _)) if is_made(self.a, *t) => {}
                    Value::Type(t) => self.ty(t, UNUSED),
                    _ => {}
                }
            }
        }
    }

    fn field(&mut self, field: usize, distance: usize) {
        if !self.around.fields.insert(field) {
            return;
        }
        let f = &self.a.fields[field];
        self.kind(f.owner, distance);
        self.ty(&f.ty, distance);
        self.marks(tables::FIELD, field, distance);
        // The source only has the property of such a field.
        if let Some(name) = f.name.strip_prefix('<').and_then(|n| n.strip_suffix(">k__BackingField")) {
            let property = self.a.types[f.owner].properties.iter().find(|p| p.name == name);
            property.into_iter().flat_map(|p| [p.getter, p.setter]).flatten().for_each(|m| self.method(m, distance));
        }
        if f.flags & STATIC == 0 {
            return;
        }
        let Some(start) = self.a.types[f.owner].methods.clone().find(|m| self.a.methods[*m].name == ".cctor") else { return };
        if self.a.types[f.owner].flags & EARLY == 0 || is_shared(self.a, f.owner) {
            return self.method(start, distance);
        }
        // Each field has its own value there, which does not need the others.
        self.values(start);
        self.out.methods.insert(start);
        for used in self.given.get(&field).cloned().unwrap_or_default() {
            self.member(&used, distance);
        }
    }

    /// Any type that is there can be the one whose member the code looks for.
    fn late_members(&mut self) {
        if self.late.is_empty() {
            return;
        }
        let a = self.a;
        let late = self.late.clone();
        for t in self.around.types.clone().into_iter().filter(|t| !is_made(a, *t)) {
            for m in a.types[t].methods.clone() {
                let name = a.methods[m].name.as_str();
                let plain = ["get_", "set_", "add_", "remove_"].iter().find_map(|w| name.strip_prefix(w)).unwrap_or(name);
                let found = if name.starts_with(OPERATOR) { late.get(OPERATOR) } else { late.get(plain).or(late.get(name)) };
                if let Some(distance) = found {
                    self.method(m, distance.saturating_add(1));
                }
            }
            for f in a.types[t].fields.clone() {
                if let Some(distance) = late.get(&a.fields[f].name) {
                    self.field(f, *distance);
                }
            }
        }
    }

    /// Reads which part of a static constructor belongs to each field.
    fn values(&mut self, start: usize) {
        if self.out.methods.contains(&start) {
            return;
        }
        let Some(body) = self.a.body(start) else { return };
        let mut used = Vec::new();
        for i in &body.code {
            let Operand::Token(token) = i.operand else { continue };
            let Some(member) = self.a.member(token) else { continue };
            match &member {
                // Compilers also keep there the methods that they make.
                Member::Field(f) if i.op == Op::Stsfld && f.own.is_some_and(|f| !is_made(self.a, self.a.fields[f].owner)) => {
                    self.given.entry(f.own.unwrap_or_default()).or_default().append(&mut used);
                }
                _ => used.push(member),
            }
        }
    }

    fn member(&mut self, member: &Member, distance: usize) {
        match member {
            Member::Type(t) => self.ty(t, distance),
            Member::Field(f) => {
                self.ty(&f.owner, distance);
                if let Some(f) = f.own {
                    self.field(f, distance);
                }
            }
            Member::Method(m) => self.called(m, distance),
        }
    }

    fn called(&mut self, m: &MethodRef, distance: usize) {
        self.ty(&m.owner, distance);
        m.args.iter().for_each(|t| self.ty(t, distance));
        if let Some(own) = m.own {
            // The pieces of a method are part of it.
            let more = usize::from(!is_made(self.a, self.a.methods[own].owner) && !self.a.methods[own].name.starts_with('<'));
            self.method(own, distance.saturating_add(more));
        }
    }

    /// Follows what the code of a method uses.
    fn read(&mut self, method: usize, distance: usize) {
        let Some(body) = self.a.body(method) else { return };
        for (ty, _) in self.a.locals(&body) {
            self.ty(&ty, distance);
        }
        for i in &body.code {
            if let Operand::Token(token) = i.operand {
                if let Some(member) = self.a.member(token) {
                    self.member(&member, distance);
                }
            }
        }
        for site in prepare(self.a, body.clone()).sites.values() {
            for name in site.names() {
                let found = self.late.entry(name.to_string()).or_insert(distance);
                *found = distance.min(*found);
            }
        }
        for c in &body.clauses {
            if let super::code::Protection::Catch(token) = c.kind {
                if let Some(member) = self.a.member(token) {
                    self.member(&member, distance);
                }
            }
        }
    }
}
