//! Behaviours that matter for a program that may be harmful, with the
//! evidence. `behaviours.txt` says what tells them. There is no verdict: the
//! same things have honest uses, and the reader decides.

use super::{fits, texts, users, variants, SHORTEST};
use crate::decompile::{Called, Hidden, Output};
use crate::model::Program;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

/// Calls followed from a function to find the rest of a behaviour.
const DEEPEST: usize = 2;
/// Most evidence given for one need in one function.
const MOST: usize = 4;

/// What an argument must be.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Wanted {
    Value(usize, u64),
    Bits(usize, u64),
}

#[derive(Debug, Default)]
struct Need {
    calls: Vec<(&'static str, Option<Wanted>)>,
    /// In lower case.
    texts: Vec<String>,
    /// The name of a function that the file does not show.
    hidden: bool,
}

#[derive(Debug)]
struct Rule {
    id: &'static str,
    title: &'static str,
    why: &'static str,
    ways: Vec<Way>,
}

/// One way to do it, with all that it needs.
#[derive(Debug, Default)]
struct Way {
    needs: Vec<Need>,
    /// The functions called do not count.
    here: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Behaviour {
    pub id: String,
    pub title: String,
    /// Why it matters, and who else does it.
    pub why: String,
    pub places: Vec<Place>,
}

/// A function that shows a behaviour, alone or with those that it calls.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub function: u64,
    pub evidence: Vec<Evidence>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Evidence {
    pub function: u64,
    /// Its instruction, or the start of the function.
    pub at: u64,
    pub text: String,
}

fn number(text: &str) -> Option<u64> {
    text.strip_prefix("0x").map_or_else(|| text.parse().ok(), |h| u64::from_str_radix(h, 16).ok())
}

/// `NAME`, `NAME#1=0x40` or `NAME#1&0x40`.
fn call(item: &'static str) -> Option<(&'static str, Option<Wanted>)> {
    let Some((name, rest)) = item.split_once('#') else { return Some((item.trim_start_matches('_'), None)) };
    let wanted = match (rest.split_once('='), rest.split_once('&')) {
        (Some((i, v)), _) => Wanted::Value(i.parse().ok()?, number(v)?),
        (_, Some((i, v))) => Wanted::Bits(i.parse().ok()?, number(v)?),
        _ => return None,
    };
    Some((name, Some(wanted)))
}

fn rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        let mut out: Vec<Rule> = Vec::new();
        for line in include_str!("behaviours.txt").lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
            let (kind, rest) = line.split_once(' ').unwrap_or((line, ""));
            if kind == "behaviour" {
                let (id, title) = rest.split_once(' ').unwrap_or((rest, rest));
                out.push(Rule { id, title, why: "", ways: vec![Way::default()] });
                continue;
            }
            let rule = out.last_mut().expect("a behaviour comes first");
            let way = rule.ways.last_mut().expect("there is always one");
            match (kind, way.needs.last_mut()) {
                ("why", _) => rule.why = rest,
                ("or", _) => rule.ways.push(Way::default()),
                ("need", _) => way.needs.push(Need::default()),
                ("here", _) => way.here = true,
                ("call", Some(need)) => need.calls.extend(rest.split(' ').map(|i| call(i).expect("a call is a name, or a name and an argument"))),
                // The space at the end of a text is part of it.
                ("text", Some(need)) => need.texts.push(rest.to_lowercase()),
                ("hidden", Some(need)) => need.hidden = true,
                _ => panic!("behaviours.txt has a wrong line: {line}"),
            }
        }
        out
    })
}

/// What one function calls, asks for and says.
#[derive(Default)]
struct Facts<'a> {
    calls: Vec<&'a Called>,
    texts: Vec<Text>,
}

struct Text {
    at: u64,
    text: String,
    lower: String,
    /// The file does not show it.
    made: bool,
}

/// Names of functions of Windows have capitals. Without them, a word such as
/// `connect` may be anything.
fn is_name(text: &str) -> bool {
    let letters = text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    text.len() > SHORTEST && letters && text.chars().skip(1).any(|c| c.is_ascii_uppercase()) && text.chars().any(|c| c.is_ascii_lowercase())
}

/// Calls that find a function by its name.
fn asks(name: &str) -> bool {
    variants(name).iter().any(|n| ["GetProcAddress", "LdrGetProcedureAddress", "dlsym"].contains(n))
}

fn accepts(wanted: Option<Wanted>, arguments: &[Option<u64>]) -> bool {
    let value = |i: usize| arguments.get(i).copied().flatten();
    match wanted {
        None => true,
        // The upper half of a register may hold anything for a short number.
        Some(Wanted::Value(i, v)) => value(i).is_some_and(|x| x as u32 == v as u32),
        Some(Wanted::Bits(i, v)) => value(i).is_some_and(|x| x & v == v),
    }
}

impl Need {
    fn evidence(&self, function: u64, facts: &Facts) -> BTreeSet<Evidence> {
        let mut out = BTreeSet::new();
        for c in &facts.calls {
            let names = variants(&c.name);
            let found = self.calls.iter().find(|(p, w)| names.iter().any(|n| fits(p, n)) && accepts(*w, &c.arguments));
            if let Some((_, wanted)) = found {
                let with = match wanted {
                    Some(Wanted::Value(i, v) | Wanted::Bits(i, v)) => format!(" with {v:#x} as argument {}", i + 1),
                    None => String::new(),
                };
                out.insert(Evidence { function, at: c.site, text: format!("calls {}{with}", c.name) });
            }
        }
        for t in &facts.texts {
            let made = if t.made { ", which the file does not show" } else { "" };
            let short: String = t.text.chars().take(80).collect();
            let more = if short.len() < t.text.len() { "…" } else { "" };
            // The arguments are not known, but the name says enough.
            if is_name(&t.text) && (self.hidden && t.made || self.calls.iter().any(|(p, _)| variants(&t.text).iter().any(|n| fits(p, n)))) {
                out.insert(Evidence { function, at: t.at, text: format!("asks for {short} by its name{made}") });
            } else if self.texts.iter().any(|w| w.strip_prefix('^').map_or_else(|| t.lower.contains(w.as_str()), |w| t.lower.starts_with(w))) {
                out.insert(Evidence { function, at: t.at, text: format!("uses the text {short:?}{more}{made}") });
            }
        }
        out
    }
}

