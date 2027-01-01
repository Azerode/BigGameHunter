//! Finds which functions belong to which class: those of its tables, and those
//! that put its tables in an object, since they create or destroy it.

use super::trace::{adjusted, trace, Event, Target, Value};
use super::{Base, Class, Classes, Kind, Method, Slot, Table, MOST_CLASSES, MOST_SLOTS, MOST_ZEROS};
use crate::model::{Function, Program};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Adds the classes that the program does not describe, found by the tables that
/// the code puts at the start of an object.
pub fn complete(program: &Program) -> Vec<Class> {
    let image = &program.image;
    let word = u64::from(image.abi.word());
    let mut list = program.classes.list.clone();
    let known = program.classes.tables();
    let inside = |a: u64| {
        known.range(..=a).next_back().is_some_and(|(start, (c, t))| a - start < word * program.classes.list[*c].tables[*t].slots.len().max(1) as u64)
    };
    let mut starts: BTreeSet<u64> = BTreeSet::new();
    let described: HashSet<u64> = list.iter().filter_map(|c| c.described).collect();
    let mut stored: HashSet<u64> = HashSet::new();
    for f in program.functions.values().filter(|f| f.forwards.is_none()) {
        for e in trace(program, f) {
            if let Event::Stored { object: Value::Param(_, 0) | Value::Returned(_, 0), address } = e {
                stored.insert(address);
                let fixed = image.section_at(address).is_some_and(|s| !s.write || s.name.starts_with(".data.rel.ro"));
                if fixed && address % word == 0 && !inside(address) && !described.contains(&address) {
                    starts.insert(address);
                }
            }
        }
    }
    // Only the true tables of a class are in the code itself.
    for c in list.iter_mut().filter(|c| c.tables.first().is_some_and(|t| !stored.contains(&t.address))) {
        let first = |group: &Vec<Table>| group.first().map_or(0, |t| t.address);
        if let Some(i) = c.copies.iter().position(|g| stored.contains(&first(g))) {
            std::mem::swap(&mut c.tables, &mut c.copies[i]);
        }
    }
    let copies = list.iter().flat_map(|c| c.copies.iter().chain([&c.tables])).flatten().map(|t| t.address);
    for a in copies {
        starts.remove(&a);
    }
    let zeros = program.pack.abstract_as_zero(image);
    for &address in starts.iter().take(MOST_CLASSES) {
        let end = starts.range(address + 1..).next().copied().or(known.range(address..).next().map(|k| *k.0)).unwrap_or(u64::MAX);
        let places = (0..MOST_SLOTS as u64).map(|i| address + i * word).take_while(|p| *p < end);
        let nothing = |place: u64| image.read_uint(place, word) == Some(0) && !image.imports.contains_key(&place);
        // GCC leaves out the two functions that destroy objects of abstract classes.
        let empty = if nothing(address) && nothing(address + word) { 2 } else { 0 };
        let mut slots = vec![Slot::Empty; empty];
        let mut waiting = 0;
        for place in places.skip(empty) {
            // After a function, two zeros can be the start of the next table.
            let most = if slots.len() == empty { MOST_ZEROS } else { 1 };
            if zeros && waiting < most && nothing(place) {
                waiting += 1;
                continue;
            }
            let Some(slot) = slot(program, place) else { break };
            slots.extend(std::iter::repeat_n(Slot::Abstract, std::mem::take(&mut waiting)));
            slots.push(slot);
        }
        // Only functions, one of them of the program.
        if slots.len() == empty || !slots.iter().any(|s| matches!(s, Slot::Code(_) | Slot::Abstract)) {
            continue;
        }
        let name = format!("Class_{address:x}");
        list.push(Class { short: name.clone(), name, tables: vec![Table { address, offset: 0, slots }], ..Class::default() });
    }
    list
}

/// What is at a place of a table, when it can be a method.
fn slot(program: &Program, place: u64) -> Option<Slot> {
    let image = &program.image;
    if let Some(i) = image.imports.get(&place) {
        return Some(if program.pack.is_abstract(&i.name) { Slot::Abstract } else { Slot::Import(i.name.clone()) });
    }
    let target = image.read_uint(place, image.abi.word().into())?;
    // Addresses in the middle of a function are those of a `switch`.
    let whole = program.functions.contains_key(&target) || image.is_code(target) && program.can_start(target);
    whole.then_some(Slot::Code(target))
}

