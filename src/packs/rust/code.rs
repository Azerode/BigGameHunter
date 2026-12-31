//! What the code of each function uses: other functions, places of the source,
//! and texts with their length.

use super::format;
use crate::arm64::{self, Addresses, Op, Source};
use crate::image::{Abi, Arch, Image};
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
    /// The numbers in the register after the one of the address, for functions
    /// that receive or return both.
    next: BTreeMap<u64, Vec<u64>>,
    /// The functions that the code calls just after.
    given: BTreeMap<u64, BTreeSet<u64>>,
    /// Data that is not constant before the program starts, but that the program
    /// does not change either.
    pub tables: BTreeSet<u64>,
    /// The nearest odd numbers in the code.
    odd: BTreeMap<u64, BTreeSet<u64>>,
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
    let fixed = (image.arch == Arch::X86 || image.pointers.is_empty()) && image.sections.iter().all(|s| s.addr >= 0x1_0000);
    let mut numbers: Vec<(usize, u64)> = Vec::new();
    // Those through a pointer reach nothing that is known.
    let mut calls: Vec<(usize, Option<u64>)> = Vec::new();
    // Calls and jumps.
    let mut breaks: Vec<usize> = Vec::new();
    // What x86 code gives through the stack: a number, or a register.
    let mut pushes: Vec<(usize, Option<u64>, Option<u8>)> = Vec::new();
    // The register that each instruction sets.
    let mut targets: BTreeMap<usize, u8> = BTreeMap::new();
    let mut at = start;
    let mut count = 0;
    while at < end {
        let Some(i) = image.instruction(at) else { break };
        at = i.end();
        targets.extend(target(&i).map(|r| (count, r)));
        if matches!(i.name, "call" | "jmp") {
            calls.push((count, i.target().or_else(|| kept_target(image, &i))));
        }
        match i.operands.first().filter(|_| i.name == "push") {
            Some(Operand::Imm(v)) => pushes.push((count, Some(*v as u64), None)),
            Some(Operand::Reg(r)) => pushes.push((count, None, Some(r.num))),
            Some(_) => pushes.push((count, None, None)),
            None => {}
        }
        if matches!(i.name, "call" | "jmp" | "j" | "ret") {
            breaks.push(count);
        }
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
    constants.tables.extend(addresses.iter().map(|a| a.1).filter(|a| can_be_table(image, *a)));
    f.uses = addresses.iter().map(|a| a.1).collect();
    numbers.retain(|n| (1..LONGEST).contains(&n.1));
    for (n, a) in addresses.into_iter().filter(|a| is_constant(image, a.1)) {
        let around = numbers.iter().skip_while(|(m, _)| m + BEFORE < n).take_while(|(m, _)| *m <= n + AFTER);
        constants.odd.entry(a).or_default().extend(around.clone().filter(|m| m.1 % 2 == 1).min_by_key(|m| m.0.abs_diff(n)).map(|m| m.1));
        constants.near.entry(a).or_default().extend(around.map(|n| n.1));
        let place = targets.get(&n).and_then(|r| after(image.abi, *r));
        // Both are for the same call.
        let next = breaks.partition_point(|b| *b < n);
        let same = next.checked_sub(1).map_or(0, |b| breaks[b])..=breaks.get(next).copied().unwrap_or(count);
        let given = numbers.iter().filter(|(m, _)| same.contains(m) && m.abs_diff(n) <= AFTER && place.is_some_and(|p| targets.get(m) == Some(&p)));
        // What comes next is pushed before.
        let own = |p: &(usize, Option<u64>, Option<u8>)| p.0 == n || p.0 > n && p.2.is_some() && p.2 == targets.get(&n).copied();
        let pushed = pushes.iter().position(own).filter(|k| same.contains(&pushes[*k].0)).and_then(|k| pushes[k.checked_sub(1)?].1);
        let given = given.min_by_key(|g| g.0.abs_diff(n)).map(|g| g.1).or(pushed);
        constants.next.entry(a).or_default().extend(given);
        let next = calls.get(calls.partition_point(|c| c.0 <= n)).filter(|c| c.0 <= n + AFTER);
        constants.given.entry(a).or_default().extend(next.and_then(|c| c.1));
    }
    f
}

/// The function that a call reaches through a place that never changes.
pub fn kept_target(image: &Image, i: &Insn) -> Option<u64> {
    let Some(Operand::Mem(m)) = i.operands.first().filter(|_| i.word == 0) else { return None };
    let place = Some(m.disp as u64).filter(|a| m.rip && image.is_kept(*a))?;
    image.read_uint(place, image.abi.word().into()).filter(|t| image.is_code(*t))
}

/// The register that an instruction gives a value.
fn target(i: &Insn) -> Option<u8> {
    if i.word != 0 {
        return arm64::written(&arm64::decode(i.word, i.addr)).first().copied();
    }
    match i.operands.first() {
        Some(Operand::Reg(r)) if matches!(i.name, "mov" | "lea") => Some(r.num),
        _ => None,
    }
}

/// The register for what comes after the value of a register, in the parameters
/// or in the results.
fn after(abi: Abi, register: u8) -> Option<u8> {
    let order: &[u8] = match abi {
        Abi::SysV => &[7, 6, 2, 1, 8, 9],
        Abi::Win64 => &[1, 2, 8, 9],
        Abi::Arm64 | Abi::WinArm64 => &[0, 1, 2, 3, 4, 5, 6, 7],
        _ => return None,
    };
    let place = order.iter().position(|r| *r == register);
    // `rax` and `rdx` have the two results on x64.
    place.map_or((register == 0).then_some(2), |n| order.get(n + 1).copied())
}

