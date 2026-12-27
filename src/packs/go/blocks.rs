//! `duffzero` and `duffcopy`: long lists of writes, that the code calls at the
//! place where enough of them remain.

use super::code::Code;
use super::table::Entry;
use crate::arm64::{self, Address, Op};
use crate::image::{Arch, Block};
use crate::x64::{Insn, Operand, RDI, RSI};
use std::collections::{BTreeMap, BTreeSet};

/// Bytes that an instruction writes, and how far from the register it does.
fn written(i: &Insn) -> Option<(u64, i64)> {
    if i.word != 0 {
        let Op::Access(a) = arm64::decode(i.word, i.addr) else { return None };
        let by = if let Address::Offset { by, .. } = a.address { by } else { 0 };
        let count = if a.second.is_some() { 2 } else { 1 };
        return Some((count * u64::from(a.size), by)).filter(|_| !a.load);
    }
    match i.operands.first() {
        _ if i.name == "stos" => Some((i.size.into(), 0)),
        Some(Operand::Mem(m)) if i.name.starts_with("mov") => Some((m.size.into(), m.disp)),
        _ => None,
    }
}

impl Code<'_> {
    /// Places of these routines that the program calls.
    pub fn blocks(&self, entries: &[Entry]) -> BTreeMap<u64, Block> {
        let routines: Vec<(&Entry, bool)> = entries.iter().filter_map(|f| Some((f, copies(&f.name)?))).collect();
        let mut out = BTreeMap::new();
        if routines.is_empty() {
            return out;
        }
        let calls = |f: &Entry| self.instructions(f.start, f.end).iter().filter(|i| i.name == "call").filter_map(Insn::target).collect::<Vec<_>>();
        let called: BTreeSet<u64> = entries.iter().flat_map(calls).collect();
        for (f, copy) in routines {
            let code = self.instructions(f.start, f.end);
            for n in (0..code.len()).filter(|n| called.contains(&code[*n].addr)) {
                out.extend(self.block(&code[n..], copy).map(|b| (code[n].addr, b)));
            }
        }
        out
    }

    fn block(&self, code: &[Insn], copy: bool) -> Option<Block> {
        let writes: Vec<(u64, i64)> = code.iter().take_while(|i| !i.stops()).filter_map(written).collect();
        let (from, to) = match self.image.arch {
            Arch::Arm64 if copy => (arm64::location(20), arm64::location(21)),
            Arch::Arm64 => (0, arm64::location(20)),
            _ => (RSI, RDI),
        };
        let size = writes.iter().map(|w| w.0).sum();
        Some(Block { to: to.into(), by: writes.first()?.1, from: copy.then_some(from.into()), size })
    }
}

/// Whether a routine copies memory. It clears memory otherwise.
fn copies(name: &str) -> Option<bool> {
    match name {
        "runtime.duffcopy" => Some(true),
        "runtime.duffzero" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_are_counted() {
        let one = |bytes: &[u8]| written(&crate::x64::decode(bytes, 0, true).unwrap());
        // movups [rdi+0x10], xmm15; stosq; mov rax, [rdi]
        assert_eq!(one(&[0x44, 0x0f, 0x11, 0x7f, 0x10]), Some((16, 16)));
        assert_eq!(one(&[0x48, 0xab]), Some((8, 0)));
        assert_eq!(copies("runtime.duffcopy"), Some(true));
        assert_eq!(copies("runtime.memmove"), None);
        // stp xzr, xzr, [x20], #16
        assert_eq!(written(&arm64::instruction(0xa881_7e9f, 0).unwrap()), Some((16, 0)));
    }
}
