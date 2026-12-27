//! The programs that pass everything on the stack: those for x86, and those of
//! Go before 1.17. The results come after the parameters.

use super::code::Code;
use super::table::Entry;
use crate::image::{Held, Received, Returned};
use crate::x64::{Insn, Mem, Operand, RSP};
use std::collections::{BTreeMap, BTreeSet};

/// Instructions to look at around a call.
const AROUND: usize = 40;

/// What an instruction does with a place on the stack.
#[derive(Clone, Copy, PartialEq)]
enum Use {
    Write { size: u8, float: bool },
    /// Reads it, or takes its address.
    Other { size: u8, float: bool },
}

/// The places on the stack that an instruction uses, from the stack pointer.
fn uses(i: &Insn) -> Vec<(i64, Use)> {
    let place = |m: &Mem| m.base == Some(RSP) && m.index.is_none() && m.disp >= 0;
    let float = matches!(i.name, "movss" | "movsd") || i.name.starts_with("fst") || i.name.starts_with("fld");
    let written = i.name.starts_with("mov") || i.name.starts_with("fst") || i.name.starts_with("set");
    let one = |(n, o): (usize, &Operand)| match o {
        Operand::Mem(m) if place(m) => {
            let size = m.size;
            Some((m.disp, if n == 0 && written { Use::Write { size, float } } else { Use::Other { size, float } }))
        }
        _ => None,
    };
    i.operands.iter().enumerate().filter_map(one).collect()
}

/// Parameters on the stack, from their place and their size.
pub fn slots(told: &[(u8, u8)], word: u8) -> Vec<Received> {
    joined(told.iter().map(|(at, size)| Received { place: Held::Stack((at / word).into()), size: *size }), word)
}

/// Joins the small parameters that share a slot of the stack: they are one
/// parameter of the size of the slot.
pub fn joined(all: impl Iterator<Item = Received>, word: u8) -> Vec<Received> {
    let mut out: Vec<Received> = Vec::new();
    for p in all {
        match out.last_mut().filter(|last| last.place == p.place && matches!(p.place, Held::Stack(_))) {
            Some(last) => last.size = word,
            None => out.push(p),
        }
    }
    out
}

/// Lists the results between two places, from what is known of some of them.
fn results(from: u64, to: u64, known: &BTreeMap<u64, (u8, bool)>, word: u8) -> Vec<Returned> {
    let mut out = Vec::new();
    let mut at = from;
    while at < to {
        let (size, float) = known.get(&at).copied().unwrap_or((word, false));
        let size = if float { size } else { size.min(word) };
        out.push(Returned { at: at as u16, size, float });
        at += u64::from(size.max(1));
        if !known.contains_key(&at) {
            at = at.next_multiple_of(word.into());
        }
    }
    out
}

