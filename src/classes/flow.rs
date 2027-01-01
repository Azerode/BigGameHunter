//! Follows the objects of a program from function to function, to know the class
//! of what the code handles, the fields that it uses, and the methods that its
//! virtual calls reach.

use super::trace::{follow, Event, Source, Target, Trace, Value};
use super::{Classes, Kind, Slot};
use crate::ctype::CType;
use crate::image::{Abi, Format};
use crate::model::Program;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Largest object whose fields are shown, in bytes.
pub const LARGEST: i64 = 1 << 20;
/// Functions that one place of the tables can lead to, among those looked at.
const MOST_REACHED: usize = 32;

/// An address that leads to an object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Lead {
    /// Addresses to read before the object: 1 when this is its own.
    pub depth: u8,
    pub class: usize,
    /// Distance from the start of the object.
    pub offset: i64,
}

impl Lead {
    fn to(class: usize) -> Lead {
        Lead { depth: 1, class, offset: 0 }
    }

    fn moved(self, by: i64) -> Option<Lead> {
        match self.depth {
            1 => Some(Lead { offset: self.offset.checked_add(by)?, ..self }),
            // Another element of the same array.
            _ => Some(self),
        }
    }
}

/// A place in the tables of a class and of those that are based on it: the
/// class, the offset of the table, and the position in it.
pub type Family = (usize, i64, usize);

/// What the code shows about the objects of a program.
#[derive(Debug, Clone, Default)]
pub struct Flow {
    /// Calls that give an object to a function of its own table, whether its
    /// class is known or not.
    pub objects: BTreeSet<u64>,
    /// The symbols do not describe the methods, so that the structures of the
    /// objects come from the code.
    pub shown: bool,
    /// By function and by position, counted as in `Value::Param`.
    pub params: BTreeMap<(u64, u8), Lead>,
    /// What calls return, by the address of the call.
    pub results: BTreeMap<u64, Lead>,
    /// What functions return.
    pub returns: BTreeMap<u64, Lead>,
    /// Global variables that hold the address of an object.
    pub globals: BTreeMap<u64, Lead>,
    /// Virtual calls, by their address: the class of the object, the offset of
    /// the table, and the position in it.
    pub calls: BTreeMap<u64, Family>,
    /// Methods that no table has, known by their symbol.
    pub members: BTreeSet<u64>,
    /// Fields of each class that the code uses, by their offset.
    pub fields: BTreeMap<usize, BTreeMap<i64, CType>>,
}

/// What is known about one place that can lead to an object.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Guess {
    /// What is put there: the common base of all, or nothing when there is none.
    given: Option<Option<Lead>>,
    /// What its uses need: the class that has all the others as bases.
    needed: Option<Option<Lead>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    Param(u64, u8),
    Result(u64),
    /// What a function returns.
    Return(u64),
    Global(u64),
    Field(usize, i64),
}

type Known = BTreeMap<Place, Lead>;

struct Follower<'a> {
    program: &'a Program,
    classes: &'a Classes,
    /// Bases of each class, itself included.
    ancestors: HashMap<usize, BTreeSet<usize>>,
    descriptions: HashMap<u64, usize>,
    tables: BTreeMap<u64, (usize, usize)>,
    /// Functions that the families lead to.
    reached: BTreeMap<Family, Vec<u64>>,
    /// The parameters on the stack that functions read, for x86.
    read: HashMap<u64, u32>,
}

/// The position of the object among the parameters of a method.
pub fn own_position(program: &Program) -> u8 {
    u8::from(program.image.abi == Abi::X86 && program.image.format == Format::Elf)
}

/// What each function of the program does with addresses, when there is
/// something to follow.
pub fn traces(program: &Program) -> Vec<(u64, Trace)> {
    if program.library.names.is_empty() && program.classes.list.iter().all(|c| c.tables.is_empty()) && !super::structs::wanted(program) {
        return Vec::new();
    }
    let order: Vec<u64> = program.own_functions().map(|f| f.addr).collect();
    let traces = crate::decompile::spread(program, &order, |a| follow(program, &program.functions[&a]));
    order.into_iter().zip(traces).filter_map(|(a, t)| Some((a, t?))).collect()
}

