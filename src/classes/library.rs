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
}

/// Finds the objects, from what each function does.
pub fn find(program: &Program, traces: &[(u64, Trace)]) -> Library {
    let mut out = program.library.clone();
    if out.names.is_empty() {
        return out;
    }
    let names = out.names.clone();
    let read = traces.iter().filter(|_| program.image.abi == Abi::X86).map(|(a, t)| (*a, t.read)).collect();
    let mut f = Finder { program, names, records: &program.symbols.records, wanted: HashMap::new(), read };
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
    let start: Said<(u64, u8)> = fixed.iter().filter_map(|(k, t)| Some((*k, Some(f.object(t)?)))).collect();
    // What functions do with objects. Each round goes one call further.
    let (mut params, mut locals) = (start.clone(), Said::new());
    for _ in 0..ROUNDS {
        let mut next = Said::new();
        locals.clear();
        for (addr, t) in traces {
            f.look(*addr, t, &params, &mut next, &mut locals);
        }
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
    for ((addr, at), name) in locals.into_iter().filter_map(|(k, name)| Some((k, name?))) {
        out.locals.entry(addr).or_default().insert(at, name);
    }
    out
}

impl Finder<'_> {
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
        let mut places: BTreeMap<(u64, u8), BTreeSet<(i64, &str)>> = BTreeMap::new();
        let (mut target, mut call) = (&Target::Unknown, 0);
        let object = self.program.pack.text_object(&self.program.image);
        let text = object.as_ref().map(|t| t.record).filter(|r| self.names.contains_key(*r));
        // The address of a text can be just before it: what looks like the memory
        // of a first text is then the text itself.
        let inside = object.map_or(0, |t| (t.small - t.text) as i64);
        let starts: BTreeSet<i64> = t.events.iter().filter_map(|e| if let Event::Text(Value::Stack(at)) = e { Some(*at) } else { None }).collect();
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
                        let Some(name) = name else { continue };
                        match v {
                            Value::Param(own, 0) => self.say(next, (addr, own), name),
                            Value::Stack(at) if at.checked_add_unsigned(self.records[name].size).is_some_and(|end| end <= 0) => drop(places.entry((call, n)).or_default().insert((at, name))),
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        for place in places.values().filter(|p| p.len() == 1).flatten() {
            self.say(locals, (addr, place.0), place.1);
        }
    }

    /// What the functions of the program receive from this one.
    fn give(&self, addr: u64, t: &Trace, params: [&Said<(u64, u8)>; 2], locals: &Said<(u64, i64)>, given: &mut Said<(u64, u8)>) {
        let mut target = None;
        for e in &t.events {
            match e {
                Event::Call { target: to, .. } => target = if let Target::Code(a) = to { Some(*a) } else { None },
                Event::Given { args, .. } => {
                    let Some(to) = target else { continue };
                    // On x86, the stack also has what remains of other calls.
                    let takes = |n: u8| n == 0 || self.read.get(&to).is_none_or(|read| read & 1 << n != 0);
                    for (n, v) in args.iter().enumerate().filter_map(|(n, v)| Some((n as u8, (*v)?))).filter(|a| takes(a.0)) {
                        let name = match v {
                            Value::Param(own, 0) => params.iter().find_map(|p| p.get(&(addr, own))),
                            // Another variable shows that it is something else.
                            Value::Stack(at) => Some(locals.get(&(addr, at)).unwrap_or(&None)),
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
