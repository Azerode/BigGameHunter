//! Exceptions of 32-bit programs made by Visual C++. No table says which
//! functions are concerned: each one puts itself in a list when it starts, with
//! the address of its handler, and keeps a number that tells which `try` it is
//! in. The handler gives the tables, which are those of 64-bit programs with
//! whole addresses.

use super::caught::{is_plain, Try};
use crate::exceptions::{Catch, Region, Start};
use crate::image::{Abi, Format, Image, Protected};
use crate::x64::{decode, Insn, Operand, RegClass, RAX, RBP};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Instructions of one function that are followed.
const MOST_STEPS: usize = 50_000;
/// The most bytes before a handler, or before the place where it is given.
const NEAR: u64 = 96;
/// From the place of a function in the list to its frame, for its `catch`.
const TO_FRAME: i64 = 12;

/// The functions that receive exceptions, and the ranges of the functions that
/// only they lead to.
pub fn find(image: &Image) -> (Vec<Protected>, Vec<(u64, u64)>) {
    let (mut out, mut apart) = (Vec::new(), BTreeSet::new());
    if image.format != Format::Pe || image.abi != Abi::X86 {
        return (out, Vec::new());
    }
    let handlers = handlers(image);
    if handlers.is_empty() {
        return (out, Vec::new());
    }
    let mut seen = BTreeSet::new();
    for s in image.sections.iter().filter(|s| s.exec) {
        for (i, bytes) in s.data.windows(10).enumerate() {
            // `push handler`, or a write in the frame with a short or a long distance.
            let (place, skip) = match bytes {
                [0x68, ..] => (-TO_FRAME, 1),
                [0xc7, 0x45, near, ..] => (i64::from(*near as i8) - 4, 3),
                [0xc7, 0x85, a, b, c, d, ..] => (i64::from(i32::from_le_bytes([*a, *b, *c, *d])) - 4, 6),
                _ => continue,
            };
            let given = u64::from(u32::from_le_bytes([bytes[skip], bytes[skip + 1], bytes[skip + 2], bytes[skip + 3]]));
            let at = s.addr + i as u64;
            let Some(data) = tables(image, &handlers, given) else { continue };
            let before = u32::try_from(-(place + TO_FRAME)).ok();
            let (Some(start), Some(before)) = (function(image, at), before) else { continue };
            if !seen.insert(start) {
                continue;
            }
            let mut p = Protected { start, end: at, handler: given, data, frame: Some((RBP, before)) };
            let walk = walk(image, &p);
            p.end = walk.seen.last_key_value().map_or(at, |l| l.0 + 1);
            let cleaners = cleaners(image, data).unwrap_or_default();
            let catches = tries(image, data).unwrap_or_default().into_iter().flat_map(|t| t.catches);
            let catches = catches.filter_map(|c| if let Start::Apart { address, .. } = c.place { Some(address) } else { None });
            // Those of Clang have a frame, and the others are inside the function.
            let framed = catches.filter(|a| image.bytes_at(*a).first() == Some(&0x55));
            apart.extend(framed.chain(cleaners).chain([given]).filter_map(|a| Some((a, end(image, a)?))));
            out.push(p);
        }
    }
    (out, apart.into_iter().collect())
}

/// Where handlers give their tables, and these tables.
fn handlers(image: &Image) -> BTreeMap<u64, u64> {
    let mut out = BTreeMap::new();
    for s in image.sections.iter().filter(|s| s.exec) {
        for (i, bytes) in s.data.windows(6).enumerate() {
            // `mov eax, tables`, then a jump.
            if bytes[0] == 0xb8 && matches!(bytes[5], 0xe9 | 0xff | 0xeb) {
                let data = u64::from(u32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]));
                if is_plain(image, data) {
                    out.insert(s.addr + i as u64, data);
                }
            }
        }
    }
    out
}

fn next(image: &Image, at: u64) -> Option<Insn> {
    decode(image.bytes_at(at), at, false)
}

/// The tables that a handler gives. It can check the frame first.
fn tables(image: &Image, handlers: &BTreeMap<u64, u64>, handler: u64) -> Option<u64> {
    let (&last, &data) = handlers.range(handler..=handler.checked_add(NEAR)?).next()?;
    let mut at = handler;
    while at < last {
        at = next(image, at).filter(|i| !i.stops())?.end();
    }
    (at == last).then_some(data)
}

/// The start of a function, from an instruction near it.
fn function(image: &Image, inside: u64) -> Option<u64> {
    let leads = |start: u64| {
        let mut at = start;
        while at < inside {
            match next(image, at) {
                Some(i) if !i.stops() => at = i.end(),
                _ => return false,
            }
        }
        at == inside
    };
    let starts = |at: &u64| {
        let bytes = image.bytes_at(*at);
        // Some functions move the stack to an exact place before they make their frame.
        [&[0x55, 0x8b, 0xec][..], &[0x55, 0x89, 0xe5], &[0x53, 0x8b, 0xdc]].iter().any(|s| bytes.starts_with(s)) && leads(*at)
    };
    let start = (inside.saturating_sub(NEAR)..inside).rev().find(starts)?;
    // An instruction that does nothing lets others replace the function.
    let patched = start.checked_sub(2).filter(|a| image.bytes_at(*a).starts_with(&[0x8b, 0xff]));
    Some(patched.unwrap_or(start))
}