/// Follows the objects of the whole program.
pub fn find(program: &Program, traces: &[(u64, Trace)]) -> Flow {
    let classes = &program.classes;
    if classes.list.iter().all(|c| c.tables.is_empty()) {
        return Flow::default();
    }
    let mut ancestors = HashMap::new();
    for c in 0..classes.list.len() {
        ancestors.insert(c, classes.ancestors(c).into_iter().chain([c]).collect());
    }
    let descriptions = classes.list.iter().enumerate().filter_map(|(i, c)| Some((c.described?, i))).collect();
    let read = traces.iter().filter(|_| program.image.abi == Abi::X86).map(|(a, t)| (*a, t.read)).collect();
    let f = Follower { program, classes, ancestors, descriptions, tables: classes.tables(), reached: families(classes), read };
    let (fixed, members, plain) = f.fixed(traces);
    let mut known = fixed.clone();
    // Each round takes what is known one call further.
    for _ in 0..8 {
        let mut guesses: BTreeMap<Place, Guess> = BTreeMap::new();
        for (addr, t) in traces {
            f.look(*addr, t, &known, &mut guesses);
        }
        let mut next = fixed.clone();
        for (place, g) in guesses.into_iter().filter(|g| !plain.contains(&g.0)) {
            if let Some(lead) = f.decide(g) {
                next.entry(place).or_insert(lead);
            }
        }
        if next == known {
            break;
        }
        known = next;
    }
    Flow { members, ..f.finish(traces, known) }
}

/// The functions behind each place of the tables.
pub fn families(classes: &Classes) -> BTreeMap<Family, Vec<u64>> {
    let mut out: BTreeMap<Family, Vec<u64>> = BTreeMap::new();
    for (c, class) in classes.list.iter().enumerate() {
        for t in &class.tables {
            for (i, s) in t.slots.iter().enumerate() {
                let (root, offset) = classes.origin(c, t.offset, i);
                let list = out.entry((root, offset, i)).or_default();
                if let Slot::Code(a) = s {
                    if list.len() < MOST_REACHED && !list.contains(a) {
                        list.push(*a);
                    }
                }
            }
        }
    }
    out
}

