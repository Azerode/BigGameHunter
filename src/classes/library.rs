//! Finds the objects of libraries that functions keep on their stack or
//! receive. The functions of the libraries tell which objects they take.

use super::flow::own_position;
use super::trace::{Event, Target, Trace, Value};
use crate::ctype::CType;
use crate::image::Abi;
use crate::model::Program;
use crate::symbols::Record;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The objects of the libraries that a program uses.
#[derive(Debug, Clone, Default)]
pub struct Library {
    /// Name for the variables of each structure.
    pub names: BTreeMap<String, &'static str>,
    /// Addresses of the variables that belong to a library.
    pub variables: BTreeSet<u64>,
    /// What functions receive, by position, counted as in `Value::Param`.
    pub params: BTreeMap<(u64, u8), CType>,
    /// Variables on the stack of each function: the place, from the top of the
    /// stack at the start of the function, and the structure.
    pub locals: BTreeMap<u64, BTreeMap<i64, String>>,
}

/// Words of a list.
const LIST_WORDS: usize = 3;

/// Calls to follow, from one function to the next.
const ROUNDS: usize = 8;

/// The parameters of a function of a library that lead to its objects.
type Wanted = Vec<(u8, String)>;

/// What is said about one place. Nothing remains when two answers differ.
type Said<K> = BTreeMap<K, Option<String>>;

struct Finder<'a> {
    program: &'a Program,
    names: BTreeMap<String, &'static str>,
    records: &'a BTreeMap<String, Record>,
    /// What the functions of the libraries want, by their symbol.
    wanted: HashMap<&'a str, Wanted>,
    /// The parameters on the stack that functions read, for x86.
    read: HashMap<u64, u32>,
    /// All the callers of a function must show the object that it receives.
    sure: bool,
}

/// Finds the objects, from what each function does.
pub fn find(program: &Program, traces: &[(u64, Trace)]) -> Library {
    let mut out = program.library.clone();
    if out.names.is_empty() {
        return out;
    }
    let names = out.names.clone();
    let read = traces.iter().filter(|_| program.image.abi == Abi::X86).map(|(a, t)| (*a, t.read)).collect();
    let mut f = Finder { program, names, records: &program.symbols.records, wanted: HashMap::new(), read, sure: !program.image.told.types.short.is_empty() };
    for (_, t) in traces {
        for e in &t.events {
            let Event::Call { target: Target::Import(name), .. } = e else { continue };
            if !f.wanted.contains_key(name.as_str()) {
                let list = crate::decompile::positions(program, name).into_iter().filter_map(|(n, t)| Some((n, f.object(&t)?))).collect();
                f.wanted.insert(name, list);
            }
        }
    }
    let mut fixed: BTreeMap<(u64, u8), CType> = BTreeMap::new();
    for (addr, t) in traces {
        for (n, t) in f.declared(*addr, t) {
            fixed.insert((*addr, n), t);
        }
    }
    let told = &program.image.told.types;
    // Some receive it at another place.
    let other = |a: &u64| told.kept.get(a).is_some_and(|k| k.contains_key(&(Some(1), 0)));
    for (addr, t) in told.receives.iter().filter(|r| program.functions.contains_key(r.0) && !(program.image.abi == Abi::X86 && other(r.0))) {
        fixed.insert((*addr, 0), t.clone());
    }
    let start: Said<(u64, u8)> = fixed.iter().filter_map(|(k, t)| Some((*k, Some(f.object(t)?)))).collect();
    // Objects that move, in languages where this is a copy of their words, and
    // parameters that lead to something larger, or made of other parts.
    let moves = !program.image.told.types.short.is_empty();
    let moved: HashMap<u64, Copies> = traces.iter().filter(|_| moves).map(|(a, t)| (*a, Copies::read(t))).collect();
    let largest = f.records.iter().filter(|r| f.names.contains_key(r.0)).map(|r| r.1.size as i64).max().unwrap_or(0);
    let word = i64::from(program.image.abi.word());
    let mut larger: BTreeSet<(u64, u8)> = BTreeSet::new();
    for (addr, t) in traces.iter().filter(|_| moves) {
        larger.extend(t.events.iter().filter_map(|e| match e {
            Event::Access { place: Value::Param(n, by), size, .. } if !(0..largest).contains(by) || by % word != 0 || i64::from(*size) % word != 0 => Some((*addr, *n)),
            _ => None,
        }));
    }
    for _ in 0..if moves { ROUNDS } else { 0 } {
        let before = larger.len();
        for (addr, t) in traces {
            larger.extend(passed(t).filter(|p| larger.contains(&(p.1, p.2))).map(|p| (*addr, p.0)).collect::<Vec<_>>());
        }
        if larger.len() == before {
            break;
        }
    }
    // What functions do with objects. Each round goes one call further.
    let (mut params, mut locals) = (start.clone(), Said::new());
    for _ in 0..ROUNDS {
        let mut next = Said::new();
        locals.clear();
        for (addr, t) in traces {
            f.look(*addr, t, &params, &mut next, &mut locals);
            for ((position, at), name) in program.image.told.types.kept.get(addr).into_iter().flatten() {
                match position {
                    Some(n) if *at == 0 => f.say(&mut next, (*addr, *n), name),
                    None => f.say(&mut locals, (*addr, *at), name),
                    _ => {}
                }
            }
            if let Some(copies) = moved.get(addr) {
                f.copied(*addr, copies, &start, &mut next, &mut locals);
            }
        }
        next.retain(|k, _| start.contains_key(k) || !larger.contains(k));
        next.extend(start.clone());
        if next == params {
            break;
        }
        params = next;
    }
    params.retain(|_, name| name.is_some());
    // Then what they receive, which tells nothing about other objects: the
    // first part of an object has the same address.
    let mut given = Said::new();
    for _ in 0..ROUNDS {
        let mut next = Said::new();
        for (addr, t) in traces {
            f.give(*addr, t, [&params, &given], &locals, &mut next);
        }
        next.retain(|k, _| !larger.contains(k));
        if next == given {
            break;
        }
        given = next;
    }
    for (k, name) in given {
        params.entry(k).or_insert(name);
    }
    for ((addr, n), name) in params.into_iter().filter_map(|(k, name)| Some((k, name?))) {
        out.params.insert((addr, n), CType::Record(name).pointer());
    }
    out.params.extend(fixed);
    // The place of a list can have an array at another time: the array is larger.
    for (addr, t) in traces.iter().filter(|_| moves) {
        for at in arrays(t, word) {
            let from = at - (LIST_WORDS as i64 - 1) * word;
            locals.range_mut((*addr, from)..=(*addr, at)).for_each(|(_, name)| *name = None);
        }
    }
    for ((addr, at), name) in locals.into_iter().filter_map(|(k, name)| Some((k, name?))) {
        out.locals.entry(addr).or_default().insert(at, name);
    }
    out
}

