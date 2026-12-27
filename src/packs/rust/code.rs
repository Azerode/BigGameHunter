//! What the code of each function uses: other functions, places of the source,
//! and texts with their length.

use crate::arm64::{self, Addresses, Op, Source};
use crate::image::{Arch, Image};
use crate::machine::{Insn, Operand};
use crate::x64::RSP;
use std::collections::{BTreeMap, BTreeSet};

/// Longest constant text to look for.
const LONGEST: u64 = 1 << 20;

/// What one function shows.
#[derive(Default)]
pub struct Function {
    pub start: u64,
    pub end: u64,
    /// Functions that it calls, or where it goes at the end.
    pub calls: BTreeSet<u64>,
    /// Addresses that it uses, in the order of the code.
    pub uses: Vec<u64>,
    /// Only goes to another function.
    pub forwards: bool,
}

/// Addresses with the numbers that can be a length.
#[derive(Default)]
pub struct Constants {
    /// In the data, the length comes just after the address.
    sure: BTreeMap<u64, BTreeSet<u64>>,
    /// In the code, it is near.
    near: BTreeMap<u64, BTreeSet<u64>>,
}

/// The functions of a program, from the unwind table. Without one, they are what
/// the code calls.
pub fn limits(image: &Image) -> Vec<(u64, u64)> {
    if !image.unwind.is_empty() {
        let mut all = image.unwind.clone();
        all.sort_unstable();
        all.dedup_by_key(|u| u.0);
        let left = left_out(image, &all);
        all.extend(left);
        all.sort_unstable();
        return all;
    }
    let mut starts = image.entry.into_iter().collect::<BTreeSet<u64>>();
    for s in image.sections.iter().filter(|s| s.exec) {
        let end = s.addr + s.data.len() as u64;
        let mut at = s.addr;
        while at < end {
            let Some(i) = image.instruction(at) else {
                at += 1;
                continue;
            };
            at = i.end();
            starts.extend(i.target().filter(|t| i.name == "call" && image.is_code(*t)));
        }
    }
    let ends = |a: u64| image.section_at(a).map_or(a, |s| s.addr + s.data.len() as u64);
    let next: Vec<u64> = starts.iter().skip(1).copied().chain([u64::MAX]).collect();
    starts.iter().zip(next).map(|(a, n)| (*a, n.min(ends(*a)))).collect()
}

/// Code between the functions of the unwind table. When errors stop the program
/// at once, the `main` of C is not in this table.
fn left_out(image: &Image, all: &[(u64, u64)]) -> Vec<(u64, u64)> {
    const ALIGNMENT: u64 = 16;
    let next = |a: u64| a.checked_next_multiple_of(ALIGNMENT).unwrap_or(u64::MAX);
    let fills = |name: &str| name.starts_with("nop") || matches!(name, "int3" | "add" | "udf");
    let mut out = Vec::new();
    for pair in all.windows(2) {
        let (mut start, limit) = (next(pair[0].1), pair[1].0);
        while start < limit && image.is_code(start) {
            if image.instruction(start).is_none_or(|i| fills(i.name)) {
                break;
            }
            let end = end_of(image, start, limit);
            out.push((start, end));
            start = next(end);
        }
    }
    out
}

/// The functions that the unwind table does not have, and whose address the data
/// or the code has: the methods of a type.
pub fn unlisted(image: &Image, functions: &[Function]) -> Vec<(u64, u64)> {
    let listed: BTreeSet<u64> = image.unwind.iter().map(|u| u.0).collect();
    let mut left: BTreeMap<u64, u64> = functions.iter().filter(|f| !listed.contains(&f.start)).map(|f| (f.start, f.end)).collect();
    let used = functions.iter().flat_map(|f| &f.uses);
    let mut out: Vec<(u64, u64)> = used.filter_map(|a| Some((*a, left.remove(a)?))).collect();
    for s in image.sections.iter().filter(|s| !s.exec) {
        for word in s.data.chunks_exact(image.abi.word().into()) {
            let value = word.iter().rev().fold(0, |v, b| v << 8 | u64::from(*b));
            out.extend(left.remove(&value).map(|end| (value, end)));
        }
    }
    out
}

/// Where a function ends: after the first `ret` or `jmp` that none of its
/// branches goes past.
fn end_of(image: &Image, start: u64, limit: u64) -> u64 {
    let (mut at, mut furthest) = (start, start);
    while at < limit {
        let Some(i) = image.instruction(at) else { return limit };
        at = i.end();
        if i.name != "call" {
            furthest = furthest.max(i.target().filter(|t| (start..limit).contains(t)).unwrap_or(start));
        }
        if matches!(i.name, "ret" | "jmp" | "ud2" | "b" | "br" | "udf") && furthest < at {
            return at;
        }
    }
    limit
}

/// Reads all the functions.
pub fn read(image: &Image, constants: &mut Constants) -> Vec<Function> {
    let limits = limits(image);
    let mut out: Vec<Function> = Vec::new();
    for (n, (start, end)) in limits.iter().enumerate() {
        // Those of a damaged program can overlap.
        let end = limits.get(n + 1).map_or(*end, |next| next.0.min(*end));
        out.push(one(image, *start, end, constants));
    }
    constants.read_data(image);
    out
}