/// An address that code of x86 finds from the table of the addresses of other
/// files, whose place it keeps in a register.
fn through_table(image: &Image, i: &Insn) -> Option<u64> {
    /// Smaller distances are parts of a value.
    const NEAR: i64 = 0x100;
    let table = image.got.filter(|_| image.arch == Arch::X86)?;
    let m = i.operands.iter().find_map(|o| if let Operand::Mem(m) = o { Some(m) } else { None })?;
    let place = Some(table.wrapping_add(m.disp as u64) & 0xffff_ffff).filter(|_| m.base.is_some_and(|b| b != RSP))?;
    let slot = image.section_at(place)?.name.starts_with(".got") && i.name != "lea";
    // Only the tables of the jumps have an index.
    if m.index.is_some() && (slot || i.name != "mov" || m.size != 4) {
        return None;
    }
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

/// Whether an address can be the one of a table of functions.
fn can_be_table(image: &Image, a: u64) -> bool {
    let (start, end) = image.settled;
    is_constant(image, a) || (start..end).contains(&a) && image.section_at(a).is_some_and(|s| !s.exec)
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
                self.tables.extend(Some(a).filter(|a| can_be_table(image, *a)));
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

    /// The text at an address, whose length is near in the code.
    fn text(&self, image: &Image, a: u64) -> Option<u64> {
        // No text goes past the start of the next one.
        let next = self.near.range(a + 1..).next().map(|n| *n.0).into_iter().chain(self.sure.range(a + 1..).next().map(|n| *n.0)).min();
        let room = next.map_or(LONGEST, |next| next - a);
        let mut votes: BTreeMap<u64, usize> = BTreeMap::new();
        // One text can start inside another one, when the register tells the length.
        // For functions that nothing tells, twice the length of the whole text and
        // one more is no length.
        let given = self.next.get(&a).into_iter().flatten().map(|n| if *n == 2 * room + 1 { room } else { *n });
        given.filter(|n| is_text(image, a, *n)).for_each(|n| *votes.entry(n).or_default() += 1);
        let fits = |n: &&u64| **n <= room && is_text(image, a, **n);
        let given = votes.into_iter().max_by_key(|v| (v.1, v.0)).map(|v| v.0);
        given.or_else(|| self.near.get(&a)?.iter().rev().find(fits).copied())
    }

    /// The length of a text without any place for a function that takes them too.
    /// It then receives twice this length, and one more.
    fn doubled(&self, image: &Image, a: u64) -> Option<u64> {
        let given = self.next.get(&a).into_iter().flatten().filter(|n| *n % 2 == 1);
        given.chain(self.odd.get(&a)?).map(|n| n / 2).filter(|n| *n > 0).find(|n| is_text(image, a, *n))
    }

    /// The functions that receive the texts of `format!` and `println!`.
    fn writers(&self, image: &Image, formats: &BTreeMap<u64, String>) -> BTreeSet<u64> {
        let mut votes: BTreeMap<u64, (usize, usize)> = BTreeMap::new();
        for (a, functions) in self.given.iter().filter(|g| !self.sure.contains_key(g.0)) {
            let format = formats.contains_key(a);
            let text = !format && self.text(image, *a).is_some() && self.doubled(image, *a).is_none();
            for f in functions {
                let (yes, no) = votes.entry(*f).or_default();
                *yes += usize::from(format);
                *no += usize::from(text);
            }
        }
        votes.into_iter().filter(|(_, (yes, no))| yes > no).map(|v| v.0).collect()
    }

    /// The functions that receive a text with its length, in two registers.
    pub fn receivers(&self, lengths: &BTreeMap<u64, u64>) -> BTreeSet<u64> {
        let both = |a: &u64| self.next.get(a).zip(lengths.get(a)).is_some_and(|(n, length)| n.contains(length));
        self.given.iter().filter(|g| both(g.0)).flat_map(|g| g.1).copied().collect()
    }

    /// The texts of `format!` and `println!`, with places for their values, then
    /// the length of the others.
    pub fn texts(&self, image: &Image) -> (BTreeMap<u64, String>, BTreeMap<u64, u64>) {
        let all = self.near.keys().filter(|a| !self.sure.contains_key(a));
        let mut formats: BTreeMap<u64, String> = all.filter_map(|a| Some((*a, format::read(image.bytes_at(*a))?))).collect();
        let writers = self.writers(image, &formats);
        let written = |a: &u64| self.given.get(a).is_some_and(|g| !g.is_disjoint(&writers));
        // Some texts also look like the start of such a list.
        formats.retain(|a, _| written(a) || self.text(image, *a).is_none());
        let mut out: BTreeMap<u64, u64> = BTreeMap::new();
        for (a, lengths) in &self.sure {
            out.extend(lengths.iter().rev().find(|n| is_text(image, *a, **n)).map(|n| (*a, *n)));
        }
        for a in self.near.keys().filter(|a| !formats.contains_key(a)) {
            let doubled = self.doubled(image, *a).filter(|_| written(a));
            // Those for functions of C end with a zero.
            let ended = || image.c_string(*a).map(|t| t.len() as u64).filter(|n| *n > 2 && is_text(image, *a, *n));
            if let Some(n) = doubled.or_else(|| self.text(image, *a)).or_else(ended) {
                out.entry(*a).or_insert(n);
            }
        }
        (formats, out)
    }
}
