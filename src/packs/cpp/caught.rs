//! Tables that tell which calls are inside a `try`, and what is caught: those
//! of GCC and Clang, and the two formats of Visual C++.

use super::{itanium, microsoft, registered, text};
use crate::exceptions::{Catch, Exceptions, Start, Region};
use crate::image::frames::Cursor;
use crate::image::{Abi, Image, Protected};
use std::collections::HashMap;

/// Damaged tables can say that they are very long.
const MOST: u64 = 100_000;
/// Or lead back to themselves.
const MOST_ACTIONS: usize = 100;

pub fn read(image: &Image) -> Exceptions {
    let (mut out, mut cleaners) = (Vec::new(), Vec::new());
    // The same function handles exceptions in the same way everywhere.
    let mut compressed: HashMap<u64, bool> = HashMap::new();
    for p in &image.protected {
        if image.abi == Abi::X86 && is_plain(image, p.data) {
            out.extend(registered::regions(image, p));
            cleaners.extend(registered::only_for_exceptions(image, p));
            continue;
        }
        if made_by_gcc(image, p) {
            out.extend(gnu(image, p).unwrap_or_default());
            continue;
        }
        let Some(info) = relative(image, p.data) else { continue };
        if is_plain(image, info) {
            out.extend(plain(image, info).unwrap_or_default());
            cleaners.extend(plain_cleaners(image, info).unwrap_or_default());
            continue;
        }
        let compressed = *compressed.entry(p.handler).or_insert_with(|| knows_compressed(image, p.handler));
        if compressed {
            out.extend(packed(image, info, p.start).unwrap_or_default());
            cleaners.extend(packed_cleaners(image, info).unwrap_or_default());
        }
    }
    out.retain(|r| r.start < r.end);
    out.sort_by_key(|r| (r.start, r.end));
    out.dedup_by(|a, b| (a.start, a.end) == (b.start, b.end));
    cleaners.sort_unstable();
    cleaners.dedup();
    cleaners.retain(|a| image.is_code(*a));
    Exceptions { regions: out, cleaners }
}

/// An address counted from the start of the program.
fn relative(image: &Image, at: u64) -> Option<u64> {
    image.read_uint(at, 4).filter(|v| *v != 0).map(|v| image.base.wrapping_add(v))
}

/// Tables of GCC start with how they are written, those of Visual C++ with an
/// address.
fn made_by_gcc(image: &Image, p: &Protected) -> bool {
    if image.format == crate::image::Format::Elf || image.abi == Abi::X86 {
        return true;
    }
    image.read_uint(p.data, 1) == Some(0xff) && matches!(image.read_uint(p.data + 1, 1), Some(0xff | 0 | 3 | 0x1b | 0x9b))
}

fn gnu(image: &Image, p: &Protected) -> Option<Vec<Region>> {
    let mut c = Cursor { image, at: p.data };
    let first = match c.byte()? {
        0xff => p.start,
        encoding => c.encoded(encoding)?,
    };
    let encoding = c.byte()?;
    let types = if encoding == 0xff { None } else { c.uleb().map(|n| c.at.wrapping_add(n)) };
    let sites = c.byte()?;
    let length = c.uleb()?;
    let actions = c.at.checked_add(length)?;
    let mut out = Vec::new();
    while c.at < actions && (out.len() as u64) < MOST {
        let start = p.start.wrapping_add(c.encoded(sites)?);
        let end = start.wrapping_add(c.encoded(sites & 0xf)?);
        let place = c.encoded(sites & 0xf)?;
        let action = c.uleb()?;
        if place == 0 {
            continue;
        }
        let place = first.wrapping_add(place);
        if !image.is_code(place) {
            continue;
        }
        let mut region = Region { start, end, catches: Vec::new(), cleaning: Some(place) };
        let mut at = action.checked_sub(1).map(|a| actions.wrapping_add(a));
        for _ in 0..MOST_ACTIONS {
            let Some(a) = at else { break };
            let mut c = Cursor { image, at: a };
            let number = c.sleb()?;
            let here = c.at;
            let next = c.sleb()?;
            // Negative numbers are what a function promises to throw.
            if let (true, Some(types)) = (number > 0, types) {
                let what = gnu_type(image, types, encoding, number as u64)?;
                let catch = Catch { what, place: Start::Shared { address: place, number: number as u64 } };
                // The same type again, for a `try` around this one.
                if !region.catches.contains(&catch) {
                    region.catches.push(catch);
                }
            }
            at = (next != 0).then(|| here.wrapping_add_signed(next));
        }
        out.push(region);
    }
    Some(out)
}

