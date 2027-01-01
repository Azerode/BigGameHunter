//! The structures of programs that do not describe them. The fields that each
//! function uses say a little about what its addresses lead to. Put together
//! along the calls, they give whole structures.

use super::flow::{apart, Uses, LARGEST};
use super::trace::{Event, Source, Target, Trace, Value};
use crate::ctype::CType;
use crate::image::Abi;
use crate::model::Program;
use crate::symbols::{Field, Record};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Calls to follow, from one function to the next.
const ROUNDS: usize = 8;

/// How sure it is that two uses are not those of the same field, out of 100, when
/// they only have different sizes.
const PART: usize = 10;

/// What two uses of a whole structure can add up to and still be the same.
const SPARE: usize = 30;

/// Addresses to read one after the other to reach a structure.
const LONGEST: usize = 100;

/// Different structures that one place can receive, among those looked at.
const MOST_GIVEN: usize = 500;

/// Structures inside others to look at, one after the other.
const DEEPEST: usize = 6;

/// What the code shows about structures that nothing describes.
#[derive(Debug, Clone, Default)]
pub struct Structs {
    /// By function and by position, counted as in `Value::Param`.
    pub params: BTreeMap<(u64, u8), CType>,
    /// What calls return, by the address of the call.
    pub results: BTreeMap<u64, CType>,
    /// What functions return.
    pub returns: BTreeMap<u64, CType>,
    /// Variables of the program that lead to a structure.
    pub globals: BTreeMap<u64, CType>,
    /// Where the field of a structure leads in one function, when it depends on the
    /// function: by its address, the name of the structure and the distance.
    pub loads: BTreeMap<(u64, String, i64), CType>,
    /// Variables of the program that are a structure.
    pub objects: BTreeMap<u64, CType>,
    /// Structures on the stack of each function, by their place.
    pub locals: BTreeMap<u64, BTreeMap<i64, String>>,
    pub records: BTreeMap<String, Record>,
}

/// The places whose value can lead to a structure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Place {
    Param(u64, u8),
    Result(u64),
    Return(u64),
    Global(u64),
    /// A variable on the stack of a function, by its place there.
    Local(u64, i64),
    /// A variable of the program.
    Object(u64),
}

/// How a field is used.
#[derive(Debug, Clone, Default)]
struct Use {
    sizes: BTreeMap<(u8, bool), usize>,
    /// Where it leads, by node. Several when it can lead to different things.
    to: Vec<usize>,
    /// Has the address of a function.
    called: bool,
    /// The type that a function of a library wants, or that of a text.
    declared: Option<CType>,
}

/// What an address leads to, for one place or for several.
#[derive(Debug, Clone, Default)]
struct Node {
    parent: usize,
    fields: BTreeMap<i64, Use>,
    /// Elements after a place, at a distance that the code computes.
    beyond: BTreeMap<i64, usize>,
    /// Structures inside this one, where a function receives their address.
    inside: BTreeMap<i64, usize>,
    /// The type of the address, when something else tells it.
    known: Option<CType>,
    /// A library gives or wants an address here.
    address: bool,
    /// The distance between the elements of an array.
    step: Option<i64>,
}

struct Finder<'a> {
    program: &'a Program,
    nodes: Vec<Node>,
    places: HashMap<Place, usize>,
    /// The fields that each function reads: the function, the structure, the
    /// distance, and where this leads.
    reads: Vec<(u64, usize, i64, usize)>,
    /// How far loops go each time, from which place, by function.
    steps: HashMap<(u64, Value), (i64, i64)>,
}

/// The object that a value leads to, without the distance from its start.
fn start(v: Value) -> Value {
    at_offset(v, 0)
}

fn offset(v: Value) -> i64 {
    match v {
        Value::Param(_, by) | Value::Returned(_, by) | Value::Made(_, by) => by,
        Value::Stack(_) | Value::Address(_) => 0,
    }
}

fn at_offset(v: Value, by: i64) -> Value {
    match v {
        Value::Param(n, _) => Value::Param(n, by),
        Value::Returned(at, _) => Value::Returned(at, by),
        Value::Made(n, _) => Value::Made(n, by),
        v => v,
    }
}

