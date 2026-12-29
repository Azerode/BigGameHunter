//! Declarations: namespaces, types, and their members.

use super::body::{initial, initial_value, Initial, name_variables, parameters, prepare, printer, readonly_result, Code, Writer, FAILED};
use super::hidden::{is_gone, is_made, used_by};
use super::lines::Lines;
use super::names::{space_name, valid, Names, Scope};
use super::record::{is_record, Head};
use super::print::{character, declared_operator, float, quoted, Made, Printer};
use crate::decompile::{guarded, Called, Summary, TypePlace};
use crate::dotnet::given::Item;
use crate::dotnet::needs::Selection;
use crate::dotnet::attributes::{Attribute, Value};
use crate::dotnet::signature::{Type, TypeId};
use crate::dotnet::tables;
use crate::dotnet::tree::{Call, Expr, Kind, Stmt};
use crate::dotnet::{Assembly, Generic, MethodRef, Param, TypeDef};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Attributes that the compiler adds by itself, and refuses in the source.
const ADDED: &[&str] = &[
    "AsyncStateMachineAttribute", "IteratorStateMachineAttribute", "AsyncIteratorStateMachineAttribute", "CompilerGeneratedAttribute", "ExtensionAttribute",
    "NullableAttribute", "NullableContextAttribute", "NullablePublicOnlyAttribute", "IsReadOnlyAttribute", "IsByRefLikeAttribute", "IsUnmanagedAttribute",
    "TupleElementNamesAttribute", "DynamicAttribute", "DecimalConstantAttribute", "DefaultMemberAttribute", "ParamArrayAttribute", "FixedBufferAttribute",
    "RequiredMemberAttribute", "CompilerFeatureRequiredAttribute", "NativeIntegerAttribute", "ScopedRefAttribute", "RefSafetyRulesAttribute", "UnverifiableCodeAttribute",
    "EmbeddedAttribute", "SecurityPermissionAttribute", "CompilationRelaxationsAttribute", "RuntimeCompatibilityAttribute", "DebuggableAttribute", "TypeForwardedToAttribute",
    "ParamCollectionAttribute", "PreserveBaseOverridesAttribute", "InAttribute", "OutAttribute", "OptionalAttribute",
];

mod flag {
    pub const STATIC: u32 = 0x10;
    pub const FINAL: u32 = 0x20;
    pub const VIRTUAL: u32 = 0x40;
    pub const NEW: u32 = 0x100;
    pub const ABSTRACT: u32 = 0x400;
    pub const READONLY: u32 = 0x20;
    pub const LITERAL: u32 = 0x40;
    /// Its static fields get their values before anything needs them.
    pub const EARLY: u32 = 0x10_0000;
}

/// What is written, and what the commands say about it.
#[derive(Default)]
pub struct Written {
    pub summaries: Vec<Summary>,
    pub calls: Vec<Called>,
    /// Address of each method that is written inside another, and of that one.
    pub pieces: BTreeMap<u64, u64>,
    pub types: Vec<TypePlace>,
    pub locals: BTreeMap<u64, BTreeSet<String>>,
}

pub struct Declarer<'a> {
    pub a: &'a Assembly<'a>,
    pub names: &'a Names<'a>,
    /// Fields that only a property uses.
    auto: HashSet<usize>,
    /// Methods that were written inside others.
    absorbed: BTreeSet<usize>,
    pub out: Written,
}

/// Fields that are behind a property without code, and the name that takes
/// their place.
pub fn automatic(a: &Assembly, names: &mut Names) -> HashSet<usize> {
    let mut out = HashSet::new();
    for (i, t) in a.types.iter().enumerate() {
        for (n, p) in t.properties.iter().enumerate() {
            let wanted = format!("<{}>k__BackingField", p.name);
            let Some(field) = t.fields.clone().find(|f| a.fields[*f].name == wanted && a.fields[*f].ty == p.signature.returns) else { continue };
            let added = |m: Option<usize>| m.is_none_or(|m| a.has_attribute(tables::METHOD, m as u32 + 1, "System.Runtime.CompilerServices", "CompilerGeneratedAttribute"));
            if p.getter.is_some() && added(p.getter) && added(p.setter) {
                names.fields[field] = names.properties[i][n].clone();
                out.insert(field);
            }
        }
    }
    out
}

fn access(flags: u32) -> &'static str {
    match flags & 7 {
        2 => "private protected ",
        3 => "internal ",
        4 => "protected ",
        5 => "protected internal ",
        6 => "public ",
        _ => "private ",
    }
}

/// How visible each access is, to compare those of a property.
fn rank(flags: u32) -> u32 {
    match flags & 7 {
        0 | 1 => 0,
        n => n,
    }
}