/// Which words are addresses of the stack or of the program, among those that an
/// argument leads to. Lists have none.
fn addresses(after: &[Event], n: u8) -> impl Iterator<Item = usize> + '_ {
    let lent = after.iter().map_while(|e| if let Event::Lent { position, value } = e { Some((*position, value)) } else { None });
    lent.filter(move |l| l.0 == n).enumerate().filter(|(_, l)| matches!(l.1, Value::Stack(_) | Value::Address(_))).map(|(word, _)| word)
}

/// The places on the stack of such addresses, when a function gives an array of
/// them.
fn arrays(t: &Trace, word: i64) -> BTreeSet<i64> {
    let mut out = BTreeSet::new();
    for (i, e) in t.events.iter().enumerate() {
        let Event::Given { args, .. } = e else { continue };
        for (n, v) in args.iter().enumerate() {
            if let Some(Value::Stack(at)) = v {
                out.extend(addresses(&t.events[i + 1..], n as u8).map(|w| at + w as i64 * word));
            }
        }
    }
    out
}

/// The parameters that a function gives as they are to another one, with the
/// position there.
fn passed(t: &Trace) -> impl Iterator<Item = (u8, u64, u8)> + '_ {
    let mut target = None;
    t.events.iter().flat_map(move |e| {
        let mut out = Vec::new();
        match e {
            Event::Call { target: to, .. } => target = if let Target::Code(a) = to { Some(*a) } else { None },
            Event::Given { args, .. } => {
                let own = |(n, v): (usize, &Option<Value>)| if let Some(Value::Param(own, 0)) = v { Some((*own, target?, n as u8)) } else { None };
                out.extend(args.iter().enumerate().filter_map(own));
            }
            _ => {}
        }
        out
    })
}

/// The words that a function moves, from one place to another, and whether it is
/// in this direction.
struct Copies(BTreeSet<([(u8, i64); 2], bool)>);

impl Copies {
    /// A place on the stack, or behind a parameter.
    fn key(v: Value) -> Option<(u8, i64)> {
        match v {
            Value::Stack(at) => Some((u8::MAX, at)),
            Value::Param(n, by) => Some((n, by)),
            _ => None,
        }
    }

    fn value(k: (u8, i64)) -> Value {
        if k.0 == u8::MAX { Value::Stack(k.1) } else { Value::Param(k.0, k.1) }
    }