/// A type in the list that is before `types`: nothing for all of them.
fn gnu_type(image: &Image, types: u64, encoding: u8, number: u64) -> Option<Option<String>> {
    let size = match encoding & 7 {
        0 => image.abi.word().into(),
        2 => 2,
        4 => 8,
        _ => 4,
    };
    let at = types.wrapping_sub(number.checked_mul(size)?);
    let place = Cursor { image, at }.encoded(encoding & 0x7f)?;
    if place == 0 {
        return Some(None);
    }
    let description = if encoding & 0x80 == 0 { place } else {
        if let Some(i) = image.imports.get(&place) {
            return described(&i.name).map(Some);
        }
        image.read_uint(place, image.abi.word().into())?
    };
    gnu_description(image, description).map(Some)
}

fn gnu_description(image: &Image, description: u64) -> Option<String> {
    let imported = |at: u64| image.imports.get(&at).map(|i| i.name.clone());
    let symbol = || image.symbols.iter().chain(&image.exports).find(|s| s.addr == description).map(|s| s.name.clone());
    if let Some(name) = imported(description).or_else(symbol).and_then(|n| described(&n)) {
        return Some(name);
    }
    let word = u64::from(image.abi.word());
    let name = text(image, image.read_uint(description + word, word)?)?;
    itanium::decode_type(name).map(|d| d.full)
}

/// The type of what is thrown, from the description given with it.
pub fn thrown(image: &Image, description: u64) -> Option<String> {
    // Visual C++ gives a list of the types that can catch it. The first one is
    // its own.
    let wide = image.abi != Abi::X86;
    let next = |at: u64| if wide { relative(image, at) } else { image.read_uint(at, 4).filter(|v| *v != 0) };
    let visual = || {
        let types = next(description + 12)?;
        image.read_uint(types, 4).filter(|n| (1..100).contains(n))?;
        visual_type(image, next(next(types + 4)? + 4)?)
    };
    gnu_description(image, description).or_else(visual)
}

/// All the exceptions of the library have one method, after their destructors:
/// the text that says what happened.
pub fn method_of(class: &str, position: u64, image: &Image) -> Option<String> {
    let name = class.trim_end_matches(" const").strip_prefix("std::")?;
    let is_exception = ["exception", "_error", "_failure"].iter().any(|e| name.ends_with(e)) || name.starts_with("bad_");
    // Visual C++ has one destructor in the table, and the others two.
    let method = match (position, image.abi) {
        (2, _) => "_ZNKSt9exception4whatEv",
        (1, Abi::X86) => "?what@exception@std@@UBEPBDXZ",
        (1, _) => "?what@exception@std@@UEBAPEBDXZ",
        _ => return None,
    };
    is_exception.then(|| method.to_string())
}

/// The type that a symbol describes.
fn described(symbol: &str) -> Option<String> {
    let name = symbol.trim_start_matches('_').strip_prefix("ZTI")?;
    itanium::decode_type(name.split('@').next()?).map(|d| d.full)
}

/// A `try` of Visual C++: the states of the calls that it has, and what it
/// catches.
pub struct Try {
    low: i64,
    pub high: i64,
    pub catches: Vec<Catch>,
}

/// What catches the exceptions of a state. Those inside come first.
pub fn catches(tries: &[Try], state: i64) -> Vec<Catch> {
    tries.iter().filter(|t| t.low <= state && state <= t.high).flat_map(|t| t.catches.clone()).take(MOST_ACTIONS).collect()
}

/// The state from each address on.
type States = Vec<(u64, i64)>;

