//! Finds the functions of a program that signatures describe.

use super::{hash, weight, Change, Kind, Set, Signature, START};
use crate::image::{Arch, Format, Image};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

#[derive(Debug, Default)]
pub struct Recognised {
    /// Name of each function, and the library it comes from. A program can have
    /// its own version of a function that a library calls.
    pub names: BTreeMap<u64, (String, Option<usize>)>,
    /// Variables of the libraries.
    pub data: BTreeMap<u64, String>,
}

/// Shorter functions prove nothing alone: programs have the same ones. They are
/// recognised between library functions, or when one of these calls them.
const SURE: usize = 40;
/// Still shorter ones, such as a single jump, prove nothing even there.
const SOME: usize = 12;
/// Functions looked at on each side, and those that must come from a library.
const AROUND: usize = 4;
const KNOWN: usize = 2;

/// Address that a changed place of a function leads to.
fn follow(image: &Image, function: u64, c: &Change) -> Option<u64> {
    let place = function + u64::from(c.at) + u64::from(c.field);
    let word = |at| image.read_uint(at, image.abi.word().into());
    let relative = || {
        let distance = image.read_uint(place, 4)? as u32 as i32;
        let end = place.wrapping_add(4).wrapping_add(i64::from(distance) as u64);
        Some(if image.arch == Arch::X86 { end & 0xffff_ffff } else { end })
    };
    match c.kind {
        Kind::Relative => relative(),
        Kind::Absolute => {
            let size = if c.size == 8 { 8 } else { 4 };
            image.read_uint(place, size)
        }
        Kind::Branch => {
            let w = image.read_uint(place, 4)? as u32;
            Some(place.wrapping_add((i64::from((w << 6) as i32 >> 6) * 4) as u64))
        }
        Kind::Table => match image.read_uint(place - 2, 2)? as u16 {
            // lea: the linker replaced the read of the table.
            x if x & 0xff == 0x8d => relative(),
            x if x & 0xff == 0x8b || x & 0xff == 0xff => word(relative()?),
            // mov register, address
            x if x & 0xff == 0xc7 => image.read_uint(place, 4),
            // A prefix, then call or jmp.
            x if matches!(x >> 8, 0xe8 | 0xe9) => relative(),
            _ => None,
        },
        Kind::Other => None,
    }
}

/// Places in a section that a call may lead to, among them wrong ones.
pub(super) fn called<'a>(image: &'a Image, section: u64, code: &'a [u8]) -> impl Iterator<Item = u64> + 'a {
    let arm64 = image.arch == Arch::Arm64;
    let call = move |at: &usize| if arm64 { at % 4 == 0 && code.get(at + 3).is_some_and(|b| b >> 2 == 0x25) } else { code[*at] == 0xe8 };
    let (skip, kind) = if arm64 { (0, Kind::Branch) } else { (1, Kind::Relative) };
    let target = move |at: usize| follow(image, section + at as u64, &Change { at: skip, size: 4, field: 0, kind, to: None });
    (0..code.len()).filter(call).filter_map(target).filter(|&to| image.is_code(to))
}

/// Where a function goes when it is only a jump. Linkers make such functions to
/// replace a part of a program without moving the others.
fn jump(image: &Image, addr: u64) -> Option<u64> {
    let code = image.bytes_at(addr);
    let step = |at, kind| follow(image, addr, &Change { at, size: 4, field: 0, kind, to: None });
    let to = match image.arch {
        Arch::Arm64 => (code.get(3)? >> 2 == 5).then(|| step(0, Kind::Branch))?,
        _ => (code.first()? == &0xe9).then(|| step(1, Kind::Relative))?,
    };
    to.filter(|&t| image.is_code(t))
}

struct Candidate<'a> {
    signature: &'a Signature,
    set: usize,
    weight: usize,
    /// Named targets, once found in the program.
    leads: Vec<(u64, &'a str)>,
}

