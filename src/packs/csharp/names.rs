//! Names of types and members, as C# can write them.

use super::infer::extensions;
use super::library::spaces;
use crate::dotnet::given::Item;
use super::hidden::is_closure;
use crate::dotnet::signature::{Args, Signature, Type, TypeId};
use crate::dotnet::{Assembly, Event};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};

const KEYWORDS: &[&str] = &[
    "abstract", "as", "base", "bool", "break", "byte", "case", "catch", "char", "checked", "class", "const", "continue", "decimal", "default",
    "delegate", "do", "double", "else", "enum", "event", "explicit", "extern", "false", "finally", "fixed", "float", "for", "foreach", "goto",
    "if", "implicit", "in", "int", "interface", "internal", "is", "lock", "long", "namespace", "new", "null", "object", "operator", "out",
    "override", "params", "private", "protected", "public", "readonly", "ref", "return", "sbyte", "sealed", "short", "sizeof", "stackalloc",
    "static", "string", "struct", "switch", "this", "throw", "true", "try", "typeof", "uint", "ulong", "unchecked", "unsafe", "ushort", "using",
    "virtual", "void", "volatile", "while",
];

/// Where a name is written: the type, and the method if there is one.
#[derive(Clone, Copy, Default)]
pub struct Scope {
    pub ty: Option<usize>,
    /// Before the `{` of the type, where what it contains has no short name.
    pub head: bool,
    pub method: Option<usize>,
}

/// What a short name means inside a type.
#[derive(Clone, PartialEq)]
enum Seen {
    /// Types of this name, by number of parameters.
    Types(Vec<usize>),
    /// A field or a property of this type.
    Value(Type),
    Other,
}

pub struct Names<'a> {
    a: &'a Assembly<'a>,
    types: Vec<String>,
    pub fields: Vec<String>,
    pub methods: Vec<String>,
    /// By type, then in order.
    pub properties: Vec<Vec<String>>,
    pub events: Vec<Vec<String>>,
    /// Short names that could mean several types.
    unclear: HashSet<String>,
    /// For each type, its members and those of its bases: the types that it
    /// contains with the number of their parameters, or the type of a value.
    members: Vec<HashMap<String, Seen>>,
    /// Namespaces that the text uses.
    pub spaces: RefCell<BTreeSet<String>>,
    /// The types without a name in the source: `new { A = 1 }`.
    nameless: RefCell<BTreeSet<usize>>,
    /// Those that the text had to name.
    pub needed: RefCell<BTreeSet<usize>>,
    /// The function inside a method that the text is in.
    pub inside: Cell<Option<usize>>,
    /// Methods of the program that extend other types.
    pub extensions: HashSet<&'a str>,
    /// `nint` is the usual name since .NET 7.
    recent: bool,
    /// Local variables that the project names, by method and first name, when
    /// they are there.
    pub renamed: RefCell<BTreeSet<(usize, String)>>,
}

/// A name that C# accepts. The compiler gives others to what it adds.
pub fn valid(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        match c {
            c if c.is_ascii_alphanumeric() || c == '_' => out.push(c),
            c if c.is_alphabetic() => out.push(c),
            '<' | '>' | '$' | '-' | '|' | ',' | '.' | '`' | '=' | ' ' | '{' | '}' | '[' | ']' | '(' | ')' | ':' | '/' | '@' | '!' | '#' | '+' | '&' | '*' => out.push('_'),
            // Names that cannot be read, in programs made to resist.
            c => out.push_str(&format!("_{:x}", c as u32)),
        }
    }
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    // Names with two leading underscores are for the compiler, but it accepts them.
    if KEYWORDS.contains(&out.as_str()) { format!("@{out}") } else { out }
}

/// Whether the compiler made a type for `new { A = 1 }`: each parameter of its
/// constructor is a property.
fn is_nameless(a: &Assembly, ty: usize) -> bool {
    let t = &a.types[ty];
    let named = t.name.starts_with("<>f__AnonymousType") || t.name.starts_with("<>__AnonType");
    let made_by = t.methods.clone().find(|m| a.methods[*m].name == ".ctor");
    named && t.outer.is_none() && made_by.is_some_and(|m| a.methods[m].signature.params.len() == t.properties.len())
}

/// The name of a type without the number of its generic parameters.
pub fn bare(name: &str) -> (&str, usize) {
    match name.rsplit_once('`') {
        Some((n, count)) => count.parse().map_or((name, 0), |c| (n, c)),
        None => (name, 0),
    }
}

