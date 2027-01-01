//! Map of what a program does: its functions grouped by feature, with the
//! evidence for each one. `rules.txt` says what tells a feature.

pub mod behaviours;
pub mod forms;
pub mod included;
pub mod subject;
pub mod traces;
pub mod triggers;

use crate::image::Image;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;
use subject::{Subject, Text};

/// Shortest string worth showing.
pub(crate) const SHORTEST: usize = 4;

/// Shows a feature on its own. One string does not.
const ENOUGH: u32 = 2;

/// Most places given for one piece of evidence.
const MOST_PLACES: usize = 3;

#[derive(Debug, Default)]
struct Rule {
    id: &'static str,
    title: &'static str,
    calls: Vec<&'static str>,
    except: Vec<&'static str>,
    libraries: Vec<&'static str>,
    /// In lower case.
    texts: Vec<String>,
    tables: Vec<(&'static str, Vec<u8>)>,
    numbers: Vec<(&'static str, Vec<u32>)>,
}

/// A group of functions.
#[derive(Debug, Clone, PartialEq)]
pub struct Feature {
    /// Short name for commands.
    pub id: String,
    pub title: String,
    pub members: Vec<Member>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Member {
    pub addr: u64,
    pub evidence: Vec<String>,
    /// Only the functions around it show the feature.
    pub deduced: bool,
}

fn hex(text: &str) -> Vec<u8> {
    let digit = |b: u8| char::from(b).to_digit(16).map_or(0, |d| d as u8);
    text.as_bytes().chunks(2).map(|p| p.iter().fold(0, |v, b| v << 4 | digit(*b))).collect()
}

fn rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        let mut out: Vec<Rule> = Vec::new();
        for line in include_str!("rules.txt").lines().filter(|l| !l.starts_with('#')) {
            let Some((kind, rest)) = line.split_once(' ') else { continue };
            if kind == "feature" {
                let (id, title) = rest.split_once(' ').unwrap_or((rest, rest));
                out.push(Rule { id, title, ..Rule::default() });
                continue;
            }
            let Some(rule) = out.last_mut() else { continue };
            let named = rest.split_once(' ');
            match (kind, named) {
                ("call", _) => rule.calls.extend(rest.split(' ').map(|n| n.trim_start_matches('_'))),
                ("except", _) => rule.except.extend(rest.split(' ')),
                ("library", _) => rule.libraries.extend(rest.split(' ')),
                // The space at the end of a text is part of it.
                ("text", _) => rule.texts.push(rest.to_lowercase()),
                ("table", Some((name, bytes))) => rule.tables.push((name, hex(bytes))),
                ("number", Some((name, all))) => rule.numbers.push((name, all.split(' ').filter_map(|n| u32::from_str_radix(n, 16).ok()).collect())),
                _ => {}
            }
        }
        out
    })
}

fn fits(pattern: &str, name: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(start) => name.starts_with(start),
        None => name == pattern,
    }
}

/// The name as the rules write it: without the marks of its variants.
fn variants(name: &str) -> Vec<&str> {
    let name = name.trim_start_matches('_');
    let mut out = vec![name];
    for end in ["_chk", "64", "A", "W"] {
        out.extend(name.strip_suffix(end).filter(|n| !n.is_empty()));
    }
    out
}