/// Recognises some of the functions that start at the given places.
pub fn search(image: &Image, sets: &[Set], starts: &[u64]) -> Recognised {
    let candidates = candidates(image, sets, starts);
    let mut described: HashSet<(usize, &str)> = HashSet::new();
    for (i, set) in sets.iter().enumerate() {
        described.extend(set.signatures.iter().map(|s| (i, s.name.as_str())));
    }
    let starts: BTreeSet<u64> = starts.iter().copied().collect();
    let order: Vec<u64> = starts.iter().copied().collect();
    // Names given so far, and the library of those that come from one.
    let mut names: HashMap<u64, (&str, Option<usize>)> = HashMap::new();
    let mut accepted: BTreeMap<u64, &Candidate> = BTreeMap::new();
    for _ in 0..12 {
        let mut next: BTreeMap<u64, &Candidate> = BTreeMap::new();
        let between = |addr: u64| {
            let Ok(i) = order.binary_search(&addr) else { return false };
            let count = |part: &[u64]| part.iter().filter(|a| accepted.contains_key(a)).count();
            count(&order[i.saturating_sub(AROUND)..i]) >= KNOWN && count(&order[i + 1..(i + 1 + AROUND).min(order.len())]) >= KNOWN
        };
        for (&addr, list) in &candidates {
            // How well what each candidate leads to agrees with the rest.
            let mut scored: Vec<(i64, &Candidate)> = Vec::new();
            for c in list {
                let (mut agree, mut differ) = (0, 0);
                // Every function of x86 starts with a call to one of these.
                for &(to, name) in c.leads.iter().filter(|l| !l.1.contains(".get_pc_thunk.")) {
                    let own = candidates.get(&to);
                    match names.get(&to) {
                        Some((n, _)) if *n == name => agree += 2,
                        Some(_) => differ += 1,
                        None if own.is_some_and(|o| o.iter().any(|o| o.signature.name == name)) => agree += 1,
                        // It should look like its own signature.
                        None if starts.contains(&to) && described.contains(&(c.set, name)) => differ += 1,
                        None => {}
                    }
                }
                let called = names.get(&addr).is_some_and(|(n, _)| *n == c.signature.name);
                let certain = called || c.weight >= SURE || (c.weight >= SOME || agree > 0) && between(addr);
                if certain && differ * 4 <= agree {
                    scored.push((agree as i64 - 3 * differ as i64 + 20 * i64::from(called), c));
                }
            }
            let Some(best) = scored.iter().map(|s| s.0).max() else { continue };
            let mut first = scored.iter().filter(|s| s.0 == best).map(|s| s.1);
            if let Some(c) = first.next() {
                if first.all(|o| o.signature.name == c.signature.name) {
                    next.insert(addr, c);
                }
            }
        }
        // What recognised functions lead to has the name they use.
        let mut votes: BTreeMap<u64, BTreeMap<&str, (usize, usize)>> = BTreeMap::new();
        for c in next.values() {
            for &(to, name) in &c.leads {
                votes.entry(to).or_default().entry(name).or_insert((0, c.set)).0 += 1;
            }
        }
        let mut now: HashMap<u64, (&str, Option<usize>)> = HashMap::new();
        for (&to, list) in &votes {
            let Some((name, (count, set))) = list.iter().max_by_key(|v| v.1 .0) else { continue };
            let total: usize = list.values().map(|v| v.0).sum();
            // A program can have its own version of a library function.
            let replaced = starts.contains(&to)
                && !is_step(image, to)
                && described.contains(&(*set, *name))
                && !candidates.get(&to).is_some_and(|o| o.iter().any(|o| o.signature.name == *name));
            if count * 3 >= total * 2 {
                now.entry(to).or_insert((name, Some(*set).filter(|_| !replaced)));
            }
        }
        for (&addr, c) in &next {
            now.entry(addr).or_insert((&c.signature.name, Some(c.set)));
        }
        let same = now == names && next.len() == accepted.len();
        names = now;
        accepted = next;
        if same {
            break;
        }
    }
    let mut out = Recognised::default();
    for (addr, (name, set)) in names {
        if image.is_code(addr) {
            out.names.insert(addr, (name.to_string(), set));
        } else {
            out.data.insert(addr, name.to_string());
        }
    }
    out
}

