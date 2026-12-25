//! The names and comments that a project gives to a .NET program. The program
//! keeps its own ones, which also link its parts together.

use super::needs::replaced;
use super::{tables, Assembly, Type, TypeId};
use crate::model::is_identifier;
use crate::project::Project;
use std::collections::{BTreeMap, BTreeSet};

const LATE: &str = "the program looks for it by its name while it runs, as `dynamic` does";

#[derive(Debug, Clone, Default)]
pub struct Given {
    pub types: BTreeMap<usize, String>,
    pub methods: BTreeMap<usize, String>,
    pub fields: BTreeMap<usize, String>,
    /// By type, then by place in its list.
    pub properties: BTreeMap<(usize, usize), String>,
    pub events: BTreeMap<(usize, usize), String>,
    /// For each method, new names of its parameters and local variables.
    pub locals: BTreeMap<usize, BTreeMap<String, String>>,
    pub comments: BTreeMap<u64, String>,
}

impl Given {
    /// Whether anything has another name.
    pub fn has_names(&self) -> bool {
        !(self.types.is_empty() && self.methods.is_empty() && self.fields.is_empty() && self.properties.is_empty() && self.events.is_empty() && self.locals.is_empty())
    }
}

/// Something with a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Item {
    Type(usize),
    Method(usize),
    Field(usize),
    Property(usize, usize),
    Event(usize, usize),
}

const VIRTUAL: u32 = 0x40;
const FINAL: u32 = 0x20;
const NEW: u32 = 0x100;
const SPECIAL: u32 = 0x800;

/// Methods linked by classes that replace those of others: they share a name.
struct Families {
    near: BTreeMap<usize, BTreeSet<usize>>,
}

impl Families {
    fn new(a: &Assembly) -> Families {
        let mut near: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
        for m in 0..a.methods.len() {
            for o in replaced(a, m) {
                near.entry(m).or_default().insert(o);
                near.entry(o).or_default().insert(m);
            }
        }
        Families { near }
    }

    fn of(&self, method: usize) -> BTreeSet<usize> {
        let mut out = BTreeSet::from([method]);
        let mut waiting = vec![method];
        while let Some(m) = waiting.pop() {
            for o in self.near.get(&m).into_iter().flatten() {
                if out.insert(*o) {
                    waiting.push(*o);
                }
            }
        }
        out
    }
}

fn set<K: Ord>(map: &mut BTreeMap<K, String>, key: K, name: Option<String>) {
    match name {
        Some(name) => _ = map.insert(key, name),
        None => _ = map.remove(&key),
    }
}

/// The name that a function inside a method had: `<Main>g__Name|0_0`.
pub fn local_function(name: &str) -> Option<&str> {
    let (_, rest) = name.split_once(">g__")?;
    Some(rest.split_once('|').map_or(rest, |r| r.0))
}