/// Printable texts of the data, in one byte or two for each letter, with their
/// first and last addresses.
pub fn texts(image: &Image) -> Vec<(u64, u64, String)> {
    let plain = |b: u8| matches!(b, b' '..=b'~' | b'\t' | b'\n' | b'\r') || b >= 0x80;
    let mut out = Vec::new();
    for s in image.sections.iter().filter(|s| !s.exec) {
        let bytes = image.bytes_at(s.addr);
        let bytes = &bytes[..bytes.len().min(usize::try_from(s.size).unwrap_or(usize::MAX))];
        let mut add = |start: usize, end: usize, text: &str| {
            if text.chars().count() >= SHORTEST {
                out.push((s.addr + start as u64, s.addr + end as u64, text.to_string()));
            }
        };
        let mut at = 0;
        while at < bytes.len() {
            let length = bytes[at..].iter().take_while(|b| plain(**b)).count();
            if length >= SHORTEST {
                if let Ok(text) = std::str::from_utf8(&bytes[at..at + length]) {
                    add(at, at + length, text);
                }
            }
            at += length + 1;
        }
        let wide = |at: usize| bytes.get(at..at + 2).is_some_and(|b| b[1] == 0 && plain(b[0]) && b[0] < 0x80);
        let mut at = 0;
        while at < bytes.len() {
            let length = (at..bytes.len()).step_by(2).take_while(|&a| wide(a)).count();
            if length >= SHORTEST {
                let text: String = (0..length).map(|i| char::from(bytes[at + 2 * i])).collect();
                add(at, at + 2 * length, &text);
            }
            // Windows and compilers put them at even addresses.
            at += 2 * length + 2;
        }
    }
    out
}

/// Functions that use an address between two others.
pub fn users(uses: &[(u64, u64)], start: u64, end: u64) -> Vec<u64> {
    let first = uses.partition_point(|u| u.0 < start);
    let functions: BTreeSet<u64> = uses[first..].iter().take_while(|u| u.0 < end).map(|u| u.1).collect();
    functions.into_iter().collect()
}

/// The numbers that the rules look for in the code.
pub(crate) fn numbers() -> &'static BTreeSet<u32> {
    static NUMBERS: OnceLock<BTreeSet<u32>> = OnceLock::new();
    NUMBERS.get_or_init(|| rules().iter().flat_map(|r| r.numbers.iter().flat_map(|n| n.1.iter().copied())).collect())
}

/// What direct evidence says about one function and one feature.
#[derive(Default)]
struct Shown {
    weight: u32,
    evidence: Vec<String>,
}

impl Shown {
    fn add(&mut self, weight: u32, evidence: String) {
        if !self.evidence.contains(&evidence) {
            self.weight += weight;
            self.evidence.push(evidence);
        }
    }
}

type Direct = BTreeMap<(u64, usize), Shown>;

struct Map<'a> {
    subject: &'a Subject<'a>,
    /// The functions of the program, without those of the libraries inside.
    own: BTreeSet<u64>,
    /// The library of each function that belongs to one.
    included: BTreeMap<u64, &'static included::Library>,
    /// Own functions that each own function calls, or gives the address of.
    down: BTreeMap<u64, BTreeSet<u64>>,
    up: BTreeMap<u64, BTreeSet<u64>>,
}

