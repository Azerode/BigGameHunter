//! Libraries that the program contains, when no signature knows their
//! functions. Their texts tell which ones are there. Linkers put the functions
//! of a library one after the other, and the calls show those around them.

use super::subject::Subject;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::OnceLock;

/// As in `tools/texts.py`.
const SHORTEST: usize = 12;

/// Different texts of a library that a program uses when it contains it. Others
/// can have copied one or two.
const ENOUGH: usize = 3;

/// The same, out of 100 texts that are known. Programs that do the same work as
/// a library have a few of its texts.
const LEAST: usize = 12;

/// Functions without any text of the library, between two that have one.
const LARGEST_GAP: usize = 80;

#[derive(Debug, PartialEq)]
pub struct Library {
    pub id: &'static str,
    /// The feature that its use shows, or `-`.
    pub feature: &'static str,
    pub title: &'static str,
}

struct Known {
    libraries: Vec<Library>,
    /// The library of each text, by its hash.
    texts: HashMap<u64, usize>,
}

/// A library that is there, with its functions and what shows each of them.
pub struct Included {
    pub library: &'static Library,
    pub members: BTreeMap<u64, Evidence>,
}

pub struct Evidence {
    pub text: String,
    /// Only the functions around it show the library.
    pub deduced: bool,
}

fn known() -> &'static Known {
    static KNOWN: OnceLock<Known> = OnceLock::new();
    KNOWN.get_or_init(|| {
        let mut out = Known { libraries: Vec::new(), texts: HashMap::new() };
        let mut rest: &[u8] = include_bytes!("libraries.bin");
        for line in include_str!("libraries.txt").lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let about = line.split(" | ").next().unwrap_or(line);
            let mut words = about.splitn(3, ' ');
            let (Some(id), Some(feature), Some(title)) = (words.next(), words.next(), words.next()) else { continue };
            let Some((count, after)) = rest.split_first_chunk::<2>() else { break };
            let Some((hashes, after)) = after.split_at_checked(5 * usize::from(u16::from_le_bytes(*count))) else { break };
            rest = after;
            let number = |h: &[u8]| h.iter().rev().fold(0, |v, b| v << 8 | u64::from(*b));
            out.texts.extend(hashes.chunks(5).map(|h| (number(h), out.libraries.len())));
            out.libraries.push(Library { id, feature, title });
        }
        out
    })
}

