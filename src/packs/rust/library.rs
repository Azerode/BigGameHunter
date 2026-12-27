//! Tells the author's functions from those of the standard library, which every
//! program contains, when no symbol does.

use super::code::Function;
use super::places::{Owner, Place};
use std::collections::{BTreeMap, BTreeSet};

/// The functions of the library. The linker puts it after the code of the
/// author, and it never calls the author by an address. `main` is what the
/// author wrote, when it is known.
pub fn find(functions: &[Function], places: &BTreeMap<u64, Place>, main: Option<u64>) -> BTreeSet<u64> {
    let used = |f: &Function| f.uses.iter().filter_map(|a| places.get(a)).collect::<Vec<_>>();
    let inside: Vec<bool> = functions.iter().map(|f| used(f).iter().any(|p| p.is_inside())).collect();
    let by_start: BTreeMap<u64, usize> = functions.iter().enumerate().map(|(n, f)| (f.start, n)).collect();
    let theirs = |f: &Function| main == Some(f.start) || used(f).iter().any(|p| p.owner() != Owner::Library);
    let author = functions.iter().rposition(theirs);
    let own: Vec<bool> = functions.iter().map(theirs).collect();
    let mut out = match first(functions, &by_start, &inside, author) {
        Some(first) => functions[first..].iter().map(|f| f.start).collect(),
        None => called(functions, &by_start, &inside, &own),
    };
    out.extend(functions.iter().zip(&inside).filter(|f| *f.1).map(|f| f.0.start));
    // Parts that seldom run can be apart, at the start of the program.
    let mut callers: BTreeMap<u64, BTreeSet<u64>> = BTreeMap::new();
    for f in functions {
        f.calls.iter().for_each(|c| _ = callers.entry(*c).or_default().insert(f.start));
    }
    loop {
        let only = |f: &&Function| !out.contains(&f.start) && callers.get(&f.start).is_some_and(|all| all.is_subset(&out));
        let more: Vec<u64> = functions.iter().filter(only).map(|f| f.start).collect();
        if more.is_empty() {
            break;
        }
        out.extend(more);
    }
    // What the compiler makes from the library for the types of the author. Other
    // files of the library are more often copied inside the author's functions.
    for f in functions {
        let places = used(f);
        if !places.is_empty() && places.iter().all(|p| p.is_apart()) {
            out.insert(f.start);
        }
    }
    functions.iter().filter(|f| theirs(f)).for_each(|f| _ = out.remove(&f.start));
    out
}

/// The first function of the library, when all those after are in it too.
fn first(functions: &[Function], by_start: &BTreeMap<u64, usize>, inside: &[bool], author: Option<usize>) -> Option<usize> {
    let total = inside.iter().filter(|i| **i).count();
    // The last function that calls each one, and those that only the ones after
    // a position call: they should be few.
    let mut last: Vec<Option<usize>> = vec![None; functions.len()];
    for (n, f) in functions.iter().enumerate() {
        // The compiler adds a few that only go to the library.
        for c in f.calls.iter().filter_map(|c| by_start.get(c)).filter(|c| !functions[**c].forwards) {
            last[*c] = last[*c].max(Some(n));
        }
    }
    let mut below: BTreeMap<usize, usize> = BTreeMap::new();
    let mut back = 0;
    let mut before = inside.iter().take(1).filter(|i| **i).count();
    let mut best: Option<(usize, usize)> = None;
    for n in 1..functions.len() {
        if let Some(caller) = last[n - 1].filter(|c| *c >= n) {
            back += 1;
            *below.entry(caller).or_default() += 1;
        }
        back -= below.remove(&(n - 1)).unwrap_or(0);
        // A few parts of the library can come first.
        let most = before * 100 <= total * 15;
        if most && author.is_none_or(|a| n > a) && best.is_none_or(|b| back <= b.1) {
            best = Some((n, back));
        }
        before += usize::from(inside[n]);
    }
    best.filter(|_| author.is_some() && total > 0).map(|b| b.0)
}

/// Without such an order, what the functions that are surely in the library
/// call, one after the other.
fn called(functions: &[Function], by_start: &BTreeMap<u64, usize>, inside: &[bool], own: &[bool]) -> BTreeSet<u64> {
    let mut queue: Vec<usize> = (0..functions.len()).filter(|n| inside[*n] && !own[*n]).collect();
    let mut seen: BTreeSet<usize> = queue.iter().copied().collect();
    while let Some(n) = queue.pop() {
        queue.extend(functions[n].calls.iter().filter_map(|c| by_start.get(c)).copied().filter(|c| !own[*c] && seen.insert(*c)));
    }
    seen.into_iter().map(|n| functions[n].start).collect()
}