impl Map<'_> {
    fn calls(&self, direct: &mut Direct) {
        let mut known: BTreeMap<(&str, &str), Vec<usize>> = BTreeMap::new();
        let mut places: BTreeMap<(u64, usize, &str), Vec<String>> = BTreeMap::new();
        // A function of the program can have the name of one of a library.
        let outside = |c: &&crate::decompile::Called| self.own.contains(&c.from) && c.to.is_none_or(|t| !self.own.contains(&t));
        for c in self.subject.calls.iter().filter(outside) {
            if let Some(l) = c.to.and_then(|t| self.included.get(&t)) {
                let features = rules().iter().position(|r| r.id == l.feature);
                features.into_iter().for_each(|f| places.entry((c.from, f, l.title)).or_default().push(format!("0x{:x}", c.site)));
            }
            let features = known.entry((&c.name, &c.takes)).or_insert_with(|| {
                let full = c.full_name();
                let mut names = variants(&c.name);
                names.push(&full);
                let library = self.subject.libraries.get(&c.name);
                let named = |all: &[&str]| all.iter().any(|p| names.iter().any(|n| fits(p, n)));
                let shows = |r: &Rule| named(&r.calls) && !named(&r.except) || library.is_some_and(|l| r.libraries.iter().any(|p| fits(p, l)));
                rules().iter().enumerate().filter(|r| shows(r.1)).map(|r| r.0).collect()
            });
            for f in features {
                places.entry((c.from, *f, &c.name)).or_default().push(format!("0x{:x}", c.site));
            }
        }
        for ((function, feature, name), at) in places {
            let more = if at.len() > MOST_PLACES { " and others" } else { "" };
            let at = at[..at.len().min(MOST_PLACES)].join(", ");
            direct.entry((function, feature)).or_default().add(ENOUGH, format!("calls {name} at {at}{more}"));
        }
    }

    fn data(&self, direct: &mut Direct) {
        for Text { text, places, .. } in &self.subject.texts {
            let lower = text.to_lowercase();
            let shows = |t: &String| t.strip_prefix('^').map_or_else(|| lower.contains(t.as_str()), |t| lower.starts_with(t));
            for (i, _) in rules().iter().enumerate().filter(|r| r.1.texts.iter().any(shows)) {
                let short: String = text.chars().take(60).collect();
                let more = if short.len() < text.len() { "…" } else { "" };
                for (function, _) in places {
                    direct.entry((*function, i)).or_default().add(1, format!("uses the text {short:?}{more}"));
                }
            }
        }
        for (first, bytes) in &self.subject.data {
            for (i, rule) in rules().iter().enumerate() {
                for (name, table) in &rule.tables {
                    for start in find(bytes, table).map(|at| first + at as u64) {
                        for function in users(&self.subject.uses, start, start + table.len() as u64) {
                            direct.entry((function, i)).or_default().add(ENOUGH, format!("uses the table of {name} at 0x{start:x}"));
                        }
                    }
                }
            }
        }
    }

    fn numbers(&self, direct: &mut Direct) {
        for (addr, seen) in &self.subject.numbers {
            for (i, rule) in rules().iter().enumerate().filter(|_| !seen.is_empty()) {
                for (name, _) in rule.numbers.iter().filter(|n| n.1.iter().all(|v| seen.contains(v))) {
                    direct.entry((*addr, i)).or_default().add(ENOUGH, format!("contains the numbers of {name}"));
                }
            }
        }
    }

    fn names(&self, functions: &BTreeSet<u64>) -> String {
        let names: Vec<&str> = functions.iter().take(MOST_PLACES).map(|f| self.subject.name(*f)).collect();
        let more = if functions.len() > MOST_PLACES { " and others" } else { "" };
        format!("{}{more}", names.join(", "))
    }

    /// Functions that belong to a feature because of those around them.
    fn neighbours(&self, features: &mut BTreeMap<u64, BTreeSet<usize>>, direct: &Direct) -> BTreeMap<(u64, usize), String> {
        let mut out = BTreeMap::new();
        let (nothing, alone) = (BTreeSet::new(), BTreeSet::new());
        // Up: it is mostly made of functions of one feature. Something must
        // call it, or the start of the program would belong to one.
        let mut found = Vec::new();
        for f in self.own.iter().filter(|f| !features.contains_key(f) && self.up.contains_key(f)) {
            let below = self.down.get(f).unwrap_or(&nothing);
            let mut count: BTreeMap<usize, usize> = BTreeMap::new();
            below.iter().filter_map(|b| features.get(b)).flatten().for_each(|i| *count.entry(*i).or_default() += 1);
            for (i, n) in count {
                if n >= 2 && 3 * n >= 2 * below.len() {
                    found.push((*f, i));
                }
            }
        }
        for (f, i) in found {
            let below: BTreeSet<u64> = self.down[&f].iter().filter(|b| features.get(b).is_some_and(|x| x.contains(&i))).copied().collect();
            out.insert((f, i), format!("mostly calls functions of this feature: {}", self.names(&below)));
            features.entry(f).or_default().insert(i);
        }
        // Down: only functions of this feature need it. A large function that
        // does one thing of a feature among many others says nothing about the
        // functions that it calls.
        let about = |f: &u64, i: &usize| {
            let shown = direct.get(&(*f, *i)).map_or(1, |s| s.evidence.len());
            self.down.get(f).map_or(0, BTreeSet::len) <= 2 * shown + 2
        };
        let mut left: Vec<u64> = self.own.iter().filter(|f| !features.contains_key(f)).copied().collect();
        loop {
            let mut changed = false;
            left.retain(|f| {
                let above = self.up.get(f).unwrap_or(&nothing);
                let mut shared: Option<BTreeSet<usize>> = None;
                for a in above.iter().filter(|a| *a != f) {
                    let theirs: BTreeSet<usize> = features.get(a).unwrap_or(&alone).iter().filter(|i| about(a, i)).copied().collect();
                    shared = Some(shared.map_or_else(|| theirs.clone(), |s| s.intersection(&theirs).copied().collect()));
                }
                let shared = shared.unwrap_or_default();
                // One caller with several features does not say which.
                if shared.is_empty() || shared.len() > 1 {
                    return true;
                }
                for i in &shared {
                    out.insert((*f, *i), format!("only used by functions of this feature: {}", self.names(above)));
                }
                features.insert(*f, shared);
                changed = true;
                false
            });
            if !changed {
                return out;
            }
        }
    }
}