impl Code<'_> {
    /// The parameters and the results of a function.
    pub fn on_stack(&self, f: &Entry) -> (Vec<Received>, Vec<Returned>) {
        let word = self.image.abi.word();
        let slot = |at: u64, size: u8| Received { place: Held::Stack(at as usize / usize::from(word)), size };
        let told = f.parameters.as_ref().map(|t| slots(t, word));
        let Some(total) = f.on_stack.map(u64::from) else { return (told.unwrap_or_default(), Vec::new()) };
        let mut written: BTreeMap<u64, (u8, bool)> = BTreeMap::new();
        let mut first_read = BTreeSet::new();
        for (at, what) in self.above_frame(f).into_iter().filter(|u| u.0 < total) {
            match what {
                Use::Write { size, float } => {
                    let old = written.entry(at).or_insert((size, float));
                    *old = (size.max(old.0), float || old.1);
                }
                Use::Other { .. } if !written.contains_key(&at) => _ = first_read.insert(at),
                Use::Other { .. } => {}
            }
        }
        let start = match &f.parameters {
            Some(p) => p.iter().map(|p| u64::from(p.0) + u64::from(p.1)).max().unwrap_or(0),
            // What the function writes before it reads it is a result.
            None => {
                let after = first_read.last().map_or(0, |a| a + 1);
                written.range(after..).next().map_or(total, |w| *w.0)
            }
        };
        let start = start.next_multiple_of(word.into());
        let params = told.unwrap_or_else(|| (0..start / u64::from(word)).map(|n| slot(n * u64::from(word), word)).collect());
        (params, results(start, total, &written, word))
    }

    /// What a function does with the places above its frame, from the first
    /// parameter.
    fn above_frame(&self, f: &Entry) -> Vec<(u64, Use)> {
        let mut frame = i64::from(self.image.abi.word());
        let mut out = Vec::new();
        let mut reserved = false;
        for i in self.instructions(f.start, f.end) {
            if let ("sub", [Operand::Reg(r), Operand::Imm(n)], false) = (i.name, &i.operands[..], reserved) {
                if r.num == RSP {
                    frame += n;
                    reserved = true;
                }
            }
            out.extend(uses(&i).into_iter().filter(|u| u.0 >= frame).map(|(at, u)| ((at - frame) as u64, u)));
        }
        out
    }

    /// What a function reads after its calls through pointers.
    pub fn given(&self, f: &Entry) -> Vec<(u64, Vec<Returned>)> {
        let code = self.instructions(f.start, f.end);
        let through = |i: &Insn| i.name == "call" && i.target().is_none();
        code.iter().enumerate().filter(|(_, i)| through(i)).map(|(n, i)| (i.addr, self.read_after(&code, n))).collect()
    }

    fn read_after(&self, code: &[Insn], call: usize) -> Vec<Returned> {
        let word = self.image.abi.word();
        let ends = |i: &&Insn| i.name != "call" && i.name != "j" && !i.stops();
        let mut passed: BTreeMap<i64, u8> = BTreeMap::new();
        for (at, what) in code[..call].iter().rev().take(AROUND).take_while(ends).flat_map(uses) {
            if let Use::Write { size, .. } = what {
                passed.insert(at, size);
            }
        }
        let mut end = 0;
        while let Some(size) = passed.get(&end) {
            end += i64::from(size.next_multiple_of(word));
        }
        let mut replaced = BTreeSet::new();
        let mut read: BTreeMap<u64, (u8, bool)> = BTreeMap::new();
        for (at, what) in code[call + 1..].iter().take(AROUND).take_while(ends).flat_map(uses) {
            match what {
                Use::Write { .. } => _ = replaced.insert(at),
                Use::Other { size, float } if at >= end && !replaced.contains(&at) && !passed.contains_key(&at) => {
                    read.entry(at as u64).or_insert((size, float));
                }
                Use::Other { .. } => {}
            }
        }
        // They follow each other: what is further is something else.
        let from = end as u64;
        let mut to = from;
        for (at, (size, _)) in &read {
            if *at > to + u64::from(word) {
                break;
            }
            to = at + u64::from(*size);
        }
        results(from, to, &read, word)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An error after a number, then a letter after a whole number.
    #[test]
    fn results_follow_each_other() {
        let places = |from, to, known: &[(u64, (u8, bool))], word| -> Vec<(u16, u8)> {
            results(from, to, &known.iter().copied().collect(), word).iter().map(|r| (r.at, r.size)).collect()
        };
        assert_eq!(places(24, 48, &[(24, (8, false))], 8), [(24, 8), (32, 8), (40, 8)]);
        assert_eq!(places(4, 9, &[(4, (4, false)), (8, (1, false))], 4), [(4, 4), (8, 1)]);
        // A floating point number is larger than an address on x86.
        assert_eq!(places(4, 16, &[(4, (8, true)), (12, (4, false))], 4), [(4, 8), (12, 4)]);
        assert_eq!(places(8, 8, &[], 8), []);
    }

    #[test]
    fn small_parameters_share_a_slot() {
        let list = |told: &[(u8, u8)]| slots(told, 4).iter().map(|p| (p.place, p.size)).collect::<Vec<_>>();
        assert_eq!(list(&[(0, 4), (4, 1), (5, 1), (8, 1)]), [(Held::Stack(0), 4), (Held::Stack(1), 4), (Held::Stack(2), 1)]);
        assert_eq!(list(&[(0, 1), (1, 1), (2, 1), (3, 1)]), [(Held::Stack(0), 4)]);
    }

    #[test]
    fn places_on_the_stack_are_written_or_read() {
        let one = |bytes: &[u8]| uses(&crate::x64::decode(bytes, 0, true).unwrap());
        // mov [rsp+0x20], rax; mov rax, [rsp+0x20]; lea rax, [rsp+8]; mov rax, [rcx]
        assert!(one(&[0x48, 0x89, 0x44, 0x24, 0x20]) == [(32, Use::Write { size: 8, float: false })]);
        assert!(one(&[0x48, 0x8b, 0x44, 0x24, 0x20]) == [(32, Use::Other { size: 8, float: false })]);
        assert!(matches!(one(&[0x48, 0x8d, 0x44, 0x24, 0x08])[..], [(8, Use::Other { .. })]));
        assert!(one(&[0x48, 0x8b, 0x01]).is_empty());
    }
}