/// Whether a function only jumps to an address read from memory. Static programs
/// choose the version of some functions when they start, and call them so.
fn is_step(image: &Image, addr: u64) -> bool {
    let code = image.bytes_at(addr);
    match image.arch {
        Arch::Arm64 => {
            // adrp x16; ldr x17; add x16; br x17
            let last = code.get(12..16).map_or(0, |w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]));
            last == 0xd61f_0220
        }
        _ => {
            let code = code.strip_prefix(&[0xf3, 0x0f, 0x1e]).and_then(|c| c.get(1..)).unwrap_or(code);
            let code = code.strip_prefix(&[0xf2]).unwrap_or(code);
            code.first() == Some(&0xff) && matches!(code.get(1), Some(0x25 | 0xa3))
        }
    }
}

/// Signatures whose bytes are those of each function.
fn candidates<'a>(image: &Image, sets: &'a [Set], starts: &[u64]) -> BTreeMap<u64, Vec<Candidate<'a>>> {
    // The changes in the first bytes decide which hash finds a signature.
    type Shape = Vec<(u32, u8)>;
    let shape = |s: &Signature| -> Shape {
        let first = s.changes.iter().take_while(|c| (c.at as usize) < START);
        first.map(|c| (c.at, c.size)).chain([(s.length.min(START as u32), 0)]).collect()
    };
    let mut index: HashMap<Shape, HashMap<u32, Vec<(usize, &Signature)>>> = HashMap::new();
    for (i, set) in sets.iter().enumerate() {
        for s in &set.signatures {
            index.entry(shape(s)).or_default().entry(s.start).or_default().push((i, s));
        }
    }
    let known: HashSet<u64> = starts.iter().copied().collect();
    // Functions reached only by a jump, and that jump.
    let jumps: HashMap<u64, u64> =
        starts.iter().filter_map(|&a| Some((jump(image, a)?, a))).filter(|j| !known.contains(&j.0)).collect();
    // Incremental linking for Windows makes them for every function.
    let windows = image.format == Format::Pe;
    let bodies: HashMap<u64, u64> = jumps.iter().map(|(&to, &from)| (from, to)).collect();
    // Many functions of x86 start alike. What they lead to rules most of them
    // out faster than their hash. Places just outside the program are possible,
    // and zero stands for a missing function.
    let first = image.sections.iter().map(|s| s.addr).min().unwrap_or(0).saturating_sub(0x1_0000);
    let last = image.sections.iter().map(|s| s.addr.saturating_add(s.size)).max().unwrap_or(0).saturating_add(0x1_0000);
    let possible = |start: u64, s: &Signature| {
        let places = s.changes.iter().filter(|c| c.kind == Kind::Relative);
        places.take(8).all(|c| follow(image, start, c).is_some_and(|to| to == 0 || (first..last).contains(&to)))
    };
    let mut out = BTreeMap::new();
    for &addr in starts {
        let start = bodies.get(&addr).copied().unwrap_or(addr);
        let code = image.bytes_at(start);
        let mut found: Vec<Candidate> = Vec::new();
        for (shape, signatures) in &index {
            let length = shape.last().map_or(0, |l| l.0 as usize);
            let Some(first) = code.get(..length) else { continue };
            let changes: Vec<Change> = shape
                .iter()
                .map(|&(at, size)| Change { at, size, field: 0, kind: Kind::Other, to: None })
                .collect();
            for &(set, s) in signatures.get(&(hash(first, &changes[..changes.len() - 1]) as u32)).into_iter().flatten() {
                let Some(body) = code.get(..s.length as usize) else { continue };
                if !possible(start, s) || hash(body, &s.changes) != s.hash {
                    continue;
                }
                let lead = |c: &'a Change| {
                    let to = follow(image, start, c)?;
                    let passed = || jump(image, to).filter(|t| (windows || !known.contains(&to)) && known.contains(t));
                    Some((jumps.get(&to).copied().or_else(passed).unwrap_or(to), c.to.as_deref()?))
                };
                let leads: Vec<(u64, &str)> = s.changes.iter().filter_map(lead).collect();
                found.push(Candidate { signature: s, set, weight: weight(s.length, &s.changes), leads });
            }
        }
        if !found.is_empty() {
            out.insert(addr, found);
        }
    }
    out
}