impl<'a> Declarer<'a> {
    pub fn new(a: &'a Assembly<'a>, names: &'a Names<'a>, auto: HashSet<usize>) -> Declarer<'a> {
        Declarer { a, names, auto, absorbed: BTreeSet::new(), out: Written::default() }
    }

    fn scope(&self, ty: Option<usize>, method: Option<usize>) -> Scope {
        Scope { ty, method, head: false }
    }

    pub fn printer(&self, ty: Option<usize>, method: Option<usize>) -> Printer<'a> {
        Printer { a: self.a, names: self.names, scope: self.scope(ty, method), vars: &[], var_names: Vec::new(), taken: HashSet::new(), is_unsafe: Cell::new(false), in_for: None, local_names: None, calls: RefCell::default() }
    }

    /// Types that the compiler adds to every program.
    fn is_hidden(&self, index: usize) -> bool {
        let t = &self.a.types[index];
        let row = index as u32 + 1;
        let empty = t.methods.is_empty() && t.fields.clone().all(|f| self.a.fields[f].data.is_some());
        t.name.ends_with(">e__FixedBuffer") || self.a.described.contains(&index) || t.name == "<Module>" && t.methods.is_empty() && t.fields.is_empty()
            || t.name.starts_with("<PrivateImplementationDetails>") && empty
            || self.a.has_attribute(tables::TYPE_DEF, row, "Microsoft.CodeAnalysis", "EmbeddedAttribute")
    }

    /// Writes the types whose methods are wanted, by namespace.
    pub fn program(&mut self, only: Option<&Selection>, out: &mut Lines) {
        let mut spaces: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (i, t) in self.a.types.iter().enumerate().filter(|(_, t)| t.outer.is_none()) {
            let implied = only.is_none_or(|o| o.around.is_some()) && self.names.is_implied(i);
            if !implied && !self.is_hidden(i) && only.is_none_or(|o| self.contains(i, o)) {
                spaces.entry(&t.space).or_default().push(i);
            }
        }
        for (space, types) in spaces {
            out.space();
            if !space.is_empty() {
                out.line(&format!("namespace {}", space_name(space)));
                out.open();
            }
            for i in types {
                out.space();
                let first = out.count;
                self.type_declaration(i, only, out);
                let space = if space.is_empty() { String::new() } else { space_name(space) };
                self.out.types.push(TypePlace { name: self.a.type_title(TypeId::Own(i)), space, first, count: out.count - first });
            }
            if !space.is_empty() {
                out.close("");
            }
        }
    }

    fn contains(&self, ty: usize, wanted: &Selection) -> bool {
        let t = &self.a.types[ty];
        wanted.has_type(ty) || wanted.around.is_none() && t.methods.clone().any(|m| wanted.has_method(m)) || t.nested.iter().any(|n| self.contains(*n, wanted))
    }

    // Attributes.

    pub fn value(&self, v: &Value, p: &Printer) -> String {
        match v {
            Value::Null => "null".into(),
            Value::Bool(b) => b.to_string(),
            Value::Char(c) => character(*c),
            Value::Int(n, t) => p.number(*n, t).0,
            Value::Float(n, t) => float(*n, t),
            Value::Text(t) => quoted(&t.encode_utf16().collect::<Vec<_>>()),
            Value::Type(t) => p.type_of(t),
            Value::TypeNamed(n) => format!("typeof(object) /* {} */", n.replace("*/", "")),
            Value::List(t, items) => format!("new {}[] {{ {} }}", p.ty(t), items.iter().map(|i| self.value(i, p)).collect::<Vec<_>>().join(", ")),
        }
    }

    fn attribute(&self, attribute: &Attribute, target: &str, p: &Printer) -> Option<String> {
        if matches!(attribute.made_by.owner, Type::Named(id, _) if ADDED.contains(&self.a.names_of(id).1)) {
            return None;
        }
        // The compiler refuses some things to old versions of itself with this.
        if let (Some(Value::Text(why)), Type::Named(id, _)) = (attribute.values.first(), &attribute.made_by.owner) {
            let of_compiler = ["Constructors of types with required members", "Types with embedded references"];
            if self.a.names_of(*id).1 == "ObsoleteAttribute" && of_compiler.iter().any(|t| why.starts_with(t)) {
                return None;
            }
        }
        let name = p.ty(&attribute.made_by.owner);
        let mut given: Vec<String> = attribute.values.iter().map(|v| self.value(v, p)).collect();
        given.extend(attribute.named.iter().map(|(n, v)| format!("{} = {}", self.named_value(&attribute.made_by.owner, n), self.value(v, p))));
        let given = if given.is_empty() { String::new() } else { format!("({})", given.join(", ")) };
        Some(format!("[{target}{}{given}]", name.strip_suffix("Attribute").filter(|n| !n.is_empty() && !n.ends_with('.')).unwrap_or(&name)))
    }

    /// The name of a field or a property that an attribute fills.
    fn named_value(&self, attribute: &Type, name: &str) -> String {
        let mut next = Some(attribute);
        for _ in 0..50 {
            let Some(Type::Named(TypeId::Own(i), _)) = next else { break };
            let def = &self.a.types[*i];
            if let Some(n) = def.properties.iter().position(|p| p.name == name) {
                return self.names.properties[*i][n].clone();
            }
            if let Some(f) = def.fields.clone().find(|f| self.a.fields[*f].name == name) {
                return self.names.fields[f].clone();
            }
            next = def.base.as_ref();
        }
        valid(name)
    }

    fn attributes(&self, table: u8, index: usize, p: &Printer, out: &mut Lines) {
        for a in self.a.attributes(table, index as u32 + 1) {
            if let Some(text) = self.attribute(&a, "", p) {
                out.line(&text);
            }
        }
    }

    /// What the source says about the whole program.
    pub fn assembly(&self, out: &mut Lines) {
        let p = self.printer(None, None);
        for a in self.a.attributes(tables::ASSEMBLY, 1) {
            if let Some(text) = self.attribute(&a, "assembly: ", &p) {
                out.line(&text);
            }
        }
    }

    // Generic parameters.

    fn generics(&self, all: &[Generic], skip: usize, variance: bool) -> String {
        let shown: Vec<String> = all[skip.min(all.len())..]
            .iter()
            .map(|g| {
                let way = match g.flags & 3 {
                    1 if variance => "out ",
                    2 if variance => "in ",
                    _ => "",
                };
                format!("{way}{}", valid(&g.name))
            })
            .collect();
        if shown.is_empty() { String::new() } else { format!("<{}>", shown.join(", ")) }
    }

    pub fn constraints(a: &Assembly, all: &[Generic], skip: usize, p: &Printer) -> String {
        let mut out = String::new();
        for g in &all[skip.min(all.len())..] {
            let mut parts = Vec::new();
            let is_struct = g.flags & 8 != 0;
            let unmanaged = a.has_attribute(tables::GENERIC_PARAM, g.row, "System.Runtime.CompilerServices", "IsUnmanagedAttribute");
            if g.flags & 4 != 0 {
                parts.push("class".to_string());
            }
            if is_struct {
                parts.push(if unmanaged { "unmanaged" } else { "struct" }.to_string());
            }
            for c in g.constraints.iter().filter(|c| !a.is(c, "System", "ValueType") && **c != Type::Object) {
                parts.push(p.ty(c));
            }
            if g.flags & 0x10 != 0 && !is_struct {
                parts.push("new()".to_string());
            }
            if !parts.is_empty() {
                out.push_str(&format!(" where {} : {}", valid(&g.name), parts.join(", ")));
            }
        }
        out
    }

    // Types.

    fn type_access(&self, t: &TypeDef) -> &'static str {
        match t.flags & 7 {
            0 => "internal ",
            1 | 2 => "public ",
            3 => "private ",
            4 => "protected ",
            5 => "internal ",
            6 => "private protected ",
            _ => "protected internal ",
        }
    }

    fn type_declaration(&mut self, index: usize, only: Option<&Selection>, out: &mut Lines) {
        let a = self.a;
        let t = &a.types[index];
        let mut p = self.printer(Some(index), None);
        p.scope.head = true;
        self.attributes(tables::TYPE_DEF, index, &p, out);
        let skip = t.outer.map_or(0, |o| a.types[o].generics.len());
        let name = format!("{}{}", self.names.type_name(index), self.generics(&t.generics, skip, a.is_interface(index) || a.is_delegate(index)));
        let access = self.type_access(t);
        if a.is_enum(index) {
            out.names(a.item_address(Item::Type(index)));
            return self.enumeration(index, &format!("{access}enum {name}"), &p, out);
        }
        let constraints = Self::constraints(a, &t.generics, skip, &p);
        if a.is_delegate(index) {
            if let Some(m) = t.methods.clone().find(|m| a.methods[*m].name == "Invoke") {
                let p = self.printer(Some(index), Some(m));
                let returns = self.returned(m, &p);
                let params = self.parameters(m, &p);
                let word = if p.is_unsafe.get() { "unsafe " } else { "" };
                out.names(a.item_address(Item::Type(index)));
                out.line(&format!("{access}{word}delegate {returns} {name}({params}){constraints};"));
                return;
            }
        }
        let has = |n: &str| a.has_attribute(tables::TYPE_DEF, index as u32 + 1, "System.Runtime.CompilerServices", n);
        const ABSTRACT: u32 = 0x80;
        const SEALED: u32 = 0x100;
        let kind = if a.is_struct(index) {
            let readonly = if has("IsReadOnlyAttribute") { "readonly " } else { "" };
            format!("{readonly}{}struct", if has("IsByRefLikeAttribute") { "ref " } else { "" })
        } else if a.is_interface(index) {
            "interface".to_string()
        } else {
            match (t.flags & ABSTRACT != 0, t.flags & SEALED != 0) {
                (true, true) => "static class",
                (true, false) => "abstract class",
                (false, true) => "sealed class",
                _ => "class",
            }
            .to_string()
        };
        let mut codes = self.codes(index, only);
        let is_record = is_record(a, index);
        let kind = if is_record { kind.replace("struct", "record struct").replace("class", "record") } else { kind };
        let head = if is_record && only.is_none_or(|o| o.is_whole(index)) { self.record_head(index, &mut codes) } else { Head::default() };
        // A record compares itself with others.
        let itself = a.itself(index);
        let own = |t: &Type| is_record && t.generic_args() == [itself.clone()] && a.is(t, "System", "IEquatable`1");
        let base = t.base.iter().filter(|b| **b != Type::Object && !a.is(b, "System", "ValueType"));
        let mut above: Vec<String> = base.map(|b| format!("{}{}", p.ty(b), head.base)).collect();
        above.extend(t.interfaces.iter().filter(|t| !own(t)).map(|b| p.ty(b)));
        let above = if above.is_empty() { String::new() } else { format!(" : {}", above.join(", ")) };
        self.layout(index, out);
        let line = format!("{access}{kind} {name}{}{above}{constraints}", head.params);
        out.names(a.item_address(Item::Type(index)));
        for n in &head.properties {
            out.names(a.item_address(Item::Property(index, *n)));
        }
        self.place([head.made_by], out, |_, out| out.push(&line, head.made_by.and_then(|m| codes.get(&m)).map(|c| c.addr).into_iter().collect()));
        out.open();
        self.members(index, only, codes, &head, out);
        out.close("");
    }

    fn layout(&self, index: usize, out: &mut Lines) {
        let t = &self.a.types[index];
        const SEQUENTIAL: u32 = 0x08;
        const EXPLICIT: u32 = 0x10;
        let kind = match t.flags & 0x18 {
            EXPLICIT => "Explicit",
            SEQUENTIAL if t.layout.is_some_and(|l| l != (0, 1) && l != (0, 0)) => "Sequential",
            SEQUENTIAL if !self.a.is_struct(index) => "Sequential",
            0 if self.a.is_struct(index) => "Auto",
            _ => return,
        };
        let mut text = format!("LayoutKind.{kind}");
        if let Some((pack, size)) = t.layout {
            if pack != 0 {
                text.push_str(&format!(", Pack = {pack}"));
            }
            if size != 0 {
                text.push_str(&format!(", Size = {size}"));
            }
        }
        match t.flags & 0x30000 {
            0x10000 => text.push_str(", CharSet = CharSet.Unicode"),
            0x20000 => text.push_str(", CharSet = CharSet.Auto"),
            _ => {}
        }
        self.names.spaces.borrow_mut().insert("System.Runtime.InteropServices".into());
        out.line(&format!("[StructLayout({text})]"));
    }

    fn enumeration(&self, index: usize, head: &str, p: &Printer, out: &mut Lines) {
        let under = self.a.underlying(index);
        out.line(&if under == Type::I4 { head.to_string() } else { format!("{head} : {}", p.ty(&under)) });
        out.open();
        for f in self.a.types[index].fields.clone().filter(|f| self.a.fields[*f].flags & flag::STATIC != 0) {
            let value = match self.a.constant_value(tables::FIELD, f as u32 + 1) {
                Some(Value::Int(n, t)) => if t.is_unsigned() { (n as u64).to_string() } else { n.to_string() },
                Some(v) => self.value(&v, p),
                None => continue,
            };
            out.names(self.a.item_address(Item::Field(f)));
            out.line(&format!("{} = {value},", self.names.fields[f]));
        }
        out.close("");
    }

    // Members.

    /// A method in its long form uses what the compiler made: this must then be
    /// written too, even when the methods that made it are complete.
    fn keep_used(&mut self, codes: &HashMap<usize, Code>) {
        let a = self.a;
        let mut waiting: Vec<(BTreeSet<usize>, BTreeSet<usize>)> = codes.values().filter(|c| c.refused.is_some() && !self.absorbed.contains(&c.method)).map(|c| used_by(&c.stmts)).collect();
        while let Some((methods, types)) = waiting.pop() {
            let inside = types.into_iter().filter(|t| is_made(a, *t)).flat_map(|t| a.types[t].methods.clone());
            for m in methods.into_iter().chain(inside) {
                if self.absorbed.remove(&m) {
                    waiting.extend(prepare(a, m).map(|c| used_by(&c.stmts)));
                }
            }
        }
    }

    /// The code of the methods of a type that are written.
    fn codes(&mut self, index: usize, only: Option<&Selection>) -> HashMap<usize, Code> {
        let a = self.a;
        let t = &a.types[index];
        let wanted = |m: usize| only.is_none_or(|o| o.methods.contains(&m));
        let mut codes: HashMap<usize, Code> = t.methods.clone().filter(|m| wanted(*m)).filter_map(|m| prepare(a, m).map(|c| (m, c))).collect();
        // Fields that are not written do not need a value.
        for c in codes.values_mut().filter(|c| a.methods[c.method].name == ".cctor" && t.flags & flag::EARLY != 0) {
            let unused = |f: usize| only.is_some_and(|o| o.around.is_some() && !o.has_field(f));
            c.stmts.retain(|s| !matches!(s, Stmt::Do(Expr { kind: Kind::Assign(place, _), .. }) if matches!(&place.kind, Kind::Field(None, f) if f.own.is_some_and(unused))));
        }
        for (_, c) in &codes {
            self.absorbed.extend(&c.absorbed);
        }
        self.keep_used(&codes);
        codes.retain(|m, _| !self.absorbed.contains(m));
        for (m, c) in &codes {
            let home = a.address(*m).unwrap_or(c.addr);
            self.out.pieces.extend(c.absorbed.iter().filter(|p| self.absorbed.contains(p)).filter_map(|p| a.address(*p)).map(|p| (p, home)));
        }
        let stubs = t.methods.clone().filter(|m| only.is_some_and(|o| o.stubs.contains(m)) && !self.absorbed.contains(m));
        codes.extend(stubs.filter_map(|m| Some((m, Code::stub(m, a.body(m)?.addr)))));
        codes
    }

    fn members(&mut self, index: usize, only: Option<&Selection>, mut codes: HashMap<usize, Code>, head: &Head, out: &mut Lines) {
        let a = self.a;
        let t = &a.types[index];
        let wanted = |m: usize| only.is_none_or(|o| o.has_method(m));
        let mut done: BTreeSet<usize> = head.hidden.clone();
        done.iter().filter_map(|m| codes.remove(m)).for_each(|c| self.sum_up(&c));
        let shows_fields = only.is_none_or(|o| o.around.is_some());
        let mut first = if shows_fields { self.initials(index, &mut codes) } else { HashMap::new() };
        first.retain(|f, _| only.is_none_or(|o| o.has_field(*f)));
        for i in first.values() {
            self.calls(a.address(i.method).unwrap_or(0), &i.calls);
        }
        // The first line already says what this constructor does.
        done.extend(head.made_by);
        head.made_by.and_then(|m| codes.remove(&m)).iter().for_each(|c| self.sum_up(c));
        if shows_fields {
            self.fields(index, only, &first, out);
        }
        for n in 0..t.properties.len() {
            let property = &t.properties[n];
            let parts = [property.getter, property.setter];
            let is_known = head.properties.contains(&n) || parts.iter().flatten().all(|m| head.hidden.contains(m));
            done.extend(parts.iter().flatten());
            if is_known {
                parts.iter().flatten().filter_map(|m| codes.remove(m)).for_each(|c| self.sum_up(&c));
            } else if parts.iter().flatten().any(|m| wanted(*m)) {
                out.space();
                self.place(parts, out, |d, out| d.property(index, n, &first, &mut codes, out));
            }
        }
        for n in 0..t.events.len() {
            let e = &t.events[n];
            let parts = [e.add, e.remove];
            done.extend(parts.iter().flatten());
            if parts.iter().flatten().any(|m| wanted(*m)) {
                out.space();
                self.place(parts, out, |d, out| d.event(index, n, &mut codes, out));
            }
        }
        for m in t.methods.clone().filter(|m| !done.contains(m) && wanted(*m)) {
            // The program starts there when `Main` waits for something.
            let starts = a.methods[m].name == "<Main>" && t.methods.clone().any(|m| a.methods[m].name == "Main");
            if starts || self.absorbed.contains(&m) {
                continue;
            }
            if !self.is_implied(index, m, codes.get(&m), &head.hidden) {
                out.space();
                self.place([Some(m)], out, |d, out| d.method(m, codes.remove(&m), out));
            } else if let Some(c) = codes.remove(&m) {
                self.sum_up(&c);
                // Its lines are those of the values that it gives.
                let given: BTreeSet<u64> = first.values().filter(|i| i.method == m).flat_map(|i| i.places.iter().copied()).collect();
                let lines: Vec<usize> = out.links.iter().filter(|l| l.addresses.iter().any(|a| given.contains(a))).map(|l| l.line).collect();
                if let (Some(start), Some(end), Some(at)) = (lines.iter().min(), lines.iter().max(), a.address(m)) {
                    out.methods.push((at, start - 1, end + 1 - start));
                }
            }
        }
        for n in &t.nested {
            if self.is_hidden(*n) || is_gone(a, *n, &|m| self.absorbed.contains(&m) || !wanted(m)) || only.is_some_and(|o| !self.contains(*n, o)) {
                continue;
            }
            // The place that the compiler reserves for tables of the file.
            if t.name.starts_with("<PrivateImplementationDetails>") {
                continue;
            }
            out.space();
            self.type_declaration(*n, only, out);
        }
    }

    /// Whether C# adds this method by itself: a constructor that does nothing.
    fn is_implied(&self, index: usize, method: usize, code: Option<&Code>, hidden: &BTreeSet<usize>) -> bool {
        let m = &self.a.methods[method];
        let empty = code.is_some_and(|c| c.stmts.is_empty() && c.first.is_none() && c.notes.is_empty());
        if m.name == ".cctor" {
            return empty;
        }
        let t = &self.a.types[index];
        const ABSTRACT: u32 = 0x80;
        let only = t.methods.clone().filter(|m| self.a.methods[*m].name == ".ctor" && !hidden.contains(m)).count() == 1;
        let usual = if t.flags & ABSTRACT != 0 { 4 } else { 6 };
        m.name == ".ctor" && empty && only && m.signature.params.is_empty() && m.flags & 7 == usual && !self.a.is_struct(index)
    }

    /// Values that every constructor gives to fields before anything else. They
    /// are written with the fields.
    fn initials(&self, index: usize, codes: &mut HashMap<usize, Code>) -> HashMap<usize, Initial> {
        let a = self.a;
        let t = &a.types[index];
        let mut out = HashMap::new();
        let text = |code: &Code, e: &Expr| initial_value(a, self.names, code, e);
        let own = |f: usize| t.fields.contains(&f);
        // Static fields.
        let start = t.methods.clone().find(|m| a.methods[*m].name == ".cctor");
        if let Some(code) = start.and_then(|m| codes.get_mut(&m)) {
            let all: Option<Vec<(usize, Expr)>> = code.stmts.iter().map(|s| initial(s, &code.vars).filter(|(f, _)| own(*f) && a.fields[*f].flags & flag::STATIC != 0)).collect();
            let ordered = |l: &Vec<(usize, Expr)>| l.windows(2).all(|w| w[0].0 < w[1].0);
            if let Some(list) = all.filter(|l| t.flags & flag::EARLY != 0 && ordered(l) && code.notes.is_empty()) {
                out.extend(list.into_iter().map(|(f, e)| (f, text(code, &e))));
                code.stmts.clear();
            }
        }
        // Fields of objects: only constructors that call the base class give them.
        if a.is_struct(index) {
            return out;
        }
        let itself = a.itself(index);
        let starting: Vec<usize> = t.methods.clone().filter(|m| a.methods[*m].name == ".ctor" && codes.get(m).is_some_and(|c| c.first.as_ref().is_none_or(|f| f.method.owner != itself))).collect();
        let lists: Vec<Vec<(usize, Expr)>> = starting
            .iter()
            .map(|m| {
                let code = &codes[m];
                code.stmts.iter().map_while(|s| initial(s, &code.vars).filter(|(f, _)| own(*f) && a.fields[*f].flags & flag::STATIC == 0)).collect()
            })
            .collect();
        let Some(shortest) = lists.iter().map(Vec::len).min() else { return out };
        let mut last = None;
        let mut count = 0;
        for i in 0..shortest {
            let (f, e) = &lists[0][i];
            let first = text(&codes[&starting[0]], e);
            let same = lists.iter().zip(&starting).all(|(l, m)| l[i].0 == *f && text(&codes[m], &l[i].1).text == first.text);
            if !same || last.is_some_and(|l| l >= *f) {
                break;
            }
            last = Some(*f);
            out.insert(*f, first);
            count += 1;
        }
        for m in starting {
            codes.get_mut(&m).unwrap().stmts.drain(..count);
        }
        out
    }

    fn fields(&self, index: usize, only: Option<&Selection>, first: &HashMap<usize, Initial>, out: &mut Lines) {
        let a = self.a;
        let t = &a.types[index];
        let events: HashSet<&str> = t.events.iter().map(|e| e.name.as_str()).collect();
        let p = self.printer(Some(index), None);
        for f in t.fields.clone() {
            let field = &a.fields[f];
            if only.is_some_and(|o| !o.has_field(f)) || self.auto.contains(&f) || events.contains(field.name.as_str()) || t.name.starts_with("<PrivateImplementationDetails>") {
                continue;
            }
            self.attributes(tables::FIELD, f, &p, out);
            if let Some(offset) = field.offset {
                self.names.spaces.borrow_mut().insert("System.Runtime.InteropServices".into());
                out.line(&format!("[FieldOffset({offset})]"));
            }
            p.is_unsafe.set(false);
            out.names(a.item_address(Item::Field(f)));
            if let Some((element, count)) = a.buffer(f) {
                out.line(&format!("{}unsafe fixed {} {}[{count}];", access(field.flags), p.ty(&element), self.names.fields[f]));
                continue;
            }
            let ty = p.ty(&field.ty);
            let mut words = access(field.flags).to_string();
            if p.is_unsafe.get() {
                words.push_str("unsafe ");
            }
            let mut value = first.get(&f).map(|i| i.text.clone());
            if field.flags & flag::LITERAL != 0 {
                words.push_str("const ");
                value = a.constant_value(tables::FIELD, f as u32 + 1).map(|v| match v {
                    Value::Int(n, _) => p.number(n, &field.ty).0,
                    v => self.value(&v, &p),
                });
            } else {
                if field.flags & flag::STATIC != 0 {
                    words.push_str("static ");
                }
                if field.flags & flag::READONLY != 0 {
                    words.push_str("readonly ");
                }
                if self.is_required(tables::FIELD, f as u32 + 1) {
                    words.push_str("required ");
                }
                if field.marks.iter().any(|m| a.names_of(*m).1 == "IsVolatile") {
                    words.push_str("volatile ");
                }
            }
            let value = value.map(|v| format!(" = {v}")).unwrap_or_default();
            let places = first.get(&f).map(|i| i.places.clone()).unwrap_or_default();
            out.push(&format!("{words}{ty} {}{value};", self.names.fields[f]), places);
        }
    }

    /// The interface whose method this one answers for, when only the interface
    /// can call it.
    fn explicit(&self, method: usize) -> Option<&'a MethodRef> {
        let m = &self.a.methods[method];
        let found = self.a.types[m.owner].overrides.iter().find(|o| o.0 == method)?;
        (m.flags & 7 <= 1 || m.name.contains('.')).then_some(&found.1)
    }

    /// The words before the type of a method, property or event.
    fn modifiers(&self, method: usize) -> String {
        let m = &self.a.methods[method];
        let owner = m.owner;
        let has_code = m.body.is_some();
        let is_static = if m.flags & flag::STATIC != 0 { "static " } else { "" };
        if self.explicit(method).is_some() {
            return is_static.to_string();
        }
        let mut out = String::new();
        if self.a.is_interface(owner) {
            if m.flags & 7 != 6 {
                out.push_str(access(m.flags));
            }
            if m.flags & flag::STATIC != 0 {
                out.push_str(is_static);
                if m.flags & flag::ABSTRACT != 0 {
                    out.push_str("abstract ");
                }
            } else if has_code && m.flags & flag::VIRTUAL == 0 {
                out.push_str("sealed ");
            }
            return out;
        }
        // A function inside a method can use types that only this class sees.
        out.push_str(if m.name.starts_with('<') && m.name.contains(">g__") && !self.a.types[owner].name.starts_with('<') { "private " } else { access(m.flags) });
        out.push_str(is_static);
        let word = if m.flags & flag::VIRTUAL == 0 {
            ""
        } else {
            match (m.flags & flag::NEW != 0, m.flags & flag::ABSTRACT != 0, m.flags & flag::FINAL != 0) {
                (true, true, _) => "abstract ",
                // It only answers for an interface.
                (true, false, true) => "",
                (true, false, false) => if self.a.is_struct(owner) || self.a.types[owner].flags & 0x100 != 0 { "" } else { "virtual " },
                (false, true, _) => "abstract override ",
                (false, false, true) => "sealed override ",
                (false, false, false) => "override ",
            }
        };
        out.push_str(word);
        out
    }

    fn parameter(&self, method: usize, i: usize, name: &str, p: &Printer) -> String {
        let a = self.a;
        let ty = &a.methods[method].signature.params[i];
        let empty = Param::default();
        let param = a.methods[method].params.get(i).unwrap_or(&empty);
        let has = |space: &str, n: &str| param.row != 0 && a.has_attribute(tables::PARAM, param.row, space, n);
        let mut out = String::new();
        for at in a.attributes(tables::PARAM, param.row) {
            if let Some(text) = self.attribute(&at, "", p) {
                out.push_str(&format!("{text} "));
            }
        }
        if i == 0 && a.has_attribute(tables::METHOD, method as u32 + 1, "System.Runtime.CompilerServices", "ExtensionAttribute") {
            out.push_str("this ");
        }
        if has("System", "ParamArrayAttribute") {
            out.push_str("params ");
        }
        match ty {
            Type::Ref(t) => {
                let own = MethodRef { owner: Type::Unknown, name: String::new(), signature: a.methods[method].signature.clone(), args: Vec::new(), own: Some(method) };
                out.push_str(p.mode(&own, i));
                out.push_str(&p.ty(t));
            }
            t => out.push_str(&p.ty(t)),
        }
        out.push(' ');
        out.push_str(name);
        const OPTIONAL: u32 = 0x10;
        // Those that follow must be optional too.
        let last = a.methods[method].params.iter().skip(i).all(|p| p.flags & OPTIONAL != 0);
        if param.flags & OPTIONAL != 0 && last {
            let value = a.constant_value(tables::PARAM, param.row).map(|v| match v {
                Value::Int(n, _) => p.number(n, ty).0,
                Value::Null => p.default(ty.target().filter(|_| matches!(ty, Type::Ref(_))).unwrap_or(ty)).0,
                v => self.value(&v, p),
            });
            if let Some(v) = value {
                out.push_str(&format!(" = {v}"));
            }
        }
        out
    }

    pub fn parameters(&self, method: usize, p: &Printer) -> String {
        let names = parameters(self.a, method);
        names.iter().enumerate().map(|(i, n)| self.parameter(method, i, n, p)).collect::<Vec<_>>().join(", ")
    }

    fn returned(&self, method: usize, p: &Printer) -> String {
        let m = &self.a.methods[method];
        let readonly = readonly_result(self.a, method);
        match &m.signature.returns {
            Type::Ref(t) if readonly => format!("ref readonly {}", p.ty(t)),
            t => p.ty(t),
        }
    }

    /// Keeps what the commands say about a method.
    fn sum_up(&mut self, code: &Code) {
        let mut gotos = 0;
        code.stmts.iter().for_each(|s| s.walk(&mut |s| gotos += usize::from(matches!(s, Stmt::Goto(_)))));
        if code.is_stub {
            return;
        }
        self.out.summaries.push(Summary { name: self.a.title(code.method), addr: self.a.address(code.method).unwrap_or(code.addr), level: "L2", notes: code.notes.clone(), gotos, size: 0 });
    }

    /// Writes the code of a method under its first line, and tells whether it
    /// uses pointers.
    fn code(&mut self, mut code: Code, head: impl Fn(bool) -> String, out: &mut Lines) -> bool {
        self.sum_up(&code);
        let names = name_variables(self.a, self.names, &mut code);
        let from = self.a.address(code.method).unwrap_or(code.addr);
        self.out.locals.insert(from, names.0.iter().chain(&names.1).filter(|n| !matches!(n.as_str(), "this" | "_")).cloned().collect());
        let mut inside = Lines::default();
        let notes = code.notes.clone();
        let first = code.first.take();
        let p = printer(self.a, self.names, &code, names);
        let mut w = Writer::new(&p, code.addr);
        if guarded(|| w.code(&code.stmts, &mut inside)).is_none() {
            inside = Lines::default();
            inside.line(&format!("// {FAILED}"));
            self.out.summaries.last_mut().unwrap().notes.push(FAILED.into());
        }
        let mut line = head(false);
        if let Some(c) = &first {
            let own = self.a.itself(self.a.methods[code.method].owner);
            let call = w.first(c, c.method.owner == own);
            line.push_str(&call);
        }
        let line = if p.is_unsafe.get() { head(true) + &line[head(false).len()..] } else { line };
        for n in &notes {
            out.line(&format!("// Not certain: {n}"));
        }
        out.push(&line, vec![code.addr]);
        out.open();
        out.append(inside);
        out.close("");
        self.calls(from, &p.calls.take());
        p.is_unsafe.get()
    }

    /// Keeps the calls that a method makes.
    fn calls(&mut self, from: u64, all: &[Made]) {
        for (at, m, arguments) in all {
            let to = m.own.and_then(|i| self.a.address(i));
            let name = match (m.own, &m.owner) {
                (Some(i), _) => self.a.title(i),
                (None, Type::Unknown) => m.name.clone(),
                (None, t) => format!("{}.{}", self.a.show_type(t), m.name),
            };
            self.out.calls.push(Called { from, site: *at, name, to, arguments: arguments.clone(), takes: self.a.show_params(&m.signature) });
        }
    }

    /// Keeps the place of what is written about some methods.
    fn place(&mut self, methods: impl IntoIterator<Item = Option<usize>>, out: &mut Lines, write: impl FnOnce(&mut Self, &mut Lines)) {
        let start = out.count;
        write(self, out);
        let length = out.count - start;
        out.methods.extend(methods.into_iter().flatten().filter_map(|m| self.a.address(m)).map(|a| (a, start, length)));
    }

    fn method(&mut self, method: usize, code: Option<Code>, out: &mut Lines) {
        let a = self.a;
        let m = &a.methods[method];
        let p = self.printer(Some(m.owner), Some(method));
        self.attributes(tables::METHOD, method, &p, out);
        self.native(method, out);
        let params = self.parameters(method, &p);
        let owner = self.names.type_name(m.owner).to_string();
        let name = match m.name.as_str() {
            ".ctor" => format!("{}{owner}", access(m.flags)),
            ".cctor" => format!("static {owner}"),
            "Finalize" if m.signature.params.is_empty() && m.flags & flag::VIRTUAL != 0 && m.flags & flag::NEW == 0 => format!("~{owner}"),
            n => {
                let returns = self.returned(method, &p);
                let mut words = self.modifiers(method);
                if code.is_none() && m.flags & flag::ABSTRACT == 0 && !a.is_interface(m.owner) {
                    words.push_str("extern ");
                }
                if code.as_ref().is_some_and(|c| c.is_async) {
                    words.push_str("async ");
                }
                let special = m.flags & 0x800 != 0 && m.flags & flag::STATIC != 0;
                let shown = match (n, declared_operator(n)) {
                    ("op_Implicit", _) if special => format!("implicit operator {returns}"),
                    ("op_Explicit", _) if special => format!("explicit operator {returns}"),
                    (_, Some(sign)) if special => format!("{returns} operator {sign}"),
                    _ => match self.explicit(method) {
                        Some(e) => format!("{returns} {}.{}", p.ty(&e.owner), e.own.map_or_else(|| valid(&e.name), |i| self.names.methods[i].clone())),
                        None => format!("{returns} {}", self.names.methods[method]),
                    },
                };
                format!("{words}{shown}{}", self.generics(&m.generics, 0, false))
            }
        };
        // Those of a method that replaces another one come from it.
        let own_constraints = self.explicit(method).is_none() && (a.is_interface(m.owner) || m.flags & flag::VIRTUAL == 0 || m.flags & flag::NEW != 0);
        let constraints = if own_constraints { Self::constraints(a, &m.generics, 0, &p) } else { String::new() };
        let is_unsafe = p.is_unsafe.get();
        let head = |word: bool| {
            // `unsafe` comes after the access.
            let text = format!("{name}({params}){constraints}");
            if !word && !is_unsafe {
                return text;
            }
            let place = ["public ", "private ", "internal ", "protected ", "static "].iter().filter_map(|w| text.starts_with(w).then_some(w.len())).max().unwrap_or(0);
            format!("{}unsafe {}", &text[..place], &text[place..])
        };
        match code {
            Some(mut c) => {
                if name.starts_with('~') {
                    finalizer(&mut c);
                }
                _ = self.code(c, head, out);
            }
            None => {
                out.names(a.item_address(Item::Method(method)));
                out.line(&format!("{};", head(false)));
            }
        }
    }

    /// The library that contains the code of a method.
    fn native(&self, method: usize, out: &mut Lines) {
        let m = &self.a.methods[method];
        let Some((library, name, flags)) = &m.native else { return };
        self.names.spaces.borrow_mut().insert("System.Runtime.InteropServices".into());
        let mut text = quoted(&library.encode_utf16().collect::<Vec<_>>());
        if *name != m.name || self.names.methods[method] != *name {
            text.push_str(&format!(", EntryPoint = {}", quoted(&name.encode_utf16().collect::<Vec<_>>())));
        }
        match flags & 6 {
            2 => text.push_str(", CharSet = CharSet.Ansi"),
            4 => text.push_str(", CharSet = CharSet.Unicode"),
            6 => text.push_str(", CharSet = CharSet.Auto"),
            _ => {}
        }
        if flags & 0x40 != 0 {
            text.push_str(", SetLastError = true");
        }
        if flags & 1 != 0 {
            text.push_str(", ExactSpelling = true");
        }
        let convention = match flags & 0x700 {
            0x200 => Some("Cdecl"),
            0x300 => Some("StdCall"),
            0x400 => Some("ThisCall"),
            _ => None,
        };
        if let Some(c) = convention {
            text.push_str(&format!(", CallingConvention = CallingConvention.{c}"));
        }
        const KEEPS_RESULT: u32 = 0x80;
        if m.implementation & KEEPS_RESULT == 0 {
            text.push_str(", PreserveSig = false");
        }
        out.line(&format!("[DllImport({text})]"));
    }

    /// Whether the code that makes the object must fill this member.
    fn is_required(&self, table: u8, row: u32) -> bool {
        self.a.has_attribute(table, row, "System.Runtime.CompilerServices", "RequiredMemberAttribute")
    }

    fn property(&mut self, index: usize, n: usize, first: &HashMap<usize, Initial>, codes: &mut HashMap<usize, Code>, out: &mut Lines) {
        let a = self.a;
        let property = &a.types[index].properties[n];
        let Some(main) = [property.getter, property.setter].into_iter().flatten().max_by_key(|m| rank(a.methods[*m].flags)) else { return };
        let p = self.printer(Some(index), Some(main));
        for at in a.attributes(tables::PROPERTY, property.row) {
            if let Some(text) = self.attribute(&at, "", &p) {
                out.line(&text);
            }
        }
        let ty = match property.getter {
            Some(g) => self.returned(g, &p),
            None => p.ty(&property.signature.returns),
        };
        let mut name = self.names.properties[index][n].clone();
        let from = property.getter.unwrap_or(main);
        let count = property.signature.params.len();
        if count > 0 {
            let names = parameters(a, from);
            let list: Vec<String> = names.iter().take(count).enumerate().map(|(i, n)| self.parameter(from, i, n, &p)).collect();
            name = format!("this[{}]", list.join(", "));
        }
        if let Some(e) = self.explicit(main) {
            name = format!("{}.{name}", p.ty(&e.owner));
        }
        let field = a.types[index].fields.clone().find(|f| self.auto.contains(f) && self.names.fields[*f] == self.names.properties[index][n]);
        let modifiers = format!("{}{}", self.modifiers(main), if self.is_required(tables::PROPERTY, property.row) { "required " } else { "" });
        // Accessors cannot be `unsafe`, but the whole property can.
        let head = |is_unsafe: bool| format!("{modifiers}{}{ty} {name}", if is_unsafe { "unsafe " } else { "" });
        let parts: Vec<(usize, &str)> = [(property.getter, "get"), (property.setter, "set")].into_iter().filter_map(|(m, w)| m.map(|m| (m, w))).collect();
        let shown: Vec<(usize, String)> = parts
            .into_iter()
            .map(|(m, word)| {
                let method = &a.methods[m];
                let init = word == "set" && method.signature.marks.iter().any(|t| a.names_of(*t).1 == "IsExternalInit");
                let own = if method.flags & 7 != a.methods[main].flags & 7 { access(method.flags) } else { "" };
                (m, format!("{own}{}", if init { "init" } else { word }))
            })
            .collect();
        let empty = shown.iter().all(|(m, _)| !codes.contains_key(m));
        out.names(a.item_address(Item::Property(index, n)));
        if field.is_some() || empty {
            let accessors: Vec<String> = shown.iter().map(|(_, w)| format!("{w};")).collect();
            let value = field.and_then(|f| first.get(&f));
            let places = shown.iter().filter_map(|(m, _)| codes.get(m)).map(|c| c.addr).chain(value.into_iter().flat_map(|v| v.places.clone())).collect();
            let value = value.map(|v| format!(" = {};", v.text)).unwrap_or_default();
            out.push(&format!("{} {{ {} }}{value}", head(p.is_unsafe.get()), accessors.join(" ")), places);
            for (m, _) in &shown {
                if let Some(c) = codes.remove(m) {
                    self.sum_up(&c);
                }
            }
            return;
        }
        let mut inside = Lines::default();
        let mut is_unsafe = p.is_unsafe.get();
        for (m, word) in shown {
            match codes.remove(&m) {
                Some(c) => is_unsafe |= self.code(c, |_| word.clone(), &mut inside),
                None => inside.line(&format!("{word};")),
            }
        }
        out.line(&head(is_unsafe));
        out.open();
        out.append(inside);
        out.close("");
    }

    fn event(&mut self, index: usize, n: usize, codes: &mut HashMap<usize, Code>, out: &mut Lines) {
        let a = self.a;
        let e = &a.types[index].events[n];
        let Some(main) = e.add.or(e.remove) else { return };
        let p = self.printer(Some(index), Some(main));
        for at in a.attributes(tables::EVENT, e.row) {
            if let Some(text) = self.attribute(&at, "", &p) {
                out.line(&text);
            }
        }
        let mut name = self.names.events[index][n].clone();
        if let Some(e) = self.explicit(main) {
            name = format!("{}.{name}", p.ty(&e.owner));
        }
        let (modifiers, ty) = (self.modifiers(main), p.ty(&e.ty));
        let head = |is_unsafe: bool| format!("{modifiers}{}event {ty} {name}", if is_unsafe { "unsafe " } else { "" });
        // The compiler writes the code of an event that has a field of its name.
        let field = a.types[index].fields.clone().any(|f| a.fields[f].name == e.name);
        let parts = [(e.add, "add"), (e.remove, "remove")];
        out.names(a.item_address(Item::Event(index, n)));
        if field || parts.iter().all(|(m, _)| m.is_none_or(|m| !codes.contains_key(&m))) {
            let all: Vec<Code> = parts.iter().filter_map(|(m, _)| m.and_then(|m| codes.remove(&m))).collect();
            out.push(&format!("{};", head(false)), all.iter().map(|c| c.addr).collect());
            all.iter().for_each(|c| self.sum_up(c));
            return;
        }
        let mut inside = Lines::default();
        let mut is_unsafe = false;
        for (m, word) in parts {
            if let Some(c) = m.and_then(|m| codes.remove(&m)) {
                is_unsafe |= self.code(c, |_| word.to_string(), &mut inside);
            }
        }
        out.line(&head(is_unsafe));
        out.open();
        out.append(inside);
        out.close("");
    }
}