/// What one function does with its object.
#[derive(Default)]
struct Behaviour {
    /// Tables stored at the start of the object, in order, and whether the
    /// object was given to a function before.
    tables: Vec<(usize, bool)>,
    /// Functions of the program that receive the object itself.
    given: Vec<u64>,
    /// Gives the memory of the object back.
    frees: bool,
    /// Its result is the object.
    returns: bool,
}

/// Finds the functions of the classes, and what each one does.
pub fn find_methods(program: &Program, mut classes: Classes) -> Classes {
    mark_abstract(program, &mut classes);
    let tables = classes.tables();
    // Functions that receive another part of the object, and where it is.
    let mut parts: HashMap<u64, i64> = HashMap::new();
    for t in classes.list.iter().flat_map(|c| &c.tables).rev() {
        parts.extend(t.slots.iter().filter_map(|s| if let Slot::Code(a) = s { Some((*a, t.offset)) } else { None }));
    }
    let in_two = program.pack.destroys_in_two(&program.image);
    let behaviours: HashMap<u64, Behaviour> = program
        .functions
        .values()
        .filter(|f| f.forwards.is_none())
        .filter_map(|f| Some((f.addr, behaviour(program, &tables, f, parts.get(&f.addr).map_or(0, |p| -p), in_two)?)))
        .collect();
    let listed: HashSet<u64> = classes.functions().collect();
    // What the tables lead to, directly or by one more call: only destructors
    // are there, never constructors.
    let mut destroying: HashSet<u64> = listed.clone();
    destroying.extend(listed.iter().filter_map(|f| behaviours.get(f)).flat_map(|b| &b.given));

    let mut out: BTreeMap<u64, Method> = BTreeMap::new();
    let mut found: HashMap<u64, (usize, Kind)> = HashMap::new();
    let mut inherits: Vec<(usize, usize)> = Vec::new();
    for (&addr, b) in &behaviours {
        let (Some(first), Some(last)) = (b.tables.first(), b.tables.last()) else { continue };
        // A destructor starts with its own class, then does the same as the
        // destructors of its bases. A constructor does it the other way round.
        let is_base = |base: usize, of: usize| base != of && classes.ancestors(of).contains(&base);
        let shown = destroying.contains(&addr) || b.frees || is_base(last.0, first.0) || first.0 == last.0 && !first.1 && leads_to_destructor(&behaviours, &listed, b);
        // With some compilers, constructors return their object, and destructors put
        // their table before anything else.
        let destroys = if in_two { shown } else { listed.contains(&addr) || !b.returns && !first.1 };
        let (class, kind) = match (destroys, b.frees) {
            (true, true) => (first.0, Kind::Deleter),
            (true, false) => (first.0, Kind::Destructor),
            _ => (last.0, Kind::Constructor),
        };
        let mut order: Vec<usize> = b.tables.iter().map(|t| t.0).collect();
        if !destroys {
            order.reverse();
        }
        inherits.extend(order.windows(2).filter(|w| w[0] != w[1]).map(|w| (w[0], w[1])));
        // Compilers leave out what the next table replaces: the place of the
        // function in the tables tells more.
        found.insert(addr, (class, kind));
        if !listed.contains(&addr) {
            out.insert(addr, Method { class, kind, label: label(kind).into() });
        }
    }
    // Calls between constructors, or between destructors, also tell the bases.
    for (addr, b) in &behaviours {
        let Some((own, kind)) = found.get(addr).filter(|m| b.tables.first() == b.tables.last() && m.1 != Kind::Deleter) else { continue };
        let others = b.given.iter().filter_map(|g| found.get(g)).filter(|m| m.1 == *kind && m.0 != *own);
        inherits.extend(others.take(1).map(|m| (*own, m.0)));
    }
    inherits.sort_unstable();
    inherits.dedup();
    for (class, base) in inherits {
        let known = classes.list[class].described.is_some() || !classes.list[class].bases.is_empty() || classes.ancestors(base).contains(&class);
        if !known {
            classes.list[class].bases.push(Base { class: base, offset: Some(0), shared: false, public: true });
        }
    }
    name_listed(program, &classes, &behaviours, &found, &mut out);
    classes.methods = out;
    classes.places = tables;
    classes
}

fn label(kind: Kind) -> &'static str {
    match kind {
        Kind::Constructor => "constructor",
        Kind::Destructor => "destructor",
        Kind::Deleter => "delete",
        Kind::Method | Kind::Step => "",
    }
}