impl<'a> Names<'a> {
    pub fn new(a: &'a Assembly<'a>) -> Names<'a> {
        let mut out = Names {
            a,
            types: Vec::new(),
            fields: (0..a.fields.len()).map(|f| valid(a.item_name(Item::Field(f)))).collect(),
            methods: (0..a.methods.len()).map(|m| a.method_name(m)).map(|m| valid(m.rsplit_once('.').filter(|_| !m.starts_with('.')).map_or(m, |n| n.1))).collect(),
            properties: Vec::new(),
            events: Vec::new(),
            unclear: HashSet::new(),
            members: Vec::new(),
            spaces: RefCell::default(),
            nameless: RefCell::new((0..a.types.len()).filter(|i| is_nameless(a, *i)).collect()),
            needed: RefCell::default(),
            inside: Cell::default(),
            extensions: extensions(a),
            recent: runtime(a) >= 7,
            renamed: RefCell::default(),
        };
        out.name_types();
        for i in 0..a.types.len() {
            out.name_members(i);
        }
        if let Some(e) = a.entry {
            out.methods[e] = "Main".into();
        }
        out.find_unclear();
        out.members = (0..a.types.len()).map(|i| out.seen(i)).collect();
        for i in 0..a.types.len() {
            out.inherit(i, 0);
        }
        out
    }

    /// Two types at the same place need different names.
    fn name_types(&mut self) {
        let mut taken: HashSet<(Option<usize>, String, String, usize)> = HashSet::new();
        for (i, t) in self.a.types.iter().enumerate() {
            let (name, count) = bare(&t.name);
            let base = valid(self.a.given.types.get(&i).map_or(name, String::as_str));
            let mut name = base.clone();
            let mut n = 1;
            // A type cannot have the name of the one that contains it.
            let outer = t.outer.and_then(|o| self.types.get(o)).cloned();
            let space = if t.outer.is_some() { String::new() } else { t.space.clone() };
            while outer.as_ref() == Some(&name) || !taken.insert((t.outer, space.clone(), name.clone(), count)) {
                n += 1;
                name = format!("{base}_{n}");
            }
            debug_assert_eq!(self.types.len(), i);
            self.types.push(name);
        }
    }

    /// Members of different kinds cannot share a name in C#.
    fn name_members(&mut self, index: usize) {
        let def = &self.a.types[index];
        let mut taken: HashSet<String> = HashSet::from([self.types[index].clone()]);
        taken.extend(def.nested.iter().map(|n| self.types[*n].clone()));
        let mut free = |name: &str, last: bool| {
            let mut out = name.to_string();
            let mut n = 1;
            while taken.contains(&out) {
                n += 1;
                out = format!("{name}_{n}");
            }
            if last {
                taken.insert(out.clone());
            }
            out
        };
        let short = |n: &str| valid(n.rsplit_once('.').map_or(n, |n| n.1));
        let is_explicit = |n: &str| n.contains('.');
        let mut properties = Vec::new();
        for (n, p) in def.properties.iter().enumerate() {
            // `this[...]` is not a name.
            let free_name = p.signature.params.is_empty() && !is_explicit(&p.name);
            let name = short(self.a.item_name(Item::Property(index, n)));
            properties.push(if free_name { free(&name, true) } else { name });
        }
        let name_event = |(n, e): (usize, &Event)| {
            let name = short(self.a.item_name(Item::Event(index, n)));
            if is_explicit(&e.name) { name } else { free(&name, true) }
        };
        let events: Vec<String> = def.events.iter().enumerate().map(name_event).collect();
        let event_names: HashMap<&str, &String> = def.events.iter().zip(&events).map(|(e, n)| (e.name.as_str(), n)).collect();
        for f in def.fields.clone() {
            // The delegate behind an event has its name.
            self.fields[f] = match event_names.get(self.a.fields[f].name.as_str()) {
                Some(name) => name.to_string(),
                None => free(&self.fields[f], true),
            };
        }
        // Methods can share a name between them.
        let mut given: HashMap<String, String> = HashMap::new();
        for m in def.methods.clone() {
            let method = &self.a.methods[m];
            if method.name.starts_with('.') || is_explicit(&method.name) {
                continue;
            }
            let name = given.entry(self.a.method_name(m).to_string()).or_insert_with(|| free(&valid(self.a.method_name(m)), false)).clone();
            self.methods[m] = name;
        }
        self.properties.push(properties);
        self.events.push(events);
    }

    fn seen(&self, index: usize) -> HashMap<String, Seen> {
        let def = &self.a.types[index];
        let mut out = HashMap::new();
        out.extend(def.methods.clone().map(|m| (self.methods[m].clone(), Seen::Other)));
        out.extend(def.events.iter().zip(&self.events[index]).map(|(e, n)| (n.clone(), Seen::Value(e.ty.clone()))));
        out.extend(def.fields.clone().map(|f| (self.fields[f].clone(), Seen::Value(self.a.fields[f].ty.clone()))));
        out.extend(def.properties.iter().zip(&self.properties[index]).map(|(p, n)| (n.clone(), Seen::Value(p.signature.returns.clone()))));
        for n in &def.nested {
            let count = self.a.types[*n].generics.len().saturating_sub(def.generics.len());
            match out.entry(self.types[*n].clone()).or_insert(Seen::Types(Vec::new())) {
                Seen::Types(all) => all.push(count),
                other => *other = Seen::Types(vec![count]),
            }
        }
        out
    }

    /// Adds what comes from the bases that are in the program.
    fn inherit(&mut self, index: usize, depth: usize) {
        let Some(Type::Named(TypeId::Own(base), _)) = self.a.types[index].base else { return };
        if depth > 50 || base == index {
            return;
        }
        self.inherit(base, depth + 1);
        for (name, seen) in self.members[base].clone() {
            self.members[index].entry(name).or_insert(seen);
        }
    }

    /// Whether a short name means something else where it is written, up to the
    /// type that contains what it should mean.
    fn is_taken(&self, name: &str, count: usize, id: TypeId, scope: Scope, last: Option<usize>) -> bool {
        let Some(mut at) = scope.ty else { return false };
        let mut head = scope.head;
        loop {
            if Some(at) == last {
                return false;
            }
            let def = &self.a.types[at];
            let hides = match self.members[at].get(name) {
                Some(Seen::Types(all)) => all.contains(&count),
                // `Color Color` can be both the type and the property.
                Some(Seen::Value(Type::Named(t, _))) => *t != id,
                Some(_) => count == 0,
                None => false,
            };
            if hides && !head || count == 0 && def.generics.iter().any(|g| g.name == name) {
                return true;
            }
            head = false;
            match def.outer {
                Some(o) => at = o,
                None => return false,
            }
        }
    }

    fn find_unclear(&mut self) {
        let mut seen: HashMap<(String, usize), &str> = HashMap::new();
        let own = (0..self.a.types.len()).filter(|i| self.a.types[*i].outer.is_none()).map(|i| (&self.a.types[i].space, self.a.given.types.get(&i).map(|n| (n.as_str(), bare(&self.a.types[i].name).1)).unwrap_or(bare(&self.a.types[i].name))));
        let library = self.a.library_types.iter().filter(|t| t.outer.is_none()).map(|t| (&t.space, bare(&t.name)));
        let mut words: HashSet<&str> = HashSet::new();
        for (space, (name, count)) in own.chain(library) {
            if *seen.entry((valid(name), count)).or_insert(space) != space {
                self.unclear.insert(valid(name));
            }
            words.extend(space.split('.'));
        }
        self.unclear.extend(seen.keys().filter(|k| words.contains(k.0.as_str())).map(|k| k.0.clone()));
        // Names that a namespace of .NET that the program uses also has.
        let used: HashSet<&str> = self.a.types.iter().map(|t| t.space.as_str()).chain(self.a.library_types.iter().map(|t| t.space.as_str())).collect();
        for ((name, count), space) in &seen {
            let whole = if *count > 0 { format!("{name}`{count}") } else { name.clone() };
            if spaces(&whole).iter().any(|s| s != space && used.contains(s)) {
                self.unclear.insert(name.clone());
            }
        }
    }

    pub fn type_name(&self, index: usize) -> &str {
        &self.types[index]
    }

    /// Names of the generic parameters of a type, with those of the types around it.
    fn generic(&self, n: u32, list: Option<&[crate::dotnet::Generic]>) -> String {
        list.and_then(|g| g.get(n as usize)).map_or(format!("T{n}"), |g| valid(&g.name))
    }

    /// A generic type of a method, or of a function inside it.
    pub fn of_method(&self, n: u32, scope: Scope) -> Option<&'a crate::dotnet::Generic> {
        let a = self.a;
        let m = &a.methods[self.inside.get().or(scope.method)?];
        // The class of the variables that methods share has those of the method.
        let t = &a.types[m.owner];
        let around = t.outer.filter(|_| is_closure(a, m.owner)).map_or(&[][..], |o| t.generics.get(a.types[o].generics.len()..).unwrap_or_default());
        around.iter().chain(&m.generics).nth(n as usize)
    }

    pub fn show(&self, t: &Type, scope: Scope) -> String {
        let simple = match t {
            Type::Void => "void",
            Type::Bool => "bool",
            Type::Char => "char",
            Type::I1 => "sbyte",
            Type::U1 => "byte",
            Type::I2 => "short",
            Type::U2 => "ushort",
            Type::I4 => "int",
            Type::U4 => "uint",
            Type::I8 => "long",
            Type::U8 => "ulong",
            Type::R4 => "float",
            Type::R8 => "double",
            Type::I | Type::U if self.recent => if *t == Type::I { "nint" } else { "nuint" },
            Type::I | Type::U => {
                self.spaces.borrow_mut().insert("System".into());
                if *t == Type::I { "IntPtr" } else { "UIntPtr" }
            }
            Type::Text => "string",
            Type::Dynamic => "dynamic",
            Type::Object | Type::Null | Type::Unknown => "object",
            Type::Reference => {
                self.spaces.borrow_mut().insert("System".into());
                "TypedReference"
            }
            Type::Var(n) => return self.generic(*n, scope.ty.map(|t| &self.a.types[t].generics[..])),
            Type::MethodVar(n) => return self.of_method(*n, scope).map_or(format!("T{n}"), |g| valid(&g.name)),
            Type::Array(t, rank) => {
                // The outermost dimensions come first in C#.
                let (mut element, mut ranks) = (&**t, format!("[{}]", ",".repeat(*rank as usize - 1)));
                while let Type::Array(t, rank) = element {
                    ranks.push_str(&format!("[{}]", ",".repeat(*rank as usize - 1)));
                    element = t;
                }
                return format!("{}{ranks}", self.show(element, scope));
            }
            Type::Ref(t) => return format!("ref {}", self.show(t, scope)),
            Type::Pointer(t) => return format!("{}*", self.show(t, scope)),
            Type::Function(s) => return self.function(s, scope),
            Type::Named(id, args) => return self.named(*id, args, scope),
        };
        simple.to_string()
    }

    fn function(&self, s: &Signature, scope: Scope) -> String {
        let types: Vec<String> = s.params.iter().chain([&s.returns]).map(|t| self.show(t, scope)).collect();
        let how = match s.convention {
            1 => " unmanaged[Cdecl]",
            2 => " unmanaged[Stdcall]",
            3 => " unmanaged[Thiscall]",
            4 => " unmanaged[Fastcall]",
            9 => " unmanaged",
            _ => "",
        };
        format!("delegate*{how}<{}>", types.join(", "))
    }

    fn named(&self, id: TypeId, args: &Args, scope: Scope) -> String {
        let (space, name, outer) = self.a.names_of(id);
        if space == "System" && outer.is_none() {
            match (name, &args[..]) {
                ("Nullable`1", [t]) => return format!("{}?", self.show(t, scope)),
                ("Decimal", _) => return "decimal".into(),
                _ if name.starts_with("ValueTuple`") && (2..8).contains(&args.len()) => {
                    let args: Vec<String> = args
                        .iter()
                        .enumerate()
                        .map(|(i, a)| match args.name(i) {
                            Some(name) => format!("{} {}", self.show(a, scope), valid(name)),
                            None => self.show(a, scope),
                        })
                        .collect();
                    return format!("({})", args.join(", "));
                }
                _ => {}
            }
        }
        self.long(id, args, scope)
    }

    /// Whether a type is one of those that have no name in the source, or has
    /// one as its parameter.
    pub fn is_nameless(&self, t: &Type) -> bool {
        match t {
            Type::Named(TypeId::Own(i), args) => self.nameless.borrow().contains(i) || args.iter().any(|a| self.is_nameless(a)),
            Type::Named(_, args) => args.iter().any(|a| self.is_nameless(a)),
            Type::Array(t, _) | Type::Ref(t) => self.is_nameless(t),
            _ => false,
        }
    }

    /// The types without a name that the text does not have to declare.
    pub fn is_implied(&self, ty: usize) -> bool {
        self.nameless.borrow().contains(&ty)
    }

    /// Gives back their name to the types that need one. Whether there are any.
    pub fn name_needed(&self) -> bool {
        let needed = self.needed.take();
        self.nameless.borrow_mut().retain(|t| !needed.contains(t));
        if !needed.is_empty() {
            self.spaces.borrow_mut().clear();
        }
        !needed.is_empty()
    }

    /// The name of a type with those that contain it, without shorter forms.
    pub fn long(&self, id: TypeId, args: &[Type], scope: Scope) -> String {
        let (space, name, outer) = self.a.names_of(id);
        let own = |i: TypeId| if let TypeId::Own(i) = i { Some(i) } else { None };
        // The number of parameters that belong to the types around it.
        let before = match (id, outer) {
            (TypeId::Own(_), Some(TypeId::Own(o))) => self.a.types[o].generics.len(),
            (_, Some(o)) => self.count(o),
            _ => 0,
        }
        .min(args.len());
        let shown = match id {
            TypeId::Own(i) => {
                if self.nameless.borrow().contains(&i) {
                    self.needed.borrow_mut().insert(i);
                }
                self.types[i].clone()
            }
            _ => valid(bare(name).0),
        };
        let given: Vec<String> = args[before..].iter().map(|a| self.show(a, scope)).collect();
        let short = shown;
        let shown = if given.is_empty() { short.clone() } else { format!("{short}<{}>", given.join(", ")) };
        if let Some(o) = outer {
            let place = scope.ty.and_then(|t| if scope.head { self.a.types[t].outer } else { Some(t) });
            let around = place.is_some_and(|t| own(o).is_some_and(|o| self.contains(o, t)));
            let same = args[..before].iter().enumerate().all(|(i, a)| *a == Type::Var(i as u32));
            if around && same && !self.is_taken(&short, given.len(), id, scope, own(o)) {
                return shown;
            }
            return format!("{}.{shown}", self.long(o, &args[..before], scope));
        }
        self.outermost(space, &short, &shown, given.len(), id, scope)
    }

    /// The name of a type that no other one contains.
    fn outermost(&self, space: &str, short: &str, shown: &str, count: usize, id: TypeId, scope: Scope) -> String {
        let clear = !self.unclear.contains(short) && !self.is_taken(short, count, id, scope, None);
        match (space.is_empty(), clear) {
            (true, true) => shown.to_string(),
            (true, false) => format!("global::{shown}"),
            (false, true) => {
                self.spaces.borrow_mut().insert(space.to_string());
                shown.to_string()
            }
            (false, false) => format!("global::{}.{shown}", space_name(space)),
        }
    }

    /// The name of a generic type without its parameters, for `typeof`.
    pub fn open(&self, id: TypeId, scope: Scope) -> String {
        let (space, name, outer) = self.a.names_of(id);
        let short = match id {
            TypeId::Own(i) => self.types[i].clone(),
            _ => valid(bare(name).0),
        };
        let count = self.count(id) - outer.map_or(0, |o| self.count(o));
        let shown = if count > 0 { format!("{short}<{}>", ",".repeat(count - 1)) } else { short.clone() };
        match outer {
            Some(o) => format!("{}.{shown}", self.open(o, scope)),
            None => self.outermost(space, &short, &shown, count, id, scope),
        }
    }

    fn count(&self, id: TypeId) -> usize {
        let (_, name, outer) = self.a.names_of(id);
        if let TypeId::Own(i) = id {
            return self.a.types[i].generics.len();
        }
        bare(name).1 + outer.map_or(0, |o| self.count(o))
    }

    /// Whether a type is another one, or inside it.
    fn contains(&self, outer: usize, mut inner: usize) -> bool {
        loop {
            if inner == outer {
                return true;
            }
            match self.a.types[inner].outer {
                Some(o) => inner = o,
                None => return false,
            }
        }
    }
}

pub fn space_name(space: &str) -> String {
    space.split('.').map(valid).collect::<Vec<_>>().join(".")
}

/// Version of .NET that the program was made for.
pub fn runtime(a: &Assembly) -> u32 {
    use crate::dotnet::tables::ASSEMBLY_REF;
    let version = (1..=a.tables.count(ASSEMBLY_REF)).filter(|r| matches!(a.tables.text(ASSEMBLY_REF, *r, 6).as_str(), "System.Runtime" | "System.Private.CoreLib"));
    version.map(|r| a.tables.cell(ASSEMBLY_REF, r, 0)).max().unwrap_or(0)
}