fn hash(text: &str) -> u64 {
    let value = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |v, b| (v ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
    (value ^ value >> 40) & 0xff_ffff_ffff
}

/// The libraries inside a program. `down` has the functions that each of its
/// functions calls.
pub fn find(subject: &Subject, up: &BTreeMap<u64, BTreeSet<u64>>, down: &BTreeMap<u64, BTreeSet<u64>>) -> Vec<Included> {
    let known = known();
    // By library, its texts and the functions that use them.
    let mut seen: BTreeMap<usize, BTreeMap<u64, BTreeSet<&str>>> = BTreeMap::new();
    for t in subject.texts.iter().filter(|t| t.text.len() >= SHORTEST) {
        let Some(&library) = known.texts.get(&hash(&t.text)) else { continue };
        // Linkers keep a text that is the end of another one only once: a use of
        // its end says nothing.
        for f in super::users(&subject.uses, t.start, t.start + 1).into_iter().filter(|f| subject.own.contains(f)) {
            seen.entry(library).or_default().entry(f).or_default().insert(&t.text);
        }
    }
    seen.retain(|library, all| {
        let found = all.values().flatten().collect::<BTreeSet<_>>().len();
        let of = known.texts.values().filter(|l| *l == library).count();
        found >= ENOUGH && found * 100 >= of * LEAST
    });
    let order: Vec<u64> = subject.own.iter().copied().collect();
    let place: HashMap<u64, usize> = order.iter().enumerate().map(|(i, a)| (*a, i)).collect();
    // A function with texts of several ones belongs to none for sure.
    let mut owner: BTreeMap<usize, usize> = BTreeMap::new();
    for (library, all) in &seen {
        for (f, texts) in all {
            let better = |other: &usize| seen[other].get(f).is_some_and(|t| t.len() >= texts.len());
            if !owner.get(&place[f]).is_some_and(better) {
                owner.insert(place[f], *library);
            }
        }
    }
    let apart = rare(&order);
    // The code of the program itself is often next to its start.
    let start = order.partition_point(|a| *a < subject.entry);
    let bounds = [0, apart.min(start), apart.max(start), order.len()];
    let part = |i: usize| bounds.iter().rposition(|b| *b <= i).unwrap_or(0);
    let mut belongs: BTreeMap<usize, usize> = BTreeMap::new();
    let mut groups: Vec<(usize, Vec<usize>)> = Vec::new();
    for (&at, &library) in &owner {
        match groups.last_mut() {
            Some((l, all)) if *l == library && all.last().is_some_and(|last| at - last <= LARGEST_GAP && part(*last) == part(at)) => all.push(at),
            _ => groups.push((library, vec![at])),
        }
    }
    for (library, all) in groups {
        let texts: BTreeSet<&str> = all.iter().flat_map(|i| &seen[&library][&order[*i]]).copied().collect();
        // A few texts far from the others were copied.
        let found = seen[&library].values().flatten().collect::<BTreeSet<_>>().len();
        if let (Some(first), Some(last), true) = (all.first(), all.last(), texts.len() >= ENOUGH || texts.len() * 4 > found) {
            belongs.extend((*first..=*last).map(|i| (i, library)));
        }
    }
    around(&order, &place, up, down, bounds, &mut belongs);
    let mut out: BTreeMap<usize, Included> = BTreeMap::new();
    for (i, library) in belongs {
        let texts = seen[&library].get(&order[i]);
        let evidence = match texts.and_then(|t| t.first()) {
            Some(t) => {
                let short: String = t.chars().take(60).collect();
                Evidence { text: format!("uses the text {short:?}{}", if short.len() < t.len() { "…" } else { "" }), deduced: false }
            }
            None => Evidence { text: "among the functions of this library, or used by them".into(), deduced: true },
        };
        let library_of = || Included { library: &known.libraries[library], members: BTreeMap::new() };
        out.entry(library).or_insert_with(library_of).members.insert(order[i], evidence);
    }
    out.into_values().collect()
}

/// Compilers put what rarely runs before all the rest, without any space between
/// its pieces, and the other functions at multiples of 16. Returns where these
/// start: a library is in both parts, with the program between them.
fn rare(order: &[u64]) -> usize {
    let round = |a: &u64| a % 16 == 0;
    let after = order.iter().rev().take_while(|a| round(a)).count();
    // Some functions of libraries are written in assembly, without this rule.
    let mut best = (after, order.len() - after);
    let (mut good, mut all) = (0, 0);
    for (i, a) in order.iter().enumerate().rev() {
        all += 1;
        good += usize::from(round(a));
        if good * 20 >= all * 19 && round(a) && good - (all - good) * 5 > best.0 {
            best = (good - (all - good) * 5, i);
        }
    }
    let before = &order[..best.1];
    if before.iter().filter(|a| round(a)).count() * 2 < before.len() && best.0 * 4 > order.len() { best.1 } else { 0 }
}

/// Functions between two of one library that nothing else puts there.
const SMALL_GAP: usize = 8;

/// Adds the functions that those of a library use more than the others do, those
/// next to them that nothing calls and that only use it, and small gaps.
fn around(order: &[u64], place: &HashMap<u64, usize>, up: &BTreeMap<u64, BTreeSet<u64>>, down: &BTreeMap<u64, BTreeSet<u64>>, bounds: [usize; 4], belongs: &mut BTreeMap<usize, usize>) {
    let part = |i: usize| bounds.iter().rposition(|b| *b <= i).unwrap_or(0);
    // The closest library, or the one that uses the function when it is as likely.
    let closest = |i: usize, from: Option<usize>, belongs: &BTreeMap<usize, usize>| {
        let (before, after) = (belongs.range(..i).next_back(), belongs.range(i + 1..).next());
        let sides = [before, after].into_iter().flatten();
        sides.min_by_key(|s| (from != Some(*s.1), s.0.abs_diff(i))).map(|s| *s.1)
    };
    let used = |i: usize| down.get(&order[i]).into_iter().flatten().filter_map(|f| place.get(f).copied());
    // The program can give the library a few functions, such as one for memory.
    let mostly = |i: usize, belongs: &BTreeMap<usize, usize>| {
        let callers = up.get(&order[i]).into_iter().flatten().filter_map(|f| place.get(f));
        let (inside, others): (Vec<&usize>, Vec<&usize>) = callers.partition(|c| belongs.contains_key(c));
        inside.len() > others.len()
    };
    let mut new: Vec<usize> = belongs.keys().copied().collect();
    while !new.is_empty() {
        // Each round starts from the same functions, whatever their order.
        let mut more: BTreeMap<usize, Option<usize>> = BTreeMap::new();
        for i in &new {
            more.extend(used(*i).filter(|u| mostly(*u, belongs)).map(|u| (u, belongs.get(i).copied())));
        }
        for (i, next) in new.iter().flat_map(|i| [(i.wrapping_sub(1), i), (i + 1, i)]).filter(|i| i.0 < order.len() && part(i.0) == part(*i.1)) {
            let mut all = used(i).filter(|u| *u != i).peekable();
            if !up.contains_key(&order[i]) && all.peek().is_some() && all.all(|u| belongs.contains_key(&u)) {
                more.insert(i, belongs.get(next).copied());
            }
        }
        // The linker put them next to the others.
        let near = |i: usize| {
            belongs.range(i.saturating_sub(LARGEST_GAP)..i + LARGEST_GAP).any(|b| part(*b.0) == part(i))
        };
        more.retain(|i, _| !belongs.contains_key(i) && near(*i));
        if more.is_empty() {
            let all: Vec<(usize, usize)> = belongs.iter().map(|b| (*b.0, *b.1)).collect();
            let gaps = all.windows(2).filter(|w| w[0].1 == w[1].1 && w[1].0 - w[0].0 <= SMALL_GAP && part(w[0].0) == part(w[1].0));
            // One that the program calls can be its own.
            let called = |i: usize, gap: &[(usize, usize)]| {
                let mut callers = up.get(&order[i]).into_iter().flatten().filter_map(|f| place.get(f));
                callers.any(|c| !belongs.contains_key(c) && !(gap[0].0..gap[1].0).contains(c))
            };
            let gaps = gaps.filter(|w| !(w[0].0 + 1..w[1].0).any(|i| called(i, w)));
            more.extend(gaps.flat_map(|w| (w[0].0 + 1..w[1].0).map(|i| (i, Some(w[0].1)))));
        }
        let found: Vec<(usize, usize)> = more.iter().filter_map(|(i, from)| Some((*i, closest(*i, *from, belongs)?))).collect();
        belongs.extend(found);
        new = more.into_keys().collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_and_the_texts_agree() {
        let lines = include_str!("libraries.txt").lines().filter(|l| !l.is_empty() && !l.starts_with('#')).count();
        let known = known();
        assert_eq!(known.libraries.len(), lines);
        let features: BTreeSet<&str> = super::super::rules().iter().map(|r| r.id).collect();
        for (i, l) in known.libraries.iter().enumerate() {
            assert!(l.feature == "-" || features.contains(l.feature), "{}", l.id);
            assert!(known.texts.values().filter(|n| **n == i).count() >= ENOUGH, "{}", l.id);
        }
        let of = |t: &str| known.texts.get(&hash(t)).map(|i| known.libraries[*i].id);
        assert_eq!(of("invalid distance too far back"), Some("zlib"));
        assert_eq!(of("malformed database schema (%s)"), Some("sqlite"));
        assert_eq!(of("This text is in no library"), None);
    }
}