/// Places where some bytes appear, without overlap.
fn find<'a>(bytes: &'a [u8], wanted: &'a [u8]) -> impl Iterator<Item = usize> + 'a {
    let first = wanted.iter().position(|b| *b != 0).unwrap_or(0);
    let mut at = 0;
    std::iter::from_fn(move || {
        while let Some(i) = bytes.get(at + first..).and_then(|b| b.iter().position(|b| *b == wanted[first])) {
            let start = at + i;
            at = start + 1;
            if bytes[start..].starts_with(wanted) {
                return Some(start);
            }
        }
        None
    })
}

/// Groups the functions of a program that has been decompiled whole.
pub fn features(subject: &Subject) -> Vec<Feature> {
    let own = &subject.own;
    let mut map = Map { subject, own: own.clone(), included: BTreeMap::new(), down: BTreeMap::new(), up: BTreeMap::new() };
    let calls = subject.calls.iter().filter_map(|c| Some((c.from, c.to?)));
    let given = subject.uses.iter().map(|(to, from)| (*from, *to));
    for (from, to) in calls.chain(given).filter(|(a, b)| a != b && own.contains(a) && own.contains(b)).collect::<Vec<_>>() {
        map.down.entry(from).or_default().insert(to);
        map.up.entry(to).or_default().insert(from);
    }
    let inside = included::find(subject, &map.up, &map.down);
    // A library alone is its own code, and so is the program around one.
    let all: usize = inside.iter().map(|i| i.members.len()).sum();
    if all < own.len() && (!subject.library || all * 2 < own.len()) {
        map.included.extend(inside.iter().flat_map(|i| i.members.keys().map(|a| (*a, i.library))));
    }
    map.own.retain(|a| !map.included.contains_key(a));
    let mut direct = Direct::new();
    map.calls(&mut direct);
    map.data(&mut direct);
    map.numbers(&mut direct);
    direct.retain(|(f, _), _| map.own.contains(f));
    // One string is enough only when something else shows the feature.
    let certain: BTreeSet<usize> = direct.iter().filter(|d| d.1.weight >= ENOUGH).map(|d| d.0 .1).collect();
    direct.retain(|(_, i), s| s.weight >= ENOUGH || certain.contains(i));
    let mut features: BTreeMap<u64, BTreeSet<usize>> = BTreeMap::new();
    for (f, i) in direct.keys() {
        features.entry(*f).or_default().insert(*i);
    }
    let deduced = map.neighbours(&mut features, &direct);

    let mut groups: Vec<Feature> = rules().iter().map(|r| Feature { id: r.id.into(), title: r.title.into(), members: Vec::new() }).collect();
    let direct = direct.into_iter().map(|(k, s)| (k, s.evidence, false));
    for ((addr, i), evidence, deduced) in direct.chain(deduced.into_iter().map(|(k, e)| (k, vec![e], true))) {
        groups[i].members.push(Member { addr, evidence, deduced });
    }
    groups.extend(inside.into_iter().map(|i| Feature {
        id: format!("inside-{}", i.library.id),
        title: format!("Library inside: {}", i.library.title),
        members: i.members.into_iter().map(|(addr, e)| Member { addr, evidence: vec![e.text], deduced: e.deduced }).collect(),
    }));
    corrected(subject, &mut groups);
    for g in &mut groups {
        g.members.sort_by_key(|m| (m.deduced, m.addr));
    }
    groups.retain(|g| !g.members.is_empty());
    groups
}