impl Assembly<'_> {
    /// The address by which something is known in projects: its first
    /// instruction, or its row in the tables.
    pub fn item_address(&self, item: Item) -> u64 {
        match item {
            Item::Type(i) => self.row_address(tables::TYPE_DEF, i),
            Item::Method(i) => self.address(i).unwrap_or_else(|| self.row_address(tables::METHOD, i)),
            Item::Field(i) => self.row_address(tables::FIELD, i),
            Item::Property(t, n) => self.row_address(tables::PROPERTY, self.types[t].properties[n].row as usize - 1),
            Item::Event(t, n) => self.row_address(tables::EVENT, self.types[t].events[n].row as usize - 1),
        }
    }

    /// All that can have a name.
    pub fn items(&self) -> Vec<Item> {
        let mut out: Vec<Item> = (0..self.types.len()).map(Item::Type).collect();
        out.extend((0..self.methods.len()).map(Item::Method));
        out.extend((0..self.fields.len()).map(Item::Field));
        for (t, def) in self.types.iter().enumerate() {
            out.extend((0..def.properties.len()).map(|n| Item::Property(t, n)));
            out.extend((0..def.events.len()).map(|n| Item::Event(t, n)));
        }
        out
    }

    /// Takes the names and comments of a project. Gives back what cannot be
    /// used, and why.
    pub fn apply(&mut self, project: &Project) -> Vec<String> {
        let mut refused = Vec::new();
        for tag in project.structures.iter().map(|s| &s.0) {
            refused.push(format!("{tag}: the types of a .NET program are known, and cannot be changed"));
        }
        self.given.comments = project.comments.clone();
        let asked: Vec<(u64, &String)> = project.types.iter().chain(&project.functions).chain(&project.variables).map(|(a, n)| (*a, n)).collect();
        if asked.is_empty() && project.locals.is_empty() && project.features.is_empty() {
            return refused;
        }
        let items: BTreeMap<u64, Item> = self.items().into_iter().map(|i| (self.item_address(i), i)).collect();
        let families = Families::new(self);
        let mut done: Vec<(u64, &String, Vec<Item>)> = Vec::new();
        for (at, name) in asked {
            let same = match items.get(&at) {
                None => Err("nothing with a name is there".to_string()),
                Some(_) if !is_identifier(name) => Err("only the name can change, since the types are known".to_string()),
                Some(item) => self.together(*item, &families),
            };
            match same {
                Ok(same) => {
                    same.iter().for_each(|i| self.name(*i, Some(name)));
                    done.push((at, name, same));
                }
                Err(e) => refused.push(format!("0x{at:x} {name}: {e}")),
            }
        }
        // Only now, since the name can be one that something else had.
        for (at, name, same) in done {
            if same.iter().any(|i| self.is_shared(*i)) {
                same.iter().for_each(|i| self.name(*i, None));
                refused.push(format!("0x{at:x}: the name `{name}` is used twice"));
            }
        }
        for (at, names) in &project.locals {
            match items.get(at) {
                Some(Item::Method(m)) => {
                    let mut names = names.clone();
                    let fixed = |old: &str| self.late.contains(old) && self.methods[*m].params.iter().any(|p| p.name == old);
                    for old in names.keys().filter(|n| fixed(n)) {
                        refused.push(format!("{old} in {}: {LATE}", self.title(*m)));
                    }
                    names.retain(|old, _| !fixed(old));
                    self.given.locals.insert(*m, names);
                }
                _ => refused.push(format!("0x{at:x}: no method is there")),
            }
        }
        let is_method = |at: &u64| matches!(items.get(at), Some(Item::Method(m)) if self.methods[*m].body.is_some());
        refused.extend(project.features.keys().filter(|at| !is_method(at)).map(|at| format!("0x{at:x}: no method starts there")));
        refused
    }

    /// Whether statements of the language look for this name.
    fn is_word(&self, method: usize) -> bool {
        const WORDS: [&str; 9] = ["GetEnumerator", "MoveNext", "get_Current", "Deconstruct", "GetAwaiter", "get_IsCompleted", "GetResult", "Dispose", "GetPinnableReference"];
        let m = &self.methods[method];
        let is_list = || self.types[m.owner].interfaces.iter().any(|t| self.is(t, "System.Collections", "IEnumerable"));
        WORDS.contains(&m.name.as_str()) || m.name == "Add" && is_list()
    }

    /// Whether a library calls this method by its name.
    fn is_expected(&self, method: usize) -> bool {
        let m = &self.methods[method];
        let t = &self.types[m.owner];
        let library = |ty: &Type| !matches!(ty, Type::Named(TypeId::Own(_), _));
        if m.flags & VIRTUAL == 0 {
            return false;
        }
        let alone = replaced(self, method).is_empty();
        let explicit = t.overrides.iter().any(|o| o.0 == method && library(&o.1.owner));
        // Compilers only use these two together to answer for an interface.
        let answers = m.flags & (FINAL | NEW) == FINAL | NEW && t.interfaces.iter().any(library);
        explicit || alone && (m.flags & NEW == 0 || answers)
    }

    /// The property or event that a method or a field is a part of.
    pub fn part_of(&self, item: Item) -> Item {
        let (owner, name) = match item {
            Item::Method(m) => (self.methods[m].owner, ""),
            Item::Field(f) => (self.fields[f].owner, self.fields[f].name.as_str()),
            _ => return item,
        };
        let def = &self.types[owner];
        let method = if let Item::Method(m) = item { Some(m) } else { None };
        let property = def.properties.iter().position(|p| match method {
            Some(_) => [p.getter, p.setter].contains(&method),
            None => name.strip_prefix('<').and_then(|n| n.strip_suffix(">k__BackingField")) == Some(&p.name),
        });
        let event = def.events.iter().position(|e| match method {
            Some(_) => [e.add, e.remove, e.raise].contains(&method),
            None => e.name == name,
        });
        property.map(|n| Item::Property(owner, n)).or(event.map(|n| Item::Event(owner, n))).unwrap_or(item)
    }

    /// All that must have the same name as this one.
    fn together(&self, item: Item, families: &Families) -> Result<Vec<Item>, String> {
        const MADE: &str = "the compiler made it, and the source does not show its name";
        let item = self.part_of(item);
        let is_made = |name: &str| name.starts_with('<');
        let (owner, first) = match item {
            Item::Type(i) => return if is_made(&self.types[i].name) { Err(MADE.into()) } else { Ok(vec![item]) },
            Item::Field(f) => (self.fields[f].owner, None),
            Item::Method(m) => (self.methods[m].owner, Some(m)),
            Item::Property(t, n) => (t, self.types[t].properties[n].getter.or(self.types[t].properties[n].setter)),
            Item::Event(t, n) => (t, self.types[t].events[n].add),
        };
        if owner != 0 && is_made(&self.types[owner].name) || matches!(item, Item::Field(f) if is_made(&self.fields[f].name)) {
            return Err(MADE.into());
        }
        if matches!(item, Item::Property(t, n) if !self.types[t].properties[n].signature.params.is_empty()) {
            return Err("the source shows it as `this[...]`, without a name".into());
        }
        if self.late.contains(self.first_name(item)) {
            return Err(LATE.into());
        }
        let Some(first) = first else { return Ok(vec![item]) };
        let method = &self.methods[first];
        if method.name.starts_with('.') {
            return Err("a constructor has the name of its type".into());
        }
        let waits = self.entry.is_some_and(|e| self.methods[e].name == "<Main>" && self.methods[e].owner == owner) && method.name == "Main";
        if self.entry == Some(first) || waits {
            return Err("the program starts there, and the language wants this name".into());
        }
        if method.name.starts_with("op_") && method.flags & SPECIAL != 0 {
            return Err("this is an operator".into());
        }
        if is_made(&method.name) && local_function(&method.name).is_none() {
            return Err(MADE.into());
        }
        if matches!(item, Item::Method(_)) && local_function(&method.name).is_none() && self.has_attribute(tables::METHOD, first as u32 + 1, "System.Runtime.CompilerServices", "CompilerGeneratedAttribute") {
            return Err(MADE.into());
        }
        if self.is_word(first) {
            return Err("the language uses it by its name, as `foreach` does".into());
        }
        let family = families.of(first);
        if let Some(m) = family.iter().find(|m| self.is_expected(**m)) {
            return Err(format!("a library calls {} by its name", self.title(*m)));
        }
        let all: BTreeSet<Item> = family.into_iter().map(|m| self.part_of(Item::Method(m))).collect();
        Ok(all.into_iter().collect())
    }

    /// Gives a name to something, or takes it back.
    fn name(&mut self, item: Item, name: Option<&str>) {
        let (parts, words) = match item {
            Item::Property(t, n) => ([self.types[t].properties[n].getter, self.types[t].properties[n].setter], ["get_", "set_"]),
            Item::Event(t, n) => ([self.types[t].events[n].add, self.types[t].events[n].remove], ["add_", "remove_"]),
            Item::Method(m) => ([Some(m), None], ["", ""]),
            _ => ([None; 2], [""; 2]),
        };
        let given = &mut self.given;
        for (method, word) in parts.into_iter().zip(words).filter_map(|(m, w)| Some((m?, w))) {
            set(&mut given.methods, method, name.map(|n| format!("{word}{n}")));
        }
        let name = name.map(String::from);
        match item {
            Item::Type(i) => set(&mut given.types, i, name),
            Item::Field(f) => set(&mut given.fields, f, name),
            Item::Property(t, n) => set(&mut given.properties, (t, n), name),
            Item::Event(t, n) => set(&mut given.events, (t, n), name),
            Item::Method(_) => {}
        }
    }

    /// Whether something else at the same place has the same name.
    fn is_shared(&self, item: Item) -> bool {
        let name = self.item_name(item);
        let types = |all: &[usize], generics: Option<usize>| {
            all.iter().copied().any(|o| Item::Type(o) != item && self.item_name(Item::Type(o)) == name && generics.is_none_or(|g| g == self.types[o].generics.len()))
        };
        let owner = match item {
            Item::Type(i) => {
                let t = &self.types[i];
                let beside: Vec<usize> = (0..self.types.len()).filter(|o| self.types[*o].outer == t.outer && self.types[*o].space == t.space).collect();
                if types(&beside, Some(t.generics.len())) {
                    return true;
                }
                let Some(outer) = t.outer else { return false };
                outer
            }
            Item::Method(m) => self.methods[m].owner,
            Item::Field(f) => self.fields[f].owner,
            Item::Property(t, _) | Item::Event(t, _) => t,
        };
        let def = &self.types[owner];
        // Those that only answer for an interface have its name in front.
        let is_other = |o: Item, own: &str| o != item && !own.contains('.') && self.part_of(o) == o && self.item_name(o) == name;
        let overloads = |o: usize| match item {
            Item::Method(m) => {
                let (m, o) = (&self.methods[m], &self.methods[o]);
                m.signature.params != o.signature.params || m.generics.len() != o.generics.len()
            }
            _ => false,
        };
        let is_type = matches!(item, Item::Type(_));
        !is_type && types(&def.nested, None)
            || owner != 0 && self.item_name(Item::Type(owner)) == name
            || def.fields.clone().any(|f| is_other(Item::Field(f), &self.fields[f].name))
            || (0..def.properties.len()).any(|n| is_other(Item::Property(owner, n), &def.properties[n].name))
            || (0..def.events.len()).any(|n| is_other(Item::Event(owner, n), &def.events[n].name))
            || def.methods.clone().any(|m| is_other(Item::Method(m), &self.methods[m].name) && !overloads(m))
    }

    /// The short name of something: the one of the project, or its own without
    /// the number of generic parameters.
    pub fn item_name(&self, item: Item) -> &str {
        let given = &self.given;
        match item {
            Item::Type(i) => given.types.get(&i).map_or_else(|| self.types[i].name.split('`').next().unwrap_or_default(), String::as_str),
            Item::Method(m) => self.method_name(m),
            Item::Field(f) => given.fields.get(&f).unwrap_or(&self.fields[f].name),
            Item::Property(t, n) => given.properties.get(&(t, n)).unwrap_or(&self.types[t].properties[n].name),
            Item::Event(t, n) => given.events.get(&(t, n)).unwrap_or(&self.types[t].events[n].name),
        }
    }

    /// The name that something has in the program.
    fn first_name(&self, item: Item) -> &str {
        match item {
            Item::Type(i) => &self.types[i].name,
            Item::Method(m) => &self.methods[m].name,
            Item::Field(f) => &self.fields[f].name,
            Item::Property(t, n) => &self.types[t].properties[n].name,
            Item::Event(t, n) => &self.types[t].events[n].name,
        }
    }

    /// The full name of something: `Space.Type.Member`.
    pub fn item_title(&self, item: Item) -> String {
        let owner = match item {
            Item::Type(i) => return self.type_title(TypeId::Own(i)),
            Item::Method(m) => return self.title(m),
            Item::Field(f) => self.fields[f].owner,
            Item::Property(t, _) | Item::Event(t, _) => t,
        };
        format!("{}.{}", self.type_title(TypeId::Own(owner)), self.item_name(item))
    }

    /// The name of a method: the one of the project, or its own.
    pub fn method_name(&self, method: usize) -> &str {
        self.given.methods.get(&method).map_or(&self.methods[method].name, String::as_str)
    }
}