/// Whether a function gives its object to a destructor that is in a table.
fn leads_to_destructor(behaviours: &HashMap<u64, Behaviour>, listed: &HashSet<u64>, b: &Behaviour) -> bool {
    b.given.iter().any(|g| listed.contains(g) && behaviours.get(g).is_some_and(|b| !b.tables.is_empty()))
}

/// Abstract methods lead to a function that only tells the mistake.
fn mark_abstract(program: &Program, classes: &mut Classes) {
    for s in classes.list.iter_mut().flat_map(|c| &mut c.tables).flat_map(|t| &mut t.slots) {
        let name = match s {
            Slot::Code(a) => program.functions.get(a).and_then(|f| f.forwards.as_deref()).or_else(|| program.raw_name(*a)),
            Slot::Import(name) => Some(name.as_str()),
            _ => None,
        };
        if name.is_some_and(|n| program.pack.is_abstract(n)) {
            *s = Slot::Abstract;
        }
    }
}

/// `start` is where the object starts, from what the function receives.
/// `in_two` tells that one function destroys the object and another frees it.
fn behaviour(program: &Program, tables: &BTreeMap<u64, (usize, usize)>, f: &Function, start: i64, in_two: bool) -> Option<Behaviour> {
    let events = trace(program, f);
    let class_of = |address: &u64| tables.get(address).filter(|t| t.1 == 0).map(|t| t.0);
    // On x86 the object comes in a register or on the stack.
    let stored = events.iter().find_map(|e| match e {
        Event::Stored { object: Value::Param(n, at), address } if *at == start => class_of(address).map(|_| *n),
        _ => None,
    });
    let mut out = Behaviour::default();
    // The constructors of some compilers give their object back, and their callers can
    // go on with this value.
    let mut same: HashSet<u64> = HashSet::new();
    for e in &events {
        let own = |v: &Value| match v {
            Value::Param(n, at) => *at == start && stored.is_none_or(|s| s == *n),
            Value::Returned(call, 0) => same.contains(call),
            _ => false,
        };
        match e {
            Event::Stored { object, address } if own(object) => out.tables.extend(class_of(address).map(|c| (c, !out.given.is_empty()))),
            Event::Call { at, target, first } if first.iter().any(own) => {
                match target {
                    Target::Import(name) => out.frees |= program.pack.frees(name),
                    Target::Code(t) if program.raw_name(*t).is_some_and(|n| program.pack.frees(n)) => out.frees = true,
                    Target::Code(t) => out.given.push(*t),
                    Target::Unknown => {}
                }
                if !in_two {
                    same.insert(*at);
                }
            }
            Event::Return(Some(v @ Value::Param(..))) if own(v) => out.returns = true,
            _ => {}
        }
    }
    (!out.tables.is_empty() || out.frees || !out.given.is_empty()).then_some(out)
}

/// A place of the tables of a class and of those that are based on it.
type Family = (usize, i64, usize);