/// Applies what the user decided about features.
fn corrected(subject: &Subject, groups: &mut Vec<Feature>) {
    let project = subject.project;
    for (id, title) in &project.groups {
        if let Some(g) = groups.iter_mut().find(|g| g.id == *id) {
            g.title.clone_from(title);
        }
    }
    // Two groups with the same name are one.
    let mut i = 0;
    while i < groups.len() {
        let same = |g: &Feature| g.title.eq_ignore_ascii_case(&groups[i].title);
        match groups[i + 1..].iter().position(same) {
            Some(other) => {
                let other = groups.remove(i + 1 + other);
                merge(&mut groups[i], other);
            }
            None => i += 1,
        }
    }
    for (addr, title) in &project.features {
        for g in groups.iter_mut() {
            g.members.retain(|m| m.addr != *addr);
        }
        if title == "none" || !subject.names.contains_key(addr) {
            continue;
        }
        let member = Member { addr: *addr, evidence: vec!["chosen in the project".into()], deduced: false };
        match groups.iter_mut().find(|g| g.title.eq_ignore_ascii_case(title) || g.id == *title) {
            Some(g) => g.members.push(member),
            None => groups.push(Feature { id: short(title), title: title.clone(), members: vec![member] }),
        }
    }
}

fn merge(into: &mut Feature, other: Feature) {
    for m in other.members {
        match into.members.iter_mut().find(|n| n.addr == m.addr) {
            Some(n) => {
                n.evidence.extend(m.evidence);
                n.deduced &= m.deduced;
            }
            None => into.members.push(m),
        }
    }
}

/// A name for commands, from a title.
fn short(title: &str) -> String {
    let words = title.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty());
    words.map(str::to_lowercase).collect::<Vec<_>>().join("-")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rules_are_complete() {
        let mut ids = BTreeSet::new();
        for r in rules() {
            assert!(ids.insert(r.id) && !r.title.is_empty() && !r.calls.is_empty(), "{}", r.id);
            assert!(r.tables.iter().all(|t| t.1.len() >= 16) && r.numbers.iter().all(|n| n.1.len() >= 2), "{}", r.id);
            assert!(r.libraries.iter().all(|l| *l == l.to_lowercase()), "{}", r.id);
        }
        // Every line of the file is understood.
        let known = ["feature", "call", "except", "library", "text", "table", "number"];
        let lines = include_str!("rules.txt").lines().filter(|l| !l.is_empty() && !l.starts_with('#'));
        for l in lines {
            assert!(l.split_once(' ').is_some_and(|(k, _)| known.contains(&k)), "{l}");
        }
    }

    #[test]
    fn variants_of_a_name_are_the_same() {
        assert!(variants("__open64").contains(&"open"));
        assert!(variants("CreateFileW").contains(&"CreateFile"));
        assert!(fits("EVP_*", "EVP_EncryptInit") && !fits("open", "openlog"));
    }

    #[test]
    fn tables_are_found_everywhere() {
        let mut bytes = vec![0; 100];
        bytes[40..44].copy_from_slice(&[0, 0, 7, 9]);
        bytes[96..100].copy_from_slice(&[0, 0, 7, 9]);
        assert_eq!(find(&bytes, &[0, 0, 7, 9]).collect::<Vec<_>>(), [40, 96]);
        assert_eq!(find(&bytes[..3], &[0, 0, 7, 9]).count(), 0);
    }
}