fn one(image: &Image, start: u64, end: u64, constants: &mut Constants) -> Function {
    /// Instructions to look at before and after an address.
    const BEFORE: usize = 5;
    const AFTER: usize = 8;
    let mut f = Function { start, end, ..Function::default() };
    let mut known = Addresses::default();
    let mut addresses: Vec<(usize, u64)> = Vec::new();
    // A program that can be anywhere has no address in its instructions: they
    // are only numbers.
    let fixed = image.arch == Arch::X86 && image.sections.iter().all(|s| s.addr >= 0x1_0000);
    let mut numbers: Vec<(usize, u64)> = Vec::new();
    let mut at = start;
    let mut count = 0;
    while at < end {
        let Some(i) = image.instruction(at) else { break };
        at = i.end();
        if let Some(t) = i.target().filter(|t| *t != start && !(start..end).contains(t)) {
            f.calls.insert(t);
            f.forwards |= count == 0 && i.name == "jmp";
        }
        if let Some(t) = through_table(image, &i) {
            if i.name == "call" && image.is_code(t) {
                f.calls.insert(t);
            } else {
                addresses.push((count, t));
            }
        }
        if i.word != 0 {
            arm(&i, count, &mut known, &mut addresses, &mut numbers);
        } else {
            for o in &i.operands {
                match o {
                    Operand::Imm(v) => {
                        numbers.push((count, *v as u64));
                        addresses.extend(Some((count, *v as u64 & 0xffff_ffff)).filter(|_| fixed));
                    }
                    Operand::Mem(m) if m.base.is_none() && m.index.is_none() => addresses.push((count, m.disp as u64)),
                    _ => {}
                }
            }
        }
        count += 1;
    }
    addresses.retain(|a| image.section_at(a.1).is_some());
    f.uses = addresses.iter().map(|a| a.1).collect();
    numbers.retain(|n| (1..LONGEST).contains(&n.1));
    for (n, a) in addresses.into_iter().filter(|a| is_constant(image, a.1)) {
        let around = numbers.iter().skip_while(|(m, _)| m + BEFORE < n).take_while(|(m, _)| *m <= n + AFTER);
        constants.near.entry(a).or_default().extend(around.map(|n| n.1));
    }
    f
}

/// An address that code of x86 finds from the table of the addresses of other
/// files, whose place it keeps in a register.
fn through_table(image: &Image, i: &Insn) -> Option<u64> {
    /// Smaller distances are parts of a value.
    const NEAR: i64 = 0x100;
    let table = image.got.filter(|_| image.arch == Arch::X86)?;
    let m = i.operands.iter().find_map(|o| if let Operand::Mem(m) = o { Some(m) } else { None })?;
    let place = Some(table.wrapping_add(m.disp as u64) & 0xffff_ffff).filter(|_| m.base.is_some_and(|b| b != RSP) && m.index.is_none())?;
    let slot = image.section_at(place)?.name.starts_with(".got") && i.name != "lea";
    let value = if slot { image.read_uint(place, 4)? } else { place };
    (slot || m.disp.abs() >= NEAR).then_some(value).filter(|v| image.section_at(*v).is_some())
}

fn arm(i: &Insn, n: usize, known: &mut Addresses, addresses: &mut Vec<(usize, u64)>, numbers: &mut Vec<(usize, u64)>) {
    let op = arm64::decode(i.word, i.addr);
    if let Some((_, a)) = known.step(&op, &|_| None).filter(|_| !matches!(op, Op::Address { page: true, .. })) {
        addresses.push((n, a));
    }
    match op {
        Op::Move { value, .. } => numbers.push((n, value)),
        Op::AddSub { flags: true, b: Source::Imm(v), .. } | Op::Logic { b: Source::Imm(v), .. } => numbers.push((n, v)),
        _ => {}
    }
}

/// Whether an address can be the one of a constant.
fn is_constant(image: &Image, a: u64) -> bool {
    image.section_at(a).is_some_and(|s| !s.write && !s.exec)
}

fn is_text(image: &Image, a: u64, n: u64) -> bool {
    let visible = |c: char| !c.is_control() || matches!(c, '\n' | '\t' | '\r' | '\x1b');
    let bytes = image.bytes_at(a).get(..n as usize);
    bytes.and_then(|b| std::str::from_utf8(b).ok()).is_some_and(|t| t.chars().all(visible))
}

impl Constants {
    fn read_data(&mut self, image: &Image) {
        let word = usize::from(image.abi.word());
        for s in image.sections.iter().filter(|s| !s.exec) {
            let value = |b: &[u8]| b.iter().rev().fold(0, |v, b| v << 8 | u64::from(*b));
            let mut words = s.data.chunks_exact(word).map(value).peekable();
            for at in (s.addr..).step_by(word) {
                let Some(a) = words.next() else { break };
                // A program that can be anywhere lists its addresses.
                if !image.pointers.is_empty() && !image.pointers.contains(&at) {
                    continue;
                }
                if words.peek().is_some_and(|n| (1..LONGEST).contains(n)) && is_constant(image, a) {
                    self.sure.entry(a).or_default().extend(words.peek().copied());
                }
            }
        }
    }

    /// Everything that starts somewhere.
    pub fn starts(&self) -> BTreeSet<u64> {
        self.sure.keys().chain(self.near.keys()).copied().collect()
    }

    /// Length of each constant text.
    pub fn texts(&self, image: &Image) -> BTreeMap<u64, u64> {
        let mut out: BTreeMap<u64, u64> = BTreeMap::new();
        for (a, lengths) in &self.sure {
            out.extend(lengths.iter().rev().find(|n| is_text(image, *a, **n)).map(|n| (*a, *n)));
        }
        let starts = self.starts();
        for (a, lengths) in &self.near {
            // No text goes past the start of the next one.
            let room = starts.range(a + 1..).next().map_or(LONGEST, |next| next - a);
            let found = lengths.range(..=room).rev().find(|n| is_text(image, *a, **n)).copied();
            // Those for functions of C end with a zero.
            let ended = || image.c_string(*a).map(|t| t.len() as u64).filter(|n| *n > 2 && is_text(image, *a, *n));
            if let Some(n) = found.or_else(ended) {
                out.entry(*a).or_insert(n);
            }
        }
        out
    }
}