fn join(image: &Image, tries: &[Try], states: &States) -> Vec<Region> {
    // The address where a call returns tells its state, except on ARM64.
    let before = u64::from(image.abi == Abi::Win64);
    let mut out = Vec::new();
    // No function has so many of both.
    if tries.len().saturating_mul(states.len()) as u64 > 100 * MOST {
        return out;
    }
    for (i, &(start, state)) in states.iter().enumerate() {
        let end = states.get(i + 1).map_or_else(|| image.protected.iter().filter(|p| p.start <= start && start <= p.end).map(|p| p.end + 1).next().unwrap_or(start), |n| n.0);
        let catches = catches(tries, state);
        if !catches.is_empty() {
            out.push(Region { start: start - before, end: end.saturating_sub(before), catches, cleaning: None });
        }
    }
    out
}

/// The name in the description of a type, after two addresses.
fn visual_type(image: &Image, description: u64) -> Option<String> {
    let name = text(image, description + 2 * u64::from(image.abi.word()))?;
    microsoft::decode_type(name).map(|d| d.full)
}

fn visual_catch(image: &Image, flags: u64, description: Option<u64>, object: Option<i64>, address: u64, next: Vec<u64>) -> Option<Catch> {
    let what = match description.filter(|_| flags & 0x40 == 0) {
        Some(d) => Some(visual_type(image, d)?),
        None => None,
    };
    image.is_code(address).then_some(Catch { what, place: Start::Apart { address, object, copied: flags & 8 == 0, next } })
}

/// Whether the tables have the older format, which starts with a date.
pub fn is_plain(image: &Image, info: u64) -> bool {
    image.read_uint(info, 4).is_some_and(|m| (0x1993_0520..=0x1993_0522).contains(&(m & 0x1fff_ffff)))
}

/// The list of all the `try` of a function. `address` reads an address, and the
/// description of each `catch` takes `size` bytes.
pub fn tries(image: &Image, info: u64, size: u64, address: &dyn Fn(u64) -> Option<u64>) -> Option<Vec<Try>> {
    let number = |at: u64| image.read_uint(at, 4);
    let state = |at: u64| number(at).map(|v| i64::from(v as u32 as i32));
    let mut tries = Vec::new();
    for i in 0..number(info + 12)?.min(MOST) {
        let at = address(info + 16)? + i * 20;
        let mut catches = Vec::new();
        for j in 0..number(at + 12)?.min(1000) {
            let h = address(at + 16)? + j * size;
            let object = state(h + 8)?;
            catches.extend(visual_catch(image, number(h)?, address(h + 4), (object != 0).then_some(object), address(h + 12)?, Vec::new()));
        }
        tries.push(Try { low: state(at)?, high: state(at + 4)?, catches });
    }
    Some(tries)
}

fn plain(image: &Image, info: u64) -> Option<Vec<Region>> {
    let number = |at: u64| image.read_uint(at, 4);
    let state = |at: u64| number(at).map(|v| i64::from(v as u32 as i32));
    let tries = tries(image, info, 20, &|at| relative(image, at))?;
    if tries.is_empty() {
        return Some(Vec::new());
    }
    let map = relative(image, info + 24)?;
    let states = (0..number(info + 20)?.min(MOST)).map_while(|i| Some((relative(image, map + i * 8)?, state(map + i * 8 + 4)?)));
    Some(join(image, &tries, &states.collect()))
}

/// Functions that destroy the objects of each state.
fn plain_cleaners(image: &Image, info: u64) -> Option<Vec<u64>> {
    let Some(map) = relative(image, info + 8) else { return Some(Vec::new()) };
    Some((0..image.read_uint(info + 4, 4)?.min(MOST)).filter_map(|i| relative(image, map + i * 8 + 4)).collect())
}

fn packed_cleaners(image: &Image, info: u64) -> Option<Vec<u64>> {
    let mut c = Cursor { image, at: info };
    let next = |c: &mut Cursor| c.uint(4).map(|v| image.base.wrapping_add(v));
    let flags = c.byte()?;
    if flags & 8 == 0 {
        return None;
    }
    if flags & 4 != 0 {
        short(&mut c)?;
    }
    c.at = next(&mut c)?;
    let mut out = Vec::new();
    for _ in 0..short(&mut c)?.min(MOST) {
        // The other kinds give the place of an object and its destructor.
        match short(&mut c)? & 3 {
            0 => {}
            3 => out.push(next(&mut c)?),
            _ => {
                next(&mut c)?;
                short(&mut c)?;
            }
        }
    }
    Some(out)
}