impl Follower<'_> {
    /// What methods receive, which nothing changes. Then the methods that no
    /// table has, and the parameters that are numbers.
    fn fixed(&self, traces: &[(u64, Trace)]) -> (Known, BTreeSet<u64>, BTreeSet<Place>) {
        let own = own_position(self.program);
        let mut out = Known::new();
        let mut members = BTreeSet::new();
        let mut plain = BTreeSet::new();
        for (addr, m) in &self.classes.methods {
            if m.kind == Kind::Step {
                continue;
            }
            let has = |t: &&super::Table| t.slots.contains(&Slot::Code(*addr));
            let offset = self.classes.list[m.class].tables.iter().find(has).map_or(0, |t| t.offset);
            out.insert(Place::Param(*addr, own), Lead { depth: 1, class: m.class, offset });
        }
        let mut names: HashMap<&str, usize> = self.classes.list.iter().enumerate().rev().map(|(i, c)| (c.name.as_str(), i)).collect();
        // Some symbols do not tell where the class of a parameter is.
        for (i, c) in self.classes.list.iter().enumerate().filter(|_| !self.classes.words.is_empty()) {
            names.entry(c.name.rsplit('.').next().unwrap_or_default()).or_insert(i);
        }
        for w in self.program.functions.values().flat_map(|f| f.ways.values().flatten()) {
            let class = w.catch.what.as_deref().and_then(|w| names.get(w.trim_end_matches(['*', ' ']).trim_end_matches(" const")));
            out.extend(class.map(|c| (Place::Result(w.start), Lead::to(*c))));
        }
        for (addr, t) in traces {
            let Some(d) = self.program.typed_name(*addr).and_then(|n| self.program.pack.declared_types(n)) else { continue };
            let class = d.class.as_deref().and_then(|c| names.get(c)).copied();
            // Methods that do not use an object do not receive one.
            let used = |t: &Trace| {
                t.events.iter().any(|e| match e {
                    Event::Access { place: Value::Param(n, _), .. } => *n == own,
                    Event::Given { args, .. } => args.iter().any(|a| matches!(a, Some(Value::Param(n, _)) if *n == own)),
                    _ => false,
                })
            };
            if let Some(class) = class.filter(|_| used(t)) {
                out.entry(Place::Param(*addr, own)).or_insert(Lead::to(class));
                members.insert(*addr);
            }
            // Large results and floating point numbers change the positions.
            let first = if d.class.is_some() { own + 1 } else { own };
            if d.class.is_some() && class.is_none() || self.program.image.abi == Abi::X86 && first == 0 {
                continue;
            }
            for (i, p) in d.params.iter().enumerate() {
                let name = p.trim_end_matches(['*', '&', ' ']);
                let depth = p[name.len()..].matches(['*', '&']).count() as u8;
                if depth == 0 && !is_whole(name) {
                    break;
                }
                // A type that is not a class can take several registers.
                if !self.classes.words.is_empty() && !matches!(name, "char" | "void") && !is_whole(name) && !names.contains_key(name) {
                    break;
                }
                if depth == 0 {
                    plain.insert(Place::Param(*addr, first + i as u8));
                }
                if let Some(class) = names.get(name.trim_end_matches(" const")).filter(|_| (1..4).contains(&depth)) {
                    out.entry(Place::Param(*addr, first + i as u8)).or_insert(Lead { depth, ..Lead::to(*class) });
                }
            }
        }
        // The objects of a library are not of a class of the program, even when
        // their first part leads to one.
        plain.extend(self.program.library.params.keys().map(|(addr, n)| Place::Param(*addr, *n)));
        (out, members, plain)
    }

    /// The class whose table a call receives as its object, when constructors
    /// work so.
    fn asked_for(&self, args: &[Option<Value>]) -> Option<usize> {
        let Some(Some(Value::Address(a))) = args.get(usize::from(own_position(self.program))) else { return None };
        self.tables.get(a).filter(|_| !self.classes.words.is_empty()).map(|t| t.0)
    }

    /// Where a value leads, from what is known.
    fn lead(&self, addr: u64, t: &Trace, known: &Known, v: Value) -> Option<Lead> {
        let (place, by) = match v {
            Value::Param(n, by) => (Place::Param(addr, n), by),
            Value::Returned(at, by) => (Place::Result(at), by),
            Value::Made(n, by) => match t.sources[n] {
                Source::Memory(place) => return self.read(addr, t, known, place)?.moved(by),
                Source::Beyond(place) => return self.lead(addr, t, known, place).filter(|l| l.depth > 1),
                Source::Shared(object) => return self.shared(self.lead(addr, t, known, object)?)?.moved(by),
            },
            Value::Address(_) | Value::Stack(_) => return None,
        };
        known.get(&place)?.moved(by)
    }

    /// The only base that an object shares.
    fn shared(&self, object: Lead) -> Option<Lead> {
        let all = self.ancestors[&object.class].iter().flat_map(|c| &self.classes.list[*c].bases).filter(|b| b.shared).map(|b| b.class);
        let all: BTreeSet<usize> = all.collect();
        let only = all.first().filter(|_| all.len() == 1 && object.depth == 1 && object.offset == 0)?;
        Some(Lead::to(*only))
    }

    /// Where what is in memory leads.
    fn read(&self, addr: u64, t: &Trace, known: &Known, place: Value) -> Option<Lead> {
        if let Value::Address(a) = place {
            return known.get(&Place::Global(a)).copied();
        }
        let from = self.lead(addr, t, known, place)?;
        match from.depth {
            0 | 1 => self.field(known, from.class, from.offset, 0),
            depth => Some(Lead { depth: depth - 1, offset: 0, ..from }),
        }
    }

    /// Where a field leads, in a class or in one of its bases.
    fn field(&self, known: &Known, class: usize, offset: i64, level: usize) -> Option<Lead> {
        if let Some(found) = known.get(&Place::Field(class, offset)) {
            return Some(*found);
        }
        if level > 20 {
            return None;
        }
        let bases = self.classes.list[class].bases.iter().filter_map(|b| Some((b.class, offset - b.offset?)));
        bases.filter(|b| b.1 >= 0).find_map(|(base, at)| self.field(known, base, at, level + 1))
    }

    /// The place that a value comes from, and the distance added to it.
    fn origin(&self, addr: u64, t: &Trace, known: &Known, v: Value) -> Option<(Place, i64)> {
        Some(match v {
            Value::Param(n, by) => (Place::Param(addr, n), by),
            Value::Returned(at, by) => (Place::Result(at), by),
            Value::Made(n, by) => match t.sources[n] {
                Source::Memory(Value::Address(a)) => (Place::Global(a), by),
                Source::Memory(place) => {
                    let from = self.lead(addr, t, known, place).filter(|l| l.depth == 1 && (0..LARGEST).contains(&l.offset))?;
                    (Place::Field(from.class, from.offset), by)
                }
                Source::Beyond(_) | Source::Shared(_) => return None,
            },
            _ => return None,
        })
    }

    fn based_on(&self, class: usize, base: usize) -> bool {
        self.ancestors[&class].contains(&base)
    }

    fn common(&self, a: Lead, b: Lead) -> Option<Lead> {
        let class = self.classes.common(a.class, b.class).filter(|_| a.depth == b.depth && a.offset == b.offset)?;
        Some(Lead { class, ..a })
    }

    /// The part of an object that starts at an address is an object of a base.
    fn settled(&self, lead: Lead) -> Lead {
        let mut at = (lead.class, lead.offset);
        for _ in 0..20 {
            if lead.depth != 1 || at.1 == 0 {
                return Lead { class: at.0, offset: at.1, ..lead };
            }
            // Without a table of its own, a base says less than its object.
            let next = self.classes.parent(at.0, at.1, 0).filter(|n| !self.classes.list[n.0].tables.is_empty());
            let Some(next) = next else { break };
            at = next;
        }
        lead
    }

    /// Whether a function has a parameter at this position. On x86, the stack
    /// also has what remains of other calls there.
    fn takes(&self, addr: u64, position: u8) -> bool {
        position == 0 || self.read.get(&addr).is_none_or(|read| read & 1 << position != 0)
    }

    fn give(&self, out: &mut BTreeMap<Place, Guess>, place: Place, lead: Lead) {
        let lead = self.settled(lead);
        let g = out.entry(place).or_default();
        g.given = Some(match g.given {
            None => Some(lead),
            Some(old) => old.and_then(|old| self.common(old, lead)),
        });
    }

    /// `by` is the distance between the place itself and what leads there.
    fn need(&self, out: &mut BTreeMap<Place, Guess>, place: Place, by: i64, lead: Lead) {
        if lead.depth != 1 || lead.offset != by {
            return;
        }
        let lead = Lead { offset: 0, ..lead };
        let g = out.entry(place).or_default();
        g.needed = Some(match g.needed {
            None => Some(lead),
            Some(None) => None,
            Some(Some(old)) if self.based_on(old.class, lead.class) => Some(old),
            Some(Some(old)) if self.based_on(lead.class, old.class) => Some(lead),
            _ => None,
        });
    }

    fn decide(&self, g: Guess) -> Option<Lead> {
        match (g.given, g.needed.flatten()) {
            (Some(Some(given)), Some(needed)) if given.depth == 1 && given.offset == 0 && self.based_on(needed.class, given.class) => Some(needed),
            (Some(given), _) => given,
            (None, needed) => needed,
        }
    }

    /// Notes what a function shows about the places that lead to objects.
    fn look(&self, addr: u64, t: &Trace, known: &Known, out: &mut BTreeMap<Place, Guess>) {
        let lead = |v: Value| self.lead(addr, t, known, v);
        let need = |out: &mut BTreeMap<Place, Guess>, v: Value, wanted: Lead| {
            if let Some((place, by)) = self.origin(addr, t, known, v) {
                self.need(out, place, by, wanted);
            }
        };
        let mut call = (0, Target::Unknown);
        for e in &t.events {
            match e {
                Event::Stored { object, address } => {
                    if let Some((class, table)) = self.tables.get(address) {
                        let offset = self.classes.list[*class].tables[*table].offset;
                        need(out, *object, Lead { depth: 1, class: *class, offset });
                    }
                }
                Event::Written { place, value } => {
                    let Some(value) = lead(*value) else { continue };
                    if let Value::Address(a) = place {
                        self.give(out, Place::Global(*a), value);
                    } else if let Some(object) = lead(*place).filter(|l| l.depth == 1 && (0..LARGEST).contains(&l.offset)) {
                        self.give(out, Place::Field(object.class, object.offset), value);
                    }
                }
                Event::Return(Some(v)) => {
                    if let Some(l) = lead(*v) {
                        self.give(out, Place::Return(addr), l);
                    }
                }
                Event::Call { at, target, .. } => {
                    call = (*at, target.clone());
                    if let Target::Code(to) = target {
                        if let Some(l) = known.get(&Place::Return(*to)) {
                            self.give(out, Place::Result(*at), *l);
                        }
                    }
                }
                Event::Given { args, through } => {
                    // A table in place of the object: the function makes one.
                    if let Some(class) = self.asked_for(args) {
                        // Its result can be of a class based on the one that it declares.
                        out.insert(Place::Result(call.0), Guess { given: Some(Some(Lead::to(class))), needed: None });
                    }
                    let targets = match &call.1 {
                        Target::Code(a) => vec![*a],
                        Target::Import(name) => {
                            if let Some(class) = self.asked(name, args) {
                                self.give(out, Place::Result(call.0), Lead::to(class));
                            }
                            continue;
                        }
                        Target::Unknown => {
                            let family = through.and_then(|p| self.called(addr, t, known, p));
                            let list = family.and_then(|(c, offset, i)| {
                                let (root, at) = self.classes.origin(c, offset, i);
                                self.reached.get(&(root, at, i))
                            });
                            list.cloned().unwrap_or_default()
                        }
                    };
                    for (n, v) in args.iter().enumerate().filter_map(|(n, v)| Some((n as u8, (*v)?))) {
                        let given = lead(v);
                        for to in targets.iter().filter(|to| self.takes(**to, n)) {
                            let place = Place::Param(*to, n);
                            if let Some(l) = given {
                                self.give(out, place, l);
                            }
                            // Any of the functions of a virtual call can need more.
                            if let Some(wanted) = known.get(&place).filter(|_| targets.len() == 1) {
                                need(out, v, *wanted);
                            }
                        }
                    }
                }
                Event::Lent { position, value } => {
                    let Target::Code(to) = &call.1 else { continue };
                    if !self.takes(*to, *position) {
                        continue;
                    }
                    if let Some(l) = lead(*value).filter(|l| l.depth < 4) {
                        let l = self.settled(l);
                        if l.offset == 0 {
                            self.give(out, Place::Param(*to, *position), Lead { depth: l.depth + 1, ..l });
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// The class that a function of the runtime was asked for.
    fn asked(&self, name: &str, args: &[Option<Value>]) -> Option<usize> {
        let first = usize::from(self.program.image.abi == Abi::X86);
        match args.get(first + self.program.pack.class_asked(name)?)? {
            Some(Value::Address(a)) => self.descriptions.get(a).copied(),
            _ => None,
        }
    }

    /// The method that is at a place read from the table of an object.
    fn called(&self, addr: u64, t: &Trace, known: &Known, place: Value) -> Option<Family> {
        let (object, position) = self.through(addr, t, known, place)?;
        self.method_at(object.class, object.offset, position, 0)
    }

    /// The object of a virtual call, and the position in its table.
    fn through(&self, addr: u64, t: &Trace, known: &Known, place: Value) -> Option<(Lead, usize)> {
        let Value::Made(n, by) = place else { return None };
        let Source::Memory(object) = t.sources[n] else { return None };
        let object = self.lead(addr, t, known, object).filter(|l| l.depth == 1)?;
        let word = i64::from(self.program.image.abi.word());
        let position = usize::try_from(by / word).ok().filter(|_| by % word == 0)?;
        Some((object, position))
    }

    /// The nearest class whose table has a position, from a class to its bases.
    fn method_at(&self, class: usize, offset: i64, position: usize, level: usize) -> Option<Family> {
        if level > 20 {
            return None;
        }
        let c = &self.classes.list[class];
        if c.tables.iter().any(|t| t.offset == offset && position < t.slots.len()) {
            return Some((class, offset, position));
        }
        let bases = c.bases.iter().filter_map(|b| Some((b.class, offset - b.offset?)));
        bases.filter(|b| b.1 >= 0).find_map(|(base, at)| self.method_at(base, at, position, level + 1))
    }

    fn finish(&self, traces: &[(u64, Trace)], known: Known) -> Flow {
        let mut out = Flow::default();
        let mut uses: BTreeMap<(usize, i64), Uses> = BTreeMap::new();
        // Several ways can lead to a call, with objects of different classes.
        let mut calls: BTreeMap<u64, Option<(Lead, usize)>> = BTreeMap::new();
        for (addr, t) in traces {
            let mut at = 0;
            let mut import = None;
            for e in &t.events {
                match e {
                    Event::Call { at: a, target, .. } => {
                        at = *a;
                        import = if let Target::Import(name) = target { self.program.pack.prototype(name, &self.program.image) } else { None };
                    }
                    Event::Given { args, through: Some(place) } => {
                        if is_virtual(t, args, *place) {
                            out.objects.insert(at);
                        }
                        if let Some((object, position)) = self.through(*addr, t, &known, *place) {
                            let both = |old: Option<(Lead, usize)>| old.filter(|o| o.1 == position).and_then(|o| Some((self.common(o.0, object)?, position)));
                            let new = calls.get(&at).map_or(Some((object, position)), |old| both(*old));
                            calls.insert(at, new);
                        } else if let Some(l) = self.lead(*addr, t, &known, *place).filter(|l| l.depth == 1) {
                            uses.entry((l.class, l.offset)).or_default().called = true;
                        }
                    }
                    Event::Given { args, .. } => {
                        let Some(p) = &import else { continue };
                        let first = usize::from(self.program.image.abi == Abi::X86);
                        for (v, wanted) in args.iter().skip(first).zip(&p.params) {
                            if let Some(field) = v.and_then(|v| self.field_of(*addr, t, &known, v, 0)).filter(|_| wanted.is_pointer()) {
                                uses.entry(field).or_default().declared.get_or_insert_with(|| wanted.clone());
                            }
                        }
                    }
                    Event::Written { place, value: Value::Address(a) } if crate::decompile::string_at(&self.program.image, *a).is_some() => {
                        if let Some(l) = self.lead(*addr, t, &known, *place).filter(|l| l.depth == 1) {
                            uses.entry((l.class, l.offset)).or_default().text = true;
                        }
                    }
                    Event::Access { place, size, float } => {
                        if let Some(l) = self.lead(*addr, t, &known, *place).filter(|l| l.depth == 1) {
                            *uses.entry((l.class, l.offset)).or_default().sizes.entry((*size, *float)).or_default() += 1;
                        }
                        // What a field leads to.
                        if let Value::Made(n, by) = place {
                            if let Some(field) = self.field_of(*addr, t, &known, Value::Made(*n, 0), 0) {
                                let u = uses.entry(field).or_default();
                                u.beyond |= *by != 0;
                                u.elements.insert((*size, *float));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        for (at, (object, position)) in calls.into_iter().filter_map(|(at, c)| Some((at, c?))) {
            out.calls.extend(self.method_at(object.class, object.offset, position, 0).map(|family| (at, family)));
        }
        let mut own: BTreeMap<usize, BTreeMap<i64, (CType, usize)>> = BTreeMap::new();
        let word = self.program.image.abi.word();
        for ((class, offset), u) in uses.iter().filter(|u| (0..LARGEST).contains(&u.0 .1)) {
            let held = self.field(&known, *class, *offset, 0);
            if let Some(found) = u.field(word, held.map(|l| self.type_to(l))) {
                own.entry(*class).or_default().insert(*offset, found);
            }
        }
        for class in 0..self.classes.list.len() {
            let mut all = BTreeMap::new();
            self.collect(class, 0, &own, &mut all, 0);
            if !all.is_empty() || !self.classes.list[class].tables.is_empty() {
                out.fields.insert(class, apart(all, word));
            }
        }
        for (place, lead) in known {
            // Another part of an object has no type of its own.
            if lead.depth == 1 && lead.offset != 0 {
                continue;
            }
            match place {
                Place::Param(f, n) => drop(out.params.insert((f, n), lead)),
                Place::Result(at) => drop(out.results.insert(at, lead)),
                Place::Global(a) => drop(out.globals.insert(a, lead)),
                Place::Return(f) => drop(out.returns.insert(f, lead)),
                Place::Field(..) => {}
            }
        }
        out
    }

    /// The field that a value was read from, before anything was added to it.
    fn field_of(&self, addr: u64, t: &Trace, known: &Known, v: Value, level: usize) -> Option<(usize, i64)> {
        let Value::Made(n, 0) = v else { return None };
        match t.sources[n] {
            Source::Memory(place) => self.lead(addr, t, known, place).filter(|l| l.depth == 1).map(|l| (l.class, l.offset)),
            Source::Beyond(place) if level < 8 => self.field_of(addr, t, known, place, level + 1),
            Source::Beyond(_) | Source::Shared(_) => None,
        }
    }

    /// The type of what leads to an object. Another part of it has none.
    fn type_to(&self, l: Lead) -> CType {
        if l.depth == 1 && l.offset != 0 {
            return CType::Void.pointer();
        }
        self.classes.lead_type(&l)
    }

    /// The fields of a class, after those of its bases.
    fn collect(&self, class: usize, start: i64, own: &BTreeMap<usize, BTreeMap<i64, (CType, usize)>>, out: &mut BTreeMap<i64, (CType, usize)>, level: usize) {
        if level > 20 {
            return;
        }
        for b in &self.classes.list[class].bases {
            // The place of a shared base is only known for this class itself.
            if let Some(offset) = b.offset.filter(|_| !b.shared || level == 0) {
                self.collect(b.class, start + offset, own, out, level + 1);
            }
        }
        for (offset, (t, count)) in own.get(&class).into_iter().flatten() {
            let new = (t.clone(), *count);
            match out.get_mut(&(start + offset)) {
                // The base knows better, unless it only saw a number.
                Some(old) if t.is_pointer() && !old.0.is_pointer() && t.size(8) == old.0.size(8) => *old = new,
                Some(_) => {}
                None => drop(out.insert(start + offset, new)),
            }
        }
    }
}

/// How the code uses a field.
#[derive(Default)]
pub(super) struct Uses {
    pub sizes: BTreeMap<(u8, bool), usize>,
    /// What is read where the field leads.
    pub elements: BTreeSet<(u8, bool)>,
    /// Read at some distance from there.
    pub beyond: bool,
    /// The type that a function of a library wants.
    pub declared: Option<CType>,
    /// Has the address of a function.
    pub called: bool,
    /// Has the address of a text.
    pub text: bool,
}

impl Uses {
    /// The type that these uses show, and how many there are.
    pub fn field(&self, word: u8, held: Option<CType>) -> Option<(CType, usize)> {
        let sizes = self.sizes.iter().filter(|s| matches!(s.0 .0, 1 | 2 | 4 | 8));
        let size = sizes.max_by_key(|s| *s.1)?.0 .0;
        let of = |float: bool| self.sizes.get(&(size, float)).copied().unwrap_or(0);
        // Floating point numbers are also moved like others.
        let (float, count) = (of(true) > 0, of(true) + of(false));
        let number = if float { CType::Float(size) } else if size == 1 { CType::Int(1, false) } else { CType::Int(size, true) };
        if size != word || float {
            return Some((number, count));
        }
        let element = match (self.elements.len(), self.elements.first()) {
            (0, _) => None,
            (1, Some(&(1, false))) => Some(CType::Int(1, false)),
            (1, Some(&(size, float))) if matches!(size, 2 | 4 | 8) && !self.beyond => Some(if float { CType::Float(size) } else { CType::Int(size, true) }),
            _ => Some(CType::Int(1, false)),
        };
        let called = self.called.then_some(CType::Function);
        let text = self.text.then(|| CType::Char.pointer());
        let t = held.or(called).or(text).or(self.declared.clone()).or(element.map(CType::pointer)).unwrap_or(number);
        Some((t, count))
    }
}

/// Leaves out the fields that share memory with others that are used more.
pub(super) fn apart(all: BTreeMap<i64, (CType, usize)>, word: u8) -> BTreeMap<i64, CType> {
    let mut out: Vec<(i64, CType, usize)> = Vec::new();
    for (offset, (t, count)) in all {
        let covers = out.last().is_some_and(|l| l.0 + i64::from(l.1.size(word)) > offset);
        if covers {
            if out.last().is_some_and(|l| l.2 >= count) {
                continue;
            }
            out.pop();
        }
        out.push((offset, t, count));
    }
    out.into_iter().map(|(offset, t, _)| (offset, t)).collect()
}

/// Whether a value of a type takes the place of one number, by its name.
fn is_whole(name: &str) -> bool {
    let name = name.trim_end_matches(" const");
    matches!(name, "bool" | "char" | "short" | "int" | "long" | "wchar_t" | "signed char" | "long long" | "__int64" | "char8_t" | "char16_t" | "char32_t") || name.starts_with("unsigned ")
}

/// Whether a call reads the address of the function in the table of its first
/// argument.
fn is_virtual(t: &Trace, args: &[Option<Value>], place: Value) -> bool {
    let Value::Made(table, _) = place else { return false };
    let object = args.first().copied().flatten();
    matches!(t.sources.get(table), Some(Source::Memory(o)) if Some(*o) == object)
}