/// The end of a small function.
fn end(image: &Image, start: u64) -> Option<u64> {
    let mut at = start;
    let mut last = start;
    for _ in 0..MOST_STEPS {
        let i = next(image, at)?;
        if let Some(t) = i.target().filter(|t| i.name == "j" && *t > at && *t - at < 0x10000) {
            last = last.max(t);
        }
        at = i.end();
        if i.stops() && at > last {
            break;
        }
    }
    Some(at)
}

/// What a function does: the state at each instruction, and its calls.
#[derive(Default)]
struct Walk {
    /// Whether the function is still in the list goes with the state.
    seen: BTreeMap<u64, (i64, bool)>,
    /// Each call, and the address after it.
    calls: BTreeSet<(u64, u64)>,
}

/// No `try` has this state.
const OUT: i64 = -1;

fn walk(image: &Image, p: &Protected) -> Walk {
    let mut out = Walk::default();
    let frame = -i64::from(p.frame.map_or(0, |f| f.1));
    let (list, state_at) = (frame - TO_FRAME, frame - 4);
    let mut queue = vec![(p.start, OUT, true)];
    for t in tries(image, p.data).unwrap_or_default() {
        for c in t.catches {
            if let Start::Apart { address, .. } = c.place {
                queue.push((address, t.high + 1, true));
            }
        }
    }
    queue.reverse();
    let mut steps = 0;
    while let Some((mut at, mut state, mut listed)) = queue.pop() {
        let mut given = None;
        while steps < MOST_STEPS && image.is_code(at) {
            // Compilers do not set the state before what never throws. Two ways
            // can then come there with different ones.
            if let Some(&before) = out.seen.get(&at) {
                let both = (if before.0 == state { state } else { OUT }, before.1 && listed);
                if both == before {
                    break;
                }
                (state, listed) = both;
            }
            steps += 1;
            out.seen.insert(at, (state, listed));
            let Some(i) = next(image, at) else { break };
            let in_frame = |o: &Operand, place: i64| matches!(o, Operand::Mem(m) if m.base == Some(RBP) && m.index.is_none() && m.segment.is_none() && m.disp == place);
            match (i.name, &i.operands[..]) {
                ("mov", [to, Operand::Imm(v)]) if in_frame(to, state_at) && listed => {
                    let byte = matches!(to, Operand::Mem(m) if m.size == 1);
                    state = if byte { state.max(0) & !0xff | *v & 0xff } else { i64::from(*v as i32) };
                }
                ("and", [to, Operand::Imm(0)]) if in_frame(to, state_at) && listed => state = 0,
                ("or", [to, Operand::Imm(v)]) if in_frame(to, state_at) && *v as i32 == -1 => state = OUT,
                // Reads the next one of the list to leave it.
                ("mov", [Operand::Reg(_), from]) if in_frame(from, list) => (state, listed) = (OUT, false),
                ("mov", [Operand::Reg(r), Operand::Imm(v)]) if r.num == RAX && r.class == RegClass::Gp => given = Some(*v as u64 & 0xffff_ffff),
                ("call", _) => {
                    given = None;
                    out.calls.insert((at, i.end()));
                }
                _ => {}
            }
            if i.name == "ret" {
                // A `catch` gives the place where the function goes on.
                queue.extend(given.filter(|t| image.is_code(*t)).map(|t| (t, state, listed)));
            }
            if let Some(t) = i.target().filter(|t| matches!(i.name, "j" | "jmp") && t.abs_diff(p.start) < 0x4_0000) {
                queue.push((t, state, listed));
            }
            if i.stops() {
                break;
            }
            at = i.end();
        }
    }
    out
}

/// The calls that can throw inside a `try`.
pub fn regions(image: &Image, p: &Protected) -> Vec<Region> {
    let tries = tries(image, p.data).unwrap_or_default();
    if tries.is_empty() {
        return Vec::new();
    }
    let mut of: HashMap<i64, Vec<Catch>> = HashMap::new();
    let mut out = Vec::new();
    let walk = walk(image, p);
    for (at, end) in &walk.calls {
        let (state, end) = (walk.seen.get(at).filter(|s| s.1).map_or(OUT, |s| s.0), *end);
        let catches = of.entry(state).or_insert_with(|| super::caught::catches(&tries, state));
        if !catches.is_empty() {
            out.push(Region { start: end - 1, end, catches: catches.clone(), cleaning: None });
        }
    }
    out
}

/// What only exceptions lead to: the handler, and what destroys the objects.
pub fn only_for_exceptions(image: &Image, p: &Protected) -> Vec<u64> {
    cleaners(image, p.data).unwrap_or_default().into_iter().chain([p.handler]).collect()
}

fn tries(image: &Image, info: u64) -> Option<Vec<Try>> {
    super::caught::tries(image, info, 16, &|at| image.read_uint(at, 4).filter(|v| *v != 0))
}

/// Functions that destroy the objects of each state.
fn cleaners(image: &Image, info: u64) -> Option<Vec<u64>> {
    let number = |at: u64| image.read_uint(at, 4);
    let map = number(info + 8)?;
    let all = (0..number(info + 4)?.min(100_000)).filter_map(|i| number(map + i * 8 + 4));
    Some(all.filter(|a| image.is_code(*a)).collect())
}