/// What each own function calls and says. Names only count when the program
/// looks for functions by name.
fn facts<'a>(program: &Program, output: &'a Output, hidden: &[Hidden], own: &BTreeSet<u64>) -> BTreeMap<u64, Facts<'a>> {
    let mut out: BTreeMap<u64, Facts> = own.iter().map(|f| (*f, Facts::default())).collect();
    for c in output.calls.iter().filter(|c| c.to.is_none_or(|t| !own.contains(&t))) {
        if let Some(f) = out.get_mut(&c.from) {
            f.calls.push(c);
        }
    }
    let by_name = output.calls.iter().any(|c| asks(&c.name));
    let mut add = |function: u64, at: u64, text: &str, made: bool| {
        if let Some(f) = out.get_mut(&function).filter(|_| by_name || !is_name(text)) {
            f.texts.push(Text { at, text: text.to_string(), lower: text.to_lowercase(), made });
        }
    };
    for (start, end, text) in texts(&program.image) {
        for function in users(output, start, end) {
            add(function, function, &text, false);
        }
    }
    for h in hidden {
        add(h.function, h.at, &h.text, true);
    }
    out
}

/// A function and the own functions that it calls, the closest first.
fn around(function: u64, down: &BTreeMap<u64, BTreeSet<u64>>) -> Vec<u64> {
    let mut out = vec![function];
    let mut from = 0;
    for _ in 0..DEEPEST {
        let end = out.len();
        for i in from..end {
            for to in down.get(&out[i]).into_iter().flatten() {
                if !out.contains(to) {
                    out.push(*to);
                }
            }
        }
        from = end;
    }
    out
}

/// Finds the behaviours of a program that has been decompiled whole.
pub fn behaviours(program: &Program, output: &Output, hidden: &[Hidden]) -> Vec<Behaviour> {
    let own: BTreeSet<u64> = program.own_functions().map(|f| f.addr).collect();
    let facts = facts(program, output, hidden, &own);
    let mut down: BTreeMap<u64, BTreeSet<u64>> = BTreeMap::new();
    for c in &output.calls {
        if let Some(to) = c.to.filter(|t| own.contains(t) && *t != c.from) {
            down.entry(c.from).or_default().insert(to);
        }
    }
    let around: BTreeMap<u64, Vec<u64>> = own.iter().map(|f| (*f, around(*f, &down))).collect();
    let mut out = Vec::new();
    for rule in rules() {
        let mut places: BTreeMap<u64, BTreeSet<Evidence>> = BTreeMap::new();
        for way in &rule.ways {
            let shown: Vec<BTreeMap<u64, BTreeSet<Evidence>>> = way
                .needs
                .iter()
                .map(|need| facts.iter().map(|(f, x)| (*f, need.evidence(*f, x))).filter(|(_, e)| !e.is_empty()).collect())
                .collect();
            let near = |f: &u64| if way.here { &around[f][..1] } else { &around[f][..] };
            let whole: BTreeSet<u64> = own.iter().filter(|f| shown.iter().all(|s| near(f).iter().any(|a| s.contains_key(a)))).copied().collect();
            // Callers of a function that shows it all say nothing more.
            for f in whole.iter().filter(|f| around[f][1..].iter().all(|a| !whole.contains(a) || around[a].contains(f))) {
                for s in &shown {
                    let closest = near(f).iter().find_map(|a| s.get(a)).into_iter().flatten();
                    places.entry(*f).or_default().extend(closest.take(MOST).cloned());
                }
            }
        }
        let places: Vec<Place> = places.into_iter().map(|(function, evidence)| Place { function, evidence: evidence.into_iter().collect() }).collect();
        if !places.is_empty() {
            out.push(Behaviour { id: rule.id.into(), title: rule.title.into(), why: rule.why.into(), places });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rules_are_complete() {
        let ids: BTreeSet<&str> = rules().iter().map(|r| r.id).collect();
        assert_eq!(ids.len(), rules().len());
        for r in rules() {
            assert!(!r.why.is_empty() && r.title != r.id, "{}", r.id);
            for need in r.ways.iter().inspect(|w| assert!(!w.needs.is_empty(), "{}", r.id)).flat_map(|w| &w.needs) {
                assert!(need.hidden || !need.calls.is_empty() || !need.texts.is_empty(), "{}", r.id);
            }
        }
        assert_eq!(call("ptrace#0=0"), Some(("ptrace", Some(Wanted::Value(0, 0)))));
        assert_eq!(call("CreateProcess#5&4"), Some(("CreateProcess", Some(Wanted::Bits(5, 4)))));
    }

    #[test]
    fn only_names_of_functions_are_names() {
        assert!(is_name("VirtualAllocEx") && is_name("LoadLibraryA"));
        assert!(!is_name("connect") && !is_name("Hello") && !is_name("My Text") && !is_name("HELLO_YOU"));
    }
}