    fn read(t: &Trace) -> Copies {
        let pair = |e: &Event| if let Event::Copied { to, from } = e { Some([Copies::key(*to)?, Copies::key(*from)?]) } else { None };
        // One place goes to the other: what they are is the same both ways.
        Copies(t.events.iter().filter_map(pair).filter(|[a, b]| a != b).flat_map(|[a, b]| [([a, b], false), ([b, a], true)]).collect())
    }

    /// Where the first two words of an object also are. The last one, which is a
    /// number, can stay in a register.
    fn others(&self, object: Value, word: i64) -> Vec<(Value, bool)> {
        let Some(first) = Copies::key(object) else { return Vec::new() };
        let next = (first.0, first.1.saturating_add(word));
        let all = self.0.range(([first, (0, i64::MIN)], false)..).take_while(|p| p.0[0] == first);
        let both = all.filter(|(p, to)| self.0.contains(&([next, (p[1].0, p[1].1.saturating_add(word))], *to)));
        both.map(|(p, to)| (Copies::value(p[1]), *to)).collect()
    }
}

impl Finder<'_> {
    /// Follows the objects that a function moves.
    fn copied(&self, addr: u64, copies: &Copies, start: &Said<(u64, u8)>, next: &mut Said<(u64, u8)>, locals: &mut Said<(u64, i64)>) {
        if copies.0.is_empty() {
            return;
        }
        let word = i64::from(self.program.image.abi.word());
        let stack = locals.range((addr, i64::MIN)..=(addr, i64::MAX)).filter_map(|(k, name)| Some((Value::Stack(k.1), name.clone()?)));
        let mut known: Vec<(Value, String)> = stack.collect();
        for p in [start, &*next] {
            known.extend(p.range((addr, 0)..=(addr, u8::MAX)).filter_map(|(k, name)| Some((Value::Param(k.1, 0), name.clone()?))));
        }
        let mut seen: Vec<Value> = known.iter().map(|k| k.0).collect();
        while let Some((object, name)) = known.pop() {
            for (other, set) in copies.others(object, word) {
                if seen.contains(&other) {
                    // Another object is there at another time.
                    if let (Value::Stack(at), true) = (other, set) {
                        let entry = locals.entry((addr, at)).or_default();
                        *entry = entry.take().filter(|old| *old == name);
                    }
                    continue;
                }
                seen.push(other);
                match other {
                    Value::Param(own, 0) => self.say(next, (addr, own), &name),
                    Value::Stack(at) if at.checked_add_unsigned(self.records[&name].size).is_some_and(|end| end <= 0) => self.say(locals, (addr, at), &name),
                    _ => continue,
                }
                known.push((other, name.clone()));
            }
        }
    }

    /// The structure of a library that a pointer leads to, when it has a size.
    fn object(&self, t: &CType) -> Option<String> {
        let CType::Pointer(t) = t else { return None };
        let CType::Record(name) = &**t else { return None };
        (self.names.contains_key(name) && self.records.contains_key(name)).then(|| name.clone())
    }

    /// What the symbol of a function says about its parameters.
    fn declared(&self, addr: u64, t: &Trace) -> Vec<(u8, CType)> {
        let p = self.program;
        if p.symbols.functions.contains_key(&addr) {
            return Vec::new();
        }
        let Some((class, params)) = p.typed_name(addr).map(|n| p.pack.library_types(n, &p.image)) else { return Vec::new() };
        if class.is_none() && params.iter().all(Option::is_none) {
            return Vec::new();
        }
        let own = own_position(p) + u8::from(p.image.abi == Abi::X86 && class.is_none() && own_position(p) == 0);
        let object = u8::from(p.pack.declared_types(p.typed_name(addr).unwrap_or_default()).is_some_and(|d| d.class.is_some()));
        // A large result comes with its address, that the function gives back.
        // Without this parameter, the function would read less of them.
        let returned = t.events.iter().filter_map(|e| if let Event::Return(v) = e { Some(*v) } else { None });
        let gives_back = returned.clone().count() > 0 && returned.into_iter().all(|v| v == Some(Value::Param(own, 0)));
        let used = |v: &Value| if let Value::Param(n, _) = v { Some(*n) } else { None };
        let last = t.events.iter().flat_map(|e| match e {
            Event::Access { place, .. } => vec![*place],
            Event::Written { place, value } => vec![*place, *value],
            Event::Given { args, .. } if p.image.abi == Abi::X86 => args.iter().flatten().copied().collect(),
            _ => Vec::new(),
        });
        let last = last.collect::<Vec<_>>().iter().filter_map(used).max().unwrap_or(0);
        let count = params.len() as u8 + if class.is_some() { 1 } else { 0 };
        let hidden = p.image.abi != Abi::Arm64 && gives_back && class.is_none() && last >= own + count;
        if class.is_none() && object == 1 && !hidden {
            // The function may receive an object that is not known.
            return Vec::new();
        }
        let first = own + u8::from(hidden);
        let all = class.into_iter().map(Some).chain(params);
        all.enumerate().filter_map(|(i, t)| Some((first + i as u8, t?))).collect()
    }

    /// The same object can have two names when one is a base of the other: the
    /// largest has all the parts.
    fn say<K: Ord>(&self, out: &mut Said<K>, place: K, name: &str) {
        let size = |n: &str| self.records.get(n).map_or(0, |r| r.size);
        let entry = out.entry(place).or_insert_with(|| Some(name.to_string()));
        *entry = entry.take().filter(|old| old == name || self.names.get(old) == self.names.get(name)).map(|old| if size(name) > size(&old) { name.to_string() } else { old });
    }

    fn look(&self, addr: u64, t: &Trace, params: &Said<(u64, u8)>, next: &mut Said<(u64, u8)>, locals: &mut Said<(u64, i64)>) {
        // A call in a loop can receive one element after the other, and nothing
        // tells where they stop.
        let mut places: BTreeMap<(u64, u8), BTreeSet<(i64, String)>> = BTreeMap::new();
        let (mut target, mut call) = (&Target::Unknown, 0);
        let object = self.program.pack.text_object(&self.program.image);
        let text = object.as_ref().map(|t| t.record).filter(|r| self.names.contains_key(*r));
        // The address of a text can be just before it: what looks like the memory
        // of a first text is then the text itself.
        let inside = object.map_or(0, |t| (t.small - t.text) as i64);
        let starts: BTreeSet<i64> = t.events.iter().filter_map(|e| if let Event::Text(Value::Stack(at)) = e { Some(*at) } else { None }).collect();
        let given = &self.program.image.told.types.receives;
        for e in &t.events {
            match e {
                Event::Text(place) => match (place, text) {
                    (Value::Param(own, 0), Some(name)) => self.say(next, (addr, *own), name),
                    (Value::Stack(at), Some(name)) if !starts.contains(&(at + inside)) => self.say(locals, (addr, *at), name),
                    _ => {}
                },
                Event::Call { target: to, at, .. } => (target, call) = (to, *at),
                Event::Given { args, .. } => {
                    for (n, v) in args.iter().enumerate().filter_map(|(n, v)| Some((n as u8, (*v)?))) {
                        let name = match target {
                            Target::Import(name) => self.wanted[name.as_str()].iter().find(|w| w.0 == n).map(|w| &w.1),
                            Target::Code(to) => params.get(&(*to, n)).and_then(Option::as_ref),
                            Target::Unknown => None,
                        };
                        // Some calls tell what others to the same function do not.
                        let own = given.get(&call).filter(|_| n == 0).and_then(|t| self.object(t));
                        let Some(name) = own.as_ref().or(name) else { continue };
                        match v {
                            Value::Param(own, 0) => self.say(next, (addr, own), name),
                            Value::Stack(at) if at.checked_add_unsigned(self.records[name].size).is_some_and(|end| end <= 0) => drop(places.entry((call, n)).or_default().insert((at, name.clone()))),
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        for place in places.values().filter(|p| p.len() == 1).flatten() {
            self.say(locals, (addr, place.0), &place.1);
        }
    }

    /// What the functions of the program receive from this one.
    fn give(&self, addr: u64, t: &Trace, params: [&Said<(u64, u8)>; 2], locals: &Said<(u64, i64)>, given: &mut Said<(u64, u8)>) {
        let mut target = None;
        for (at, e) in t.events.iter().enumerate() {
            let other = |n: u8| self.sure && addresses(&t.events[at + 1..], n).any(|word| word < LIST_WORDS);
            match e {
                Event::Call { target: to, .. } => target = if let Target::Code(a) = to { Some(*a) } else { None },
                Event::Given { args, .. } => {
                    let Some(to) = target else { continue };
                    // On x86, the stack also has what remains of other calls.
                    let takes = |n: u8| n == 0 || self.read.get(&to).is_none_or(|read| read & 1 << n != 0);
                    for (n, v) in args.iter().enumerate().map(|(n, v)| (n as u8, *v)).filter(|a| takes(a.0)) {
                        let name = match v {
                            Some(Value::Param(own, 0)) => params.iter().find_map(|p| p.get(&(addr, own))),
                            Some(Value::Stack(_)) if other(n) => Some(&None),
                            // Another variable shows that it is something else.
                            Some(Value::Stack(at)) => Some(locals.get(&(addr, at)).unwrap_or(&None)),
                            _ if self.sure => Some(&None),
                            _ => None,
                        };
                        match name {
                            Some(Some(name)) => self.say(given, (to, n), name),
                            Some(None) => drop(given.insert((to, n), None)),
                            None => {}
                        }
                    }
                }
                _ => {}
            }
        }
    }
}