/// `~Name()` calls the one of the base class by itself, whatever happens.
fn finalizer(code: &mut Code) {
    let is_base = |s: &Stmt| matches!(s, Stmt::Do(Expr { kind: Kind::Call(c), .. }) if c.method.name == "Finalize");
    if let [Stmt::Try { catches, finally: Some(f), .. }] = &code.stmts[..] {
        if f.iter().all(is_base) && catches.is_empty() {
            let Some(Stmt::Try { body, .. }) = code.stmts.pop() else { unreachable!() };
            code.stmts = body;
        } else if f.iter().any(is_base) {
            if let Some(Stmt::Try { finally: Some(f), .. }) = code.stmts.first_mut() {
                f.retain(|s| !is_base(s));
            }
        }
    }
}

impl Writer<'_, '_> {
    /// ` : base(...)` or ` : this(...)`
    fn first(&self, c: &Call, same: bool) -> String {
        format!(" : {}{}", if same { "this" } else { "base" }, self.arguments(c))
    }

    /// What a constructor gives to another one.
    pub fn arguments(&self, c: &Call) -> String {
        let text = self.p.text(&Expr::new(Kind::New(Box::new(c.method.clone()), c.args.clone()), c.method.owner.clone(), 0));
        // The arguments are those of `new Base(...)`.
        text.find('(').map_or("()", |i| &text[i..]).to_string()
    }
}