/// Whether a function reads the compressed format: it is the one of the runtime,
/// or goes to it.
fn knows_compressed(image: &Image, handler: u64) -> bool {
    use crate::x64::{decode, Operand};
    if image.abi != Abi::Win64 {
        return false;
    }
    let mut queue = vec![(handler, 0)];
    while let Some((mut at, depth)) = queue.pop() {
        for _ in 0..60 {
            let Some(i) = decode(image.bytes_at(at), at, true) else { break };
            if let Some(Operand::Mem(m)) = i.operands.first().filter(|_| matches!(i.name, "jmp" | "call")) {
                if m.rip && image.imports.get(&(m.disp as u64)).is_some_and(|i| i.name == "__CxxFrameHandler4") {
                    return true;
                }
            }
            if let Some(t) = i.target().filter(|_| depth < 2 && matches!(i.name, "jmp" | "call")) {
                queue.push((t, depth + 1));
            }
            if i.stops() {
                break;
            }
            at = i.end();
        }
    }
    false
}

/// A number of 1 to 5 bytes, whose first bits tell how many.
fn short(c: &mut Cursor) -> Option<u64> {
    let first = c.image.read_uint(c.at, 1)?;
    let length = match first & 15 {
        15 => {
            c.at += 1;
            return c.uint(4);
        }
        n => u64::from(n.trailing_ones()) + 1,
    };
    c.uint(length).map(|v| v >> length)
}

fn packed(image: &Image, info: u64, start: u64) -> Option<Vec<Region>> {
    let mut c = Cursor { image, at: info };
    let next = |c: &mut Cursor| c.uint(4).map(|v| image.base.wrapping_add(v));
    let flags = c.byte()?;
    if flags & 4 != 0 {
        short(&mut c)?;
    }
    if flags & 8 != 0 {
        next(&mut c)?;
    }
    let tries = if flags & 16 != 0 { Some(next(&mut c)?) } else { None };
    let map = next(&mut c)?;
    let Some(at) = tries else { return Some(Vec::new()) };
    let mut c = Cursor { image, at };
    let mut tries = Vec::new();
    for _ in 0..short(&mut c)?.min(MOST) {
        let (low, high, _) = (short(&mut c)? as i64, short(&mut c)? as i64, short(&mut c)?);
        let at = next(&mut c)?;
        tries.push(Try { low, high, catches: packed_catches(image, at, start)? });
    }
    let mut states = Vec::new();
    if flags & 2 != 0 {
        // One map for each part of the function.
        let mut c = Cursor { image, at: map };
        for _ in 0..short(&mut c)?.min(1000) {
            let (start, map) = (next(&mut c)?, next(&mut c)?);
            states.push(packed_states(image, map, start)?);
        }
    } else {
        states.push(packed_states(image, map, start)?);
    }
    Some(states.iter().flat_map(|s| join(image, &tries, s)).collect())
}

fn packed_states(image: &Image, map: u64, start: u64) -> Option<States> {
    let mut c = Cursor { image, at: map };
    let (count, mut at) = (short(&mut c)?.min(MOST), start);
    let mut out = Vec::new();
    for _ in 0..count {
        at = at.wrapping_add(short(&mut c)?);
        out.push((at, short(&mut c)? as i64 - 1));
    }
    Some(out)
}

fn packed_catches(image: &Image, at: u64, start: u64) -> Option<Vec<Catch>> {
    let mut c = Cursor { image, at };
    let next = |c: &mut Cursor| c.uint(4).map(|v| image.base.wrapping_add(v));
    let mut out = Vec::new();
    for _ in 0..short(&mut c)?.min(1000) {
        let has = c.byte()?;
        let flags = if has & 1 != 0 { short(&mut c)? } else { 0 };
        let description = if has & 2 != 0 { Some(next(&mut c)?).filter(|d| *d != image.base) } else { None };
        let object = if has & 4 != 0 { Some(short(&mut c)? as i64) } else { None };
        let address = next(&mut c)?;
        let mut after = Vec::new();
        for _ in 0..has >> 4 & 3 {
            after.push(if has & 8 != 0 { next(&mut c)? } else { start.wrapping_add(short(&mut c)?) });
        }
        out.extend(visual_catch(image, flags, description, object.filter(|o| *o != 0), address, after));
    }
    Some(out)
}
