//! Control Flow Guard of Windows. Compilers then add a check before each call
//! through a pointer. The check hides where the pointer comes from, so it is
//! taken out:
//!
//! - On x64, `call [dispatch]` checks the address in `rax` and goes there. The
//!   file has the address of a function that only does `jmp rax`, which Windows
//!   replaces.
//! - On x86 and ARM64, `call [check]` comes before the call itself. The file has
//!   the address of a function that does nothing. Other programs can have such functions, so
//!   this one is only for those that say that they use the guard.

use crate::arm64::{self, Access, Address, Op, Source};
use crate::image::{Abi, Arch, Format, Image};
use crate::machine::{Insn, Operand, Reg, RegClass};
use std::collections::BTreeMap;

/// A call or a jump that goes through a check.
#[derive(Debug, Clone)]
pub struct Guarded {
    /// The instruction of the program.
    pub written: Insn,
    /// The function that makes the check.
    pub check: u64,
    /// It also calls the function, instead of only making the check.
    pub goes_there: bool,
}

/// `jmp rax`
const JUMP: &[u8] = &[0xff, 0xe0];
/// `ret` and `ret 0`
const RETURNS: [&[u8]; 2] = [&[0xc3], &[0xc2, 0, 0]];
/// `ret` and `nop` of ARM64.
const RETURN_ARM64: u64 = 0xd65f_03c0;
const NOP_ARM64: u32 = 0xd503_201f;

/// What a call or a jump does without the check, when it goes through one.
/// `code` has the instructions before it.
pub fn without_check(image: &Image, code: &BTreeMap<u64, Insn>, insn: &Insn) -> Option<(Insn, Guarded)> {
    if image.format != Format::Pe || !matches!(insn.name, "call" | "jmp") {
        return None;
    }
    let check = if image.arch == Arch::Arm64 { check_arm64(image, code, insn)? } else { check_intel(image, code, insn)? };
    let guarded = |goes_there| Guarded { written: insn.clone(), check, goes_there };
    let nothing = |word| Insn { name: "nop", operands: Vec::new(), word, ..insn.clone() };
    if image.arch == Arch::Arm64 {
        let returns = image.guarded && image.read_uint(check, 4) == Some(RETURN_ARM64);
        return (returns && insn.name == "call").then(|| (nothing(NOP_ARM64), guarded(false)));
    }
    let bytes = image.bytes_at(check);
    if image.abi == Abi::Win64 && bytes.starts_with(JUMP) {
        let pointer = Operand::Reg(Reg { class: RegClass::Gp, num: 0, size: 8 });
        return Some((Insn { operands: vec![pointer], ..insn.clone() }, guarded(true)));
    }
    let through = !matches!(insn.operands.first(), Some(Operand::Target(_)));
    let returns = image.guarded && through && insn.name == "call" && RETURNS.iter().any(|r| bytes.starts_with(r));
    returns.then(|| (nothing(insn.word), guarded(false)))
}

/// The function whose address a place of the file has, when the program does not
/// change it.
fn fixed(image: &Image, place: u64) -> Option<u64> {
    let kept = image.section_at(place).is_some_and(|s| !s.write) && !image.imports.contains_key(&place);
    image.read_uint(place, image.abi.word().into()).filter(|a| kept && image.is_code(*a))
}

/// The last instruction before an address that changes a register, in the order
/// of the file. Compilers can read the address of the check long before.
fn writer<'a>(code: &'a BTreeMap<u64, Insn>, before: u64, writes: &dyn Fn(&Insn) -> bool) -> Option<&'a Insn> {
    const FAR: usize = 2000;
    code.range(..before).rev().take(FAR).map(|i| i.1).find(|i| writes(i))
}

fn check_intel(image: &Image, code: &BTreeMap<u64, Insn>, insn: &Insn) -> Option<u64> {
    match insn.operands.first()? {
        Operand::Target(t) => Some(*t),
        Operand::Mem(m) if m.base.is_none() && m.index.is_none() && m.segment.is_none() => fixed(image, m.disp as u64),
        Operand::Reg(r) => {
            let changes = |i: &Insn| !matches!(i.name, "call" | "jmp" | "cmp" | "test" | "push") && matches!(i.operands.first(), Some(Operand::Reg(w)) if w.class == r.class && w.num == r.num);
            let from = writer(code, insn.addr, &changes).filter(|i| i.name == "mov")?;
            match from.operands.get(1)? {
                Operand::Mem(m) if m.base.is_none() && m.index.is_none() && m.segment.is_none() => fixed(image, m.disp as u64),
                _ => None,
            }
        }
        _ => None,
    }
}

fn check_arm64(image: &Image, code: &BTreeMap<u64, Insn>, insn: &Insn) -> Option<u64> {
    match arm64::decode(insn.word, insn.addr) {
        Op::CallRegister(register) => value_arm64(image, code, insn.addr, register, 0),
        _ => None,
    }
}

/// The address that a register has: usually the start of a page, then what is
/// at a place in it.
fn value_arm64(image: &Image, code: &BTreeMap<u64, Insn>, before: u64, register: u8, level: usize) -> Option<u64> {
    if level > 3 {
        return None;
    }
    let op = |i: &Insn| arm64::decode(i.word, i.addr);
    let from = writer(code, before, &|i| arm64::written(&op(i)).into_iter().any(|r| r == register))?;
    let value = |r| value_arm64(image, code, from.addr, r, level + 1);
    match op(from) {
        Op::Address { to, .. } => Some(to),
        Op::AddSub { sub: false, flags: false, size: 8, n, b: Source::Imm(by), .. } => Some(value(n)?.wrapping_add(by)),
        Op::Access(Access { load: true, size: 8, t, second: None, address: Address::Offset { n, by }, .. }) if t == register => fixed(image, value(n)?.wrapping_add(by as u64)),
        _ => None,
    }
}