/// Gives a name to the functions of the tables.
fn name_listed(program: &Program, classes: &Classes, behaviours: &HashMap<u64, Behaviour>, found: &HashMap<u64, (usize, Kind)>, out: &mut BTreeMap<u64, Method>) {
    // Where each function is: the class whose table has it, and the family.
    let mut places: BTreeMap<u64, Vec<(usize, Family)>> = BTreeMap::new();
    let mut steps: BTreeMap<u64, u64> = BTreeMap::new();
    // Names that some of the methods still have.
    let mut labels: BTreeMap<Family, String> = BTreeMap::new();
    for (c, class) in classes.list.iter().enumerate() {
        for t in &class.tables {
            for (i, s) in t.slots.iter().enumerate() {
                let family = || {
                    let (root, offset) = classes.origin(c, t.offset, i);
                    (root, offset, i)
                };
                if let Some(name) = if let Slot::Import(name) = s { program.pack.method_name(name) } else { None } {
                    labels.entry(family()).or_insert(name);
                }
                let Slot::Code(a) = s else { continue };
                let family = family();
                places.entry(*a).or_default().push((c, family));
                let step = program.functions.get(a).filter(|_| t.offset != 0).and_then(|f| adjusted(program, f));
                if let Some((to, _)) = step {
                    steps.insert(*a, to);
                    places.entry(to).or_default().push((c, family));
                }
            }
        }
    }
    let kinds = destroying_families(program, behaviours, &places, found);
    for (a, list) in &places {
        let Some(name) = program.raw_name(*a).and_then(|n| program.pack.method_name(n)) else { continue };
        for (_, family) in list {
            labels.entry(*family).or_insert_with(|| name.clone());
        }
    }
    for (a, list) in &places {
        if steps.contains_key(a) || out.contains_key(a) {
            continue;
        }
        let Some(class) = owner(classes, list) else { continue };
        // Linkers keep only one of the functions that do the same.
        let full = program.raw_name(*a).and_then(|n| program.pack.readable(n));
        let own = |o: crate::packs::Owner| o.name == classes.list[class].name;
        if full.is_some_and(|f| !f.1.contains(&format!("{}::", classes.list[class].name))) && !program.raw_name(*a).and_then(|n| program.pack.owner(n)).is_some_and(own) {
            continue;
        }
        // A place in the table of a base says more than one of its own.
        let at_start = |f: &Family| classes.origin(class, 0, f.2) == (f.0, f.1);
        let family = list.iter().map(|p| p.1).min_by_key(|f| (f.0 == class, !at_start(f), f.1, f.2)).expect("a function of a table has a place");
        let kind = list.iter().find_map(|p| kinds.get(&(*a, p.1))).copied().unwrap_or(Kind::Method);
        let common = classes.common_name(family.2).map(str::to_string);
        let label = match (kind, common.as_ref().or(labels.get(&family))) {
            (Kind::Method, Some(known)) => known.clone(),
            (Kind::Method, None) => format!("method_{}", family.2.saturating_sub(classes.words.len())),
            _ => label(kind).to_string(),
        };
        // Positions start again in the table of another base.
        let first = family.0 == class || at_start(&family);
        let label = if first { label } else { format!("{}_{label}", classes.list[family.0].short) };
        out.insert(*a, Method { class, kind, label });
    }
    for (a, to) in steps {
        if let Some(m) = out.get(&to).cloned() {
            out.insert(a, Method { kind: Kind::Step, label: format!("{}_step", m.label), ..m });
        }
    }
}

/// The class that a function of tables belongs to: the one that the others are
/// based on. Functions that say the same can be one for the linker, and then
/// belong to no class.
fn owner(classes: &Classes, places: &[(usize, Family)]) -> Option<usize> {
    let mut having: Vec<usize> = places.iter().map(|p| p.0).collect();
    having.sort_unstable();
    having.dedup();
    if having.len() == 1 {
        return Some(having[0]);
    }
    let all_from = |c: &usize| having.iter().all(|o| o == c || classes.ancestors(*o).contains(c));
    having.iter().copied().find(all_from).or_else(|| {
        // The program can lack the tables of the class that has it first.
        let position = |p: &(usize, Family)| (p.1 .1, p.1 .2);
        let same = places.iter().all(|p| position(p) == position(&places[0]));
        classes.ancestors(having[0]).into_iter().find(all_from).filter(|c| same && classes.list[*c].tables.is_empty())
    })
}

/// Which functions of the tables destroy their object.
fn destroying_families(
    program: &Program,
    behaviours: &HashMap<u64, Behaviour>,
    places: &BTreeMap<u64, Vec<(usize, Family)>>,
    known: &HashMap<u64, (usize, Kind)>,
) -> HashMap<(u64, Family), Kind> {
    let mut kinds: BTreeMap<Family, Kind> = BTreeMap::new();
    let in_two = program.pack.destroys_in_two(&program.image);
    let kind_of = |a: &u64| known.get(a).map(|k| k.1).filter(|k| matches!(k, Kind::Destructor | Kind::Deleter));
    let kind = |a: &u64| {
        let b = behaviours.get(a);
        let leads = || b.is_some_and(|b| b.given.iter().any(|g| !places.contains_key(g) && kind_of(g).is_some()));
        if b.is_some_and(|b| b.frees) || !in_two && (kind_of(a).is_some() || leads()) { Some(Kind::Deleter) } else { kind_of(a) }
    };
    for (a, list) in places {
        for (_, family) in list {
            if let Some(k) = kind(a) {
                let entry = kinds.entry(*family).or_insert(k);
                *entry = (*entry).max(k);
            }
        }
    }
    if in_two {
        // The one that keeps the memory comes just before.
        let deleters: Vec<Family> = kinds.iter().filter(|k| *k.1 == Kind::Deleter).map(|k| *k.0).collect();
        for (root, offset, position) in deleters {
            if let Some(before) = position.checked_sub(1) {
                kinds.insert((root, offset, before), Kind::Destructor);
            }
        }
    }
    let all = places.iter().flat_map(|(a, list)| list.iter().map(|p| (*a, p.1)));
    all.filter_map(|(a, family)| Some(((a, family), *kinds.get(&family)?))).collect()
}