impl Finder<'_> {
    fn add(&mut self) -> usize {
        self.nodes.push(Node { parent: self.nodes.len(), ..Node::default() });
        self.nodes.len() - 1
    }

    fn root(&self, mut n: usize) -> usize {
        while self.nodes[n].parent != n {
            n = self.nodes[n].parent;
        }
        n
    }

    fn at(&mut self, place: Place) -> usize {
        if let Some(n) = self.places.get(&place) {
            return self.root(*n);
        }
        let n = self.add();
        self.places.insert(place, n);
        n
    }

    /// The object that a value leads to, and the distance from its start.
    fn node(&mut self, f: u64, t: &Trace, v: Value) -> Option<(usize, i64)> {
        self.reach(f, t, v, 0)
    }

    fn reach(&mut self, f: u64, t: &Trace, v: Value, depth: usize) -> Option<(usize, i64)> {
        if depth > LONGEST {
            return None;
        }
        // All the elements of an array have the same fields.
        let v = self.steps.get(&(f, start(v))).map_or(v, |(first, by)| {
            let at = offset(v);
            if at < *first { v } else { at_offset(v, first + at.saturating_sub(*first) % by) }
        });
        Some(match v {
            Value::Param(n, by) => (self.at(Place::Param(f, n)), by),
            Value::Returned(at, by) => (self.at(Place::Result(at)), by),
            Value::Made(n, by) => match t.sources[n] {
                Source::Memory(Value::Address(a)) => (self.at(Place::Global(a)), by),
                Source::Memory(place) => {
                    let (from, at) = self.reach(f, t, place, depth + 1)?;
                    (self.held(from, at)?, by)
                }
                Source::Beyond(base) => {
                    let (from, at) = self.reach(f, t, base, depth + 1)?;
                    if let Some(n) = self.nodes[from].beyond.get(&at) {
                        return Some((self.root(*n), by));
                    }
                    let n = self.add();
                    self.nodes[from].beyond.insert(at, n);
                    (n, by)
                }
                Source::Shared(_) => return None,
            },
            Value::Address(_) | Value::Stack(_) => return None,
        })
    }

    /// Where the field of a node leads.
    fn held(&mut self, node: usize, at: i64) -> Option<usize> {
        if !(0..LARGEST).contains(&at) {
            return None;
        }
        if let Some(n) = self.nodes[node].fields.get(&at).and_then(|u| u.to.first()) {
            return Some(self.root(*n));
        }
        let n = self.add();
        self.nodes[node].fields.entry(at).or_default().to.push(n);
        Some(n)
    }

    /// Whether the code uses this as a structure, and not as an array or a text.
    fn is_struct(&self, node: usize) -> bool {
        let n = &self.nodes[node];
        if n.known.is_some() {
            return false;
        }
        let sizes: BTreeSet<u8> = n.fields.values().flat_map(|u| u.sizes.keys().map(|s| s.0)).collect();
        let leads = n.fields.iter().any(|(at, u)| *at > 0 && self.leads(u));
        let bytes = |b: usize| self.nodes[self.root(b)].fields.get(&0).is_some_and(|u| u.sizes.keys().any(|s| s.0 == 1));
        let many = n.beyond.iter().any(|(at, b)| *at <= 0 && bytes(*b));
        let array = !n.beyond.is_empty() && sizes.len() == 1 || many && !leads;
        n.fields.keys().any(|at| *at > 0) && sizes.iter().any(|s| *s > 1) && !array && self.is_mixed(node)
    }

    /// Whether a field leads somewhere.
    fn leads(&self, u: &Use) -> bool {
        u.called || u.to.iter().map(|n| &self.nodes[self.root(*n)]).any(|n| !n.beyond.is_empty() || n.fields.values().any(|u| !u.sizes.is_empty()))
    }

    /// Whether its fields are not all of one size, as in an array.
    fn is_mixed(&self, node: usize) -> bool {
        let n = &self.nodes[node];
        let sizes: BTreeSet<_> = n.fields.values().flat_map(|u| u.sizes.keys()).collect();
        sizes.len() > 1 || n.fields.values().any(|u| self.leads(u))
    }

    /// How sure it is that two uses are not those of the same field, out of 100.
    /// Compilers read only a part of a field, or two fields at once.
    fn differ(&self, a: &Use, b: &Use) -> usize {
        let word = self.program.image.abi.word();
        let has = |u: &Use, word: u8| u.sizes.keys().any(|s| s.0 == word && !s.1);
        if a.sizes.is_empty() || b.sizes.is_empty() {
            return 0;
        }
        let number = |a: &Use, b: &Use| self.leads(a) && !has(b, word) && b.sizes.keys().all(|s| s.0 < word || s.1);
        if number(a, b) || number(b, a) {
            return 100;
        }
        if a.sizes.keys().any(|s| b.sizes.contains_key(s)) { 0 } else { PART }
    }

    /// Whether two nodes can be the same structure.
    fn agree(&self, a: usize, b: usize) -> bool {
        let (a, b) = (&self.nodes[a], &self.nodes[b]);
        if a.known.is_some() || b.known.is_some() {
            return a.known == b.known;
        }
        let both: Vec<usize> = a.fields.iter().filter_map(|(at, x)| Some(self.differ(x, b.fields.get(at)?))).collect();
        let wrong = both.iter().sum::<usize>() + self.across(a, b) + self.across(b, a);
        wrong <= both.len() * PART + SPARE
    }

    /// Fields of the first one that start inside another of the second.
    fn across(&self, a: &Node, b: &Node) -> usize {
        let inside = |at: i64| {
            let around = b.fields.range(at - 7..at).filter(|(start, u)| u.sizes.keys().filter(|s| s.0 <= 8).any(|s| *start + i64::from(s.0) > at));
            let around = around.filter(|(start, u)| self.leads(u) || !u.sizes.keys().any(|s| *start + i64::from(s.0) <= at));
            around.map(|(_, u)| if self.leads(u) { 100 } else { PART }).max().unwrap_or(0)
        };
        a.fields.iter().filter(|(at, u)| !u.sizes.is_empty() && !b.fields.contains_key(at)).map(|(at, _)| inside(*at)).sum()
    }

    fn merge(&mut self, a: usize, b: usize, depth: usize) {
        let (a, b) = (self.root(a), self.root(b));
        if a == b {
            return;
        }
        let (a, b) = (a.min(b), a.max(b));
        let from = std::mem::take(&mut self.nodes[b]);
        self.nodes[b].parent = a;
        self.nodes[a].step = [self.nodes[a].step, from.step].into_iter().flatten().min();
        self.nodes[a].address |= from.address;
        if self.nodes[a].known.is_none() {
            self.nodes[a].known = from.known;
        }
        // What they lead to can put this one in another.
        for (at, u) in from.fields {
            let a = self.root(a);
            let old = self.nodes[a].fields.entry(at).or_default();
            old.called |= u.called;
            old.declared = old.declared.take().or(u.declared);
            for (k, n) in u.sizes {
                *old.sizes.entry(k).or_default() += n;
            }
            for to in u.to {
                self.lead(a, at, to, depth);
            }
        }
        for (at, n) in from.inside {
            self.place(a, at, n, depth);
        }
        for (at, n) in from.beyond {
            let a = self.root(a);
            match self.nodes[a].beyond.get(&at).copied() {
                Some(old) if depth < DEEPEST && self.agree(self.root(old), self.root(n)) => self.merge(old, n, depth + 1),
                Some(_) => {}
                None => drop(self.nodes[a].beyond.insert(at, n)),
            }
        }
    }

    /// Notes that a structure is inside another one.
    fn place(&mut self, node: usize, at: i64, inner: usize, depth: usize) {
        let (node, inner) = (self.root(node), self.root(inner));
        match self.nodes[node].inside.get(&at).map(|n| self.root(*n)) {
            Some(old) if old == inner => {}
            Some(old) if depth < DEEPEST && self.agree(old, inner) => self.merge(old, inner, depth + 1),
            Some(_) => {}
            None => drop(self.nodes[node].inside.insert(at, inner)),
        }
    }

    /// Notes where a field leads.
    fn lead(&mut self, node: usize, at: i64, to: usize, depth: usize) {
        let to = self.root(to);
        let node = self.root(node);
        let old = self.nodes[node].fields.entry(at).or_default().to.clone();
        for n in old {
            let n = self.root(n);
            if n == to {
                return;
            }
            if depth < DEEPEST && self.agree(n, to) {
                return self.merge(n, to, depth + 1);
            }
        }
        let node = self.root(node);
        self.nodes[node].fields.entry(at).or_default().to.push(to);
    }

    /// What a function does with the memory.
    fn look(&mut self, f: u64, t: &Trace) {
        for e in &t.events {
            if let Event::Step { from, by } = e {
                let old = self.steps.entry((f, start(*from))).or_insert((offset(*from), *by));
                // Several loops: the smallest step is that of one element.
                if *by < old.1 {
                    *old = (offset(*from), *by);
                }
            }
        }
        for e in &t.events {
            if let Event::Step { from, by } = e {
                if let Some((n, 0)) = self.node(f, t, *from) {
                    let step = &mut self.nodes[n].step;
                    *step = Some(step.map_or(*by, |s| s.min(*by)));
                }
            }
        }
        for s in &t.sources {
            let Source::Memory(place @ (Value::Param(..) | Value::Returned(..) | Value::Made(..))) = s else { continue };
            if let Some((from, at)) = self.node(f, t, *place) {
                if let Some(to) = self.held(from, at) {
                    self.reads.push((f, from, at, to));
                }
            }
        }
        for e in &t.events {
            match e {
                Event::Access { place, size, float } => {
                    if let Some((n, at)) = self.node(f, t, *place) {
                        if (0..LARGEST).contains(&at) {
                            *self.nodes[n].fields.entry(at).or_default().sizes.entry((*size, *float)).or_default() += 1;
                        }
                    }
                }
                // The address of a function or of a text.
                Event::Written { place, value: Value::Address(a) } => {
                    let code = self.program.functions.contains_key(a);
                    let text = !code && crate::decompile::string_at(&self.program.image, *a).is_some();
                    if let Some((n, at)) = self.node(f, t, *place).filter(|p| (code || text) && (0..LARGEST).contains(&p.1)) {
                        let u = self.nodes[n].fields.entry(at).or_default();
                        u.called |= code;
                        if text {
                            u.declared.get_or_insert(CType::Char.pointer());
                        }
                    }
                }
                Event::Given { through: Some(place), .. } => {
                    if let Some((n, at)) = self.node(f, t, *place).filter(|p| (0..LARGEST).contains(&p.1)) {
                        self.nodes[n].fields.entry(at).or_default().called = true;
                    }
                }
                _ => {}
            }
        }
    }

    /// Gives a type to what is known.
    fn finish(&self) -> Structs {
        let mut out = Structs::default();
        // Numbers follow the order of the program.
        let mut places: Vec<(Place, usize)> = self.places.iter().map(|(p, n)| (*p, self.root(*n))).collect();
        places.sort();
        let mut names: BTreeMap<usize, String> = BTreeMap::new();
        let mut queue: Vec<usize> = places.iter().map(|p| p.1).rev().collect();
        while let Some(n) = queue.pop() {
            if names.contains_key(&n) || self.nodes[n].known.is_some() || !self.is_struct(n) {
                continue;
            }
            names.insert(n, format!("struct s_{}", names.len() + 1));
            queue.extend(self.nodes[n].fields.values().rev().flat_map(|u| &u.to).map(|n| self.root(*n)));
            queue.extend(self.nodes[n].inside.values().map(|n| self.root(*n)));
        }
        let to = |n: usize| self.nodes[n].known.clone().filter(CType::is_pointer).or_else(|| Some(CType::Record(names.get(&n)?.clone()).pointer()));
        let mut records: BTreeMap<usize, Option<Record>> = BTreeMap::new();
        for n in names.keys() {
            self.describe_node(*n, &names, &to, &mut records, 0);
        }
        out.records = records.into_iter().filter_map(|(n, r)| Some((names.get(&n)?.clone(), r?))).collect();
        let mut reads: BTreeMap<(u64, String, i64), BTreeSet<usize>> = BTreeMap::new();
        for (f, from, at, n) in &self.reads {
            let (from, n) = (self.root(*from), self.root(*n));
            if let (Some(name), true, Some(None)) = (names.get(&from), to(n).is_some(), self.nodes[from].fields.get(at).map(|u| self.leads_to(u))) {
                reads.entry((*f, name.clone(), *at)).or_default().insert(n);
            }
        }
        let only = reads.into_iter().filter(|r| r.1.len() == 1);
        out.loads = only.filter_map(|(k, n)| Some((k, to(*n.first()?)?))).collect();
        for (place, n) in places {
            let Some(t) = to(n) else { continue };
            match place {
                Place::Param(f, i) => drop(out.params.insert((f, i), t)),
                Place::Result(at) => drop(out.results.insert(at, t)),
                Place::Return(f) => drop(out.returns.insert(f, t)),
                Place::Global(a) => drop(out.globals.insert(a, t)),
                // Nothing tells how many elements an array has.
                Place::Local(..) | Place::Object(_) if self.nodes[n].step.is_some() => {}
                Place::Local(f, at) => {
                    if let Some(name) = names.get(&n) {
                        out.locals.entry(f).or_default().insert(at, name.clone());
                    }
                }
                Place::Object(a) => {
                    if let CType::Pointer(t) = t {
                        out.objects.insert(a, *t);
                    }
                }
            }
        }
        out
    }

    /// The structure of a node, after those inside it.
    fn describe_node(&self, n: usize, names: &BTreeMap<usize, String>, to: &dyn Fn(usize) -> Option<CType>, records: &mut BTreeMap<usize, Option<Record>>, depth: usize) {
        if records.contains_key(&n) || depth > DEEPEST {
            return;
        }
        // One that would be inside itself is left out.
        records.insert(n, None);
        let word = self.program.image.abi.word();
        let node = &self.nodes[n];
        let mut parts: Vec<(i64, String, u64)> = Vec::new();
        for (at, inner) in &node.inside {
            let inner = self.root(*inner);
            self.describe_node(inner, names, to, records, depth + 1);
            let (Some(name), Some(Some(r))) = (names.get(&inner), records.get(&inner)) else { continue };
            let end = at + r.size as i64;
            // What the larger structure uses there must be a field too.
            let fits = |f: &i64| r.fields.iter().any(|x| at + x.offset as i64 == *f);
            let apart = parts.last().is_none_or(|p| p.0 + p.2 as i64 <= *at);
            let aligned = *at as u64 % r.fields.iter().map(|f| self.program.symbols.alignment(&f.t, word.into())).max().unwrap_or(1) == 0;
            if apart && aligned && node.fields.range(at..&end).filter(|f| !f.1.sizes.is_empty()).all(|f| fits(f.0)) {
                parts.push((*at, name.clone(), r.size));
            }
        }
        let within = |at: i64| parts.iter().any(|p| (p.0..p.0 + p.2 as i64).contains(&at));
        let used: Vec<i64> = node.fields.iter().filter(|f| !f.1.sizes.is_empty()).map(|f| *f.0).collect();
        let mut fields = BTreeMap::new();
        for (at, u) in node.fields.iter().filter(|f| !within(*f.0)) {
            let next = used.iter().copied().chain(parts.iter().map(|p| p.0)).filter(|a| a > at).min().map_or(8, |a| (a - at).min(8)) as u8;
            fields.extend(self.field(u, next, word, to).map(|f| (*at, f)));
        }
        let fields = apart(fields, word);
        let ends = fields.iter().map(|(at, t)| *at as u64 + u64::from(t.size(word))).chain(parts.iter().map(|p| p.0 as u64 + p.2));
        let end = ends.max().unwrap_or(0);
        let most = fields.values().map(|t| self.program.symbols.alignment(t, word.into())).chain(parts.iter().map(|_| word.into())).max().unwrap_or(1);
        let mut all: Vec<Field> = fields.into_iter().map(|(at, t)| Field { name: format!("field_{at}"), offset: at as u64, t, bits: None }).collect();
        all.extend(parts.into_iter().map(|(at, name, _)| Field { name: format!("field_{at}"), offset: at as u64, t: CType::Record(name), bits: None }));
        all.sort_by_key(|f| f.offset);
        let size = end.next_multiple_of(most);
        let step = node.step.map(|s| s as u64).filter(|s| *s >= size && s % most == 0);
        records.insert(n, Some(Record { union: false, size: step.unwrap_or(size), fields: all }));
    }

    /// The only thing that a field leads to.
    fn leads_to(&self, u: &Use) -> Option<usize> {
        let all: BTreeSet<usize> = u.to.iter().map(|n| self.root(*n)).filter(|n| self.is_struct(*n) || self.nodes[*n].known.is_some()).collect();
        all.first().copied().filter(|_| all.len() == 1)
    }

    /// `next` is the distance to the field after it: some code reads both at once.
    fn field(&self, u: &Use, next: u8, word: u8, to: &dyn Fn(usize) -> Option<CType>) -> Option<(CType, usize)> {
        let there = || u.to.iter().map(|n| &self.nodes[self.root(*n)]);
        let mut uses = Uses { sizes: u.sizes.clone(), called: u.called, declared: u.declared.clone(), ..Uses::default() };
        if uses.declared.is_none() && there().any(|n| n.address) {
            uses.declared = Some(CType::Void.pointer());
        }
        for n in there() {
            uses.beyond |= !n.beyond.is_empty() || n.fields.iter().any(|(at, u)| *at > 0 && !u.sizes.is_empty());
            let all = n.beyond.values().flat_map(|b| self.nodes[self.root(*b)].fields.values()).chain(n.fields.values());
            uses.elements.extend(all.flat_map(|u| u.sizes.keys().copied()));
        }
        if !self.leads(u) && uses.sizes.keys().any(|s| s.0 <= next) {
            uses.sizes.retain(|s, _| s.0 <= next);
        } else if !self.leads(u) && next.is_power_of_two() {
            uses.sizes = BTreeMap::from([((next, false), u.sizes.values().sum())]);
        }
        uses.field(word, self.leads_to(u).and_then(to))
    }

    /// What goes where a described structure is expected is such a structure, if
    /// the code uses nothing else in it.
    fn describe(&mut self, from: &[usize], t: &CType) -> bool {
        let CType::Pointer(to) = t else { return false };
        let CType::Record(name) = &**to else { return false };
        let own = self.program.classes.of_structure(name).is_none() && !self.program.library.names.contains_key(name);
        let Some(record) = self.program.symbols.records.get(name).filter(|_| own) else { return false };
        let mut changed = false;
        for n in from.iter().map(|n| self.root(*n)).collect::<BTreeSet<_>>() {
            let node = &self.nodes[n];
            let inside = |at: &i64| (0..record.size as i64).contains(at);
            if node.known.is_none() && self.is_struct(n) && node.fields.keys().all(inside) {
                self.nodes[n].known = Some(t.clone());
                changed = true;
            }
        }
        changed
    }

    fn of_library(&self, t: &CType) -> bool {
        let program = self.program;
        matches!(t, CType::Pointer(t) if matches!(&**t, CType::Record(n) if program.pack.library_type(n, &program.image).is_some()))
    }

    /// Whether the fields that a function uses can all be in what a library wants:
    /// its structure can be the start of a larger one.
    fn fits(&self, node: usize, t: &CType) -> bool {
        let size = if let CType::Pointer(t) = t { self.program.symbols.size(t) as i64 } else { 0 };
        !matches!(t, CType::Pointer(t) if matches!(**t, CType::Record(_))) || size == 0 || self.nodes[node].fields.range(size..).next().is_none()
    }

    /// Notes what other parts of the application know.
    fn told(&mut self, traces: &[(u64, Trace)]) {
        let program = self.program;
        let flow = &program.classes.flow;
        for ((f, n), lead) in &flow.params {
            let node = self.at(Place::Param(*f, *n));
            self.nodes[node].known = Some(program.classes.lead_type(lead));
        }
        for ((f, n), t) in &program.library.params {
            let node = self.at(Place::Param(*f, *n));
            self.nodes[node].known = Some(t.clone());
        }
        for (at, lead) in &flow.results {
            let node = self.at(Place::Result(*at));
            self.nodes[node].known = Some(program.classes.lead_type(lead));
        }
        for f in program.functions.keys() {
            for (n, t) in program.described(*f).map(|d| crate::decompile::declared_positions(program, d)).unwrap_or_default() {
                let node = self.at(Place::Param(*f, n));
                self.nodes[node].known = Some(t);
            }
            if let Some(t) = program.described(*f).and_then(|d| d.result.clone()) {
                let node = self.at(Place::Return(*f));
                self.nodes[node].known = Some(t);
            }
        }
        for (a, v) in &program.symbols.variables {
            let (place, t) = if v.t.is_pointer() { (Place::Global(*a), v.t.clone()) } else { (Place::Object(*a), v.t.clone().pointer()) };
            let node = self.at(place);
            self.nodes[node].known = Some(t);
        }
        // What functions of libraries want.
        let mut wanted: HashMap<&str, Vec<(u8, CType)>> = HashMap::new();
        for (addr, t) in traces {
            let mut name = None;
            for e in &t.events {
                match e {
                    Event::Call { at, target, .. } => {
                        name = if let Target::Import(n) = target { Some(n.as_str()) } else { None };
                        let result = name.and_then(|n| program.pack.prototype(n, &program.image)).map(|p| p.result);
                        if let Some(to) = result.filter(|t| matches!(t, CType::Pointer(_)) || t.is_handle()) {
                            let node = self.at(Place::Result(*at));
                            self.nodes[node].address = true;
                            if to != CType::Void.pointer() && !to.is_handle() {
                                self.nodes[node].known = Some(to);
                            }
                        }
                    }
                    Event::Given { args, .. } => {
                        let Some(name) = name else { continue };
                        let list = wanted.entry(name).or_insert_with(|| crate::decompile::positions(program, name));
                        for (n, kind) in list.clone().into_iter().filter(|w| w.1.is_pointer()) {
                            let Some(v) = args.get(usize::from(n)).copied().flatten() else { continue };
                            // A variable of the program can be a whole structure. Text has no known end.
                            let whole = matches!((v, &kind), (Value::Address(_), CType::Pointer(t)) if matches!(**t, CType::Record(_)));
                            let found = if whole { self.argument(*addr, t, v) } else { self.node(*addr, t, v) };
                            if let Some((node, 0)) = found {
                                self.nodes[node].address = true;
                                if kind != CType::Void.pointer() && !kind.is_handle() && self.fits(node, &kind) {
                                    self.nodes[node].known.get_or_insert(kind);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

/// What goes from one place to another.
#[derive(Default)]
struct Links {
    /// What each parameter or variable receives, and the results of the calls of
    /// each function.
    given: BTreeMap<Place, Vec<usize>>,
    /// What is written in the fields: the structure, the distance and the value.
    stored: Vec<(usize, i64, usize)>,
    /// What functions return themselves.
    returned: BTreeMap<u64, Vec<usize>>,
    /// Parts of structures that functions receive.
    inner: Vec<(usize, i64, Place)>,
}

impl Finder<'_> {
    /// What one function gives to the others. `takes` tells whether a function
    /// has a parameter at a position.
    fn links(&mut self, f: u64, t: &Trace, takes: &dyn Fn(u64, u8) -> bool, out: &mut Links) {
        let mut target = None;
        for e in &t.events {
            match e {
                Event::Call { at, target: to, .. } => {
                    target = if let Target::Code(a) = to { Some(*a) } else { None };
                    if let Some(a) = target {
                        let n = self.at(Place::Result(*at));
                        out.given.entry(Place::Return(a)).or_default().push(n);
                    }
                }
                Event::Given { args, .. } => {
                    let Some(to) = target else { continue };
                    for (n, v) in args.iter().enumerate().filter_map(|(n, v)| Some((n as u8, (*v)?))).filter(|(n, _)| takes(to, *n)) {
                        let place = Place::Param(to, n);
                        match self.argument(f, t, v) {
                            Some((node, 0)) => out.given.entry(place).or_default().push(node),
                            Some((node, by)) if (1..LARGEST).contains(&by) => out.inner.push((node, by, place)),
                            _ => {}
                        }
                    }
                }
                Event::Return(Some(v)) => {
                    if let Some((node, 0)) = self.node(f, t, *v) {
                        out.returned.entry(f).or_default().push(node);
                    }
                }
                Event::Written { place, value } => {
                    let Some((value, 0)) = self.node(f, t, *value) else { continue };
                    if let Value::Address(a) = place {
                        out.given.entry(Place::Global(*a)).or_default().push(value);
                    } else if let Some((node, at)) = self.node(f, t, *place).filter(|p| (0..LARGEST).contains(&p.1)) {
                        out.stored.push((node, at, value));
                    }
                }
                _ => {}
            }
        }
    }

    /// The object that a function gives: also a variable, by its address.
    fn argument(&mut self, f: u64, t: &Trace, v: Value) -> Option<(usize, i64)> {
        match v {
            Value::Stack(at) => Some((self.at(Place::Local(f, at)), 0)),
            Value::Address(a) if !self.program.image.is_code(a) => Some((self.at(Place::Object(a)), 0)),
            _ => self.node(f, t, v),
        }
    }

    fn all_agree(&self, list: &[usize]) -> bool {
        list.len() <= MOST_GIVEN && list.iter().enumerate().all(|(i, a)| list[i + 1..].iter().all(|b| self.agree(*a, *b)))
    }

    /// Puts together the structures that go to the same places.
    fn join(&mut self, links: &Links) -> bool {
        let mut changed = false;
        for (f, from) in &links.returned {
            let own = self.at(Place::Return(*f));
            if let Some(t) = self.nodes[own].known.clone() {
                changed |= self.describe(from, &t);
            }
            let from: BTreeSet<usize> = from.iter().map(|n| self.root(*n)).filter(|n| *n != own && self.is_struct(*n)).collect();
            if !from.is_empty() && self.all_agree(&from.iter().copied().chain([own]).collect::<Vec<_>>()) {
                from.into_iter().for_each(|n| self.merge(own, n, 0));
                changed = true;
            }
        }
        for (place, from) in &links.given {
            let own = self.at(*place);
            if let Some(t) = self.nodes[own].known.clone() {
                changed |= self.describe(from, &t);
            }
            // The structure of a library, from everywhere.
            let mut types = from.iter().map(|n| self.nodes[self.root(*n)].known.clone());
            if let (None, Some(Some(t))) = (&self.nodes[own].known, types.next()) {
                if self.of_library(&t) && types.all(|o| o.as_ref() == Some(&t)) && self.fits(own, &t) {
                    self.nodes[own].known = Some(t);
                    changed = true;
                    continue;
                }
            }
            if !self.is_struct(own) {
                continue;
            }
            let from: BTreeSet<usize> = from.iter().map(|n| self.root(*n)).filter(|n| *n != own).collect();
            // A place that receives different things says nothing about them.
            let list: Vec<usize> = from.iter().copied().chain([own]).collect();
            if !self.all_agree(&list) {
                continue;
            }
            for n in from {
                self.merge(own, n, 0);
                changed = true;
            }
        }
        for (node, at, place) in &links.inner {
            let n = self.at(*place);
            if self.is_struct(n) {
                self.place(*node, *at, n, 0);
            }
        }
        for (node, at, value) in &links.stored {
            let value = self.root(*value);
            let n = &self.nodes[value];
            if n.address || n.known.as_ref().is_some_and(CType::is_pointer) || self.is_struct(value) {
                self.lead(*node, *at, value, 0);
            }
        }
        changed
    }
}

/// Finds the structures of the whole program.
pub fn find(program: &Program, traces: &[(u64, Trace)]) -> Structs {
    let mut f = Finder { program, nodes: Vec::new(), places: HashMap::new(), reads: Vec::new(), steps: HashMap::new() };
    for (addr, t) in traces {
        f.look(*addr, t);
    }
    f.told(traces);
    let read: HashMap<u64, u32> = traces.iter().filter(|_| program.image.abi == Abi::X86).map(|(a, t)| (*a, t.read)).collect();
    let takes = |addr: u64, n: u8| n == 0 || read.get(&addr).is_none_or(|r| r & 1 << n != 0);
    let mut links = Links::default();
    for (addr, t) in traces {
        f.links(*addr, t, &takes, &mut links);
    }
    for _ in 0..ROUNDS {
        if !f.join(&links) {
            break;
        }
    }
    f.finish()
}

/// Whether the program has functions that nothing describes, not even itself.
pub fn wanted(program: &Program) -> bool {
    let known = |a: &u64| program.symbols.functions.contains_key(a);
    let (with, without): (Vec<u64>, Vec<u64>) = program.own_functions().map(|f| f.addr).partition(known);
    let told = &program.image.told;
    let tells = !told.received.is_empty() || told.types.functions.len() > without.len() || program.outline.as_ref().is_some_and(|o| !o.objects.classes.is_empty());
    with.len() < without.len() && !tells && !matches!(program.image.abi, Abi::Own(_))
}
