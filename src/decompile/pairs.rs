//! 64-bit arithmetic of 32-bit programs.
//!
//! x86 keeps a 64-bit value in two registers. Each operation takes two
//! instructions, joined by the carry flag. The second one shows that they
//! belong together: the whole operation is written there, and both registers
//! become halves of its result.

use super::ir::*;
use super::lift::Lifter;
use super::stackargs::{after, join, source};
use crate::x64::*;

/// An operation on low halves, waiting for the one on high halves.
#[derive(Clone)]
pub enum Half {
    /// Addition or subtraction, with its result unless only the flags matter.
    Sum { op: Bin, a: Expr, b: Expr, result: Option<Expr> },
    /// `neg` of the low half, then `adc` of zero to this high half.
    Negated { low: Expr, high: Option<(u8, Expr)>, result: Expr },
    /// `shld` or `shrd`: the registers changed and read, and their values.
    Shifted { op: &'static str, registers: (u8, u8), values: (Expr, Expr), count: u64 },
}

fn number(o: &Operand) -> Option<u8> {
    match o {
        Operand::Reg(r) if r.class == RegClass::Gp && r.size == 4 => Some(r.num),
        _ => None,
    }
}

pub fn high_half(whole: Expr) -> Expr {
    Expr::cast(Cast::Trunc, 8, 4, Expr::bin(Bin::Shr, 8, whole, Expr::int(32, 8)))
}

impl Lifter<'_> {
    /// Registers that still hold a low result receive it from the whole.
    fn replace_low(&mut self, old: &Expr, whole: &Expr) {
        for r in 0..8 {
            let last = self.stmts.iter().rev().find_map(|s| match s {
                Stmt::Assign(v, e, _) if *v == r => Some(e == old),
                _ => None,
            });
            if last == Some(true) {
                self.set(r, Expr::cast(Cast::Trunc, 8, 4, whole.clone()));
            }
        }
    }

    /// The 64-bit value with these halves. When both come from memory, it is
    /// read in one piece.
    fn whole(&mut self, low: Expr, high: Expr) -> Expr {
        let end = self.stmts.len();
        let loaded = source(&self.stmts, low.clone(), end).zip(source(&self.stmts, high.clone(), end));
        if let Some(((a, i), (b, j))) = loaded.filter(|((a, _), (b, _))| after(a, b)) {
            let push = Expr::Var(RSP as usize);
            let same = self.stmts[i.min(j)..].iter().all(|s| match s {
                Stmt::Store { addr, .. } => *addr == push,
                Stmt::Assign(v, e, _) => !e.has_call() && !a.any(&mut |x| *x == Expr::Var(*v)) && !b.any(&mut |x| *x == Expr::Var(*v)),
                _ => false,
            });
            if same {
                return self.temp(Expr::load(a, 8));
            }
        }
        self.temp(join(low, high))
    }

    /// Second half of an addition, subtraction or comparison.
    pub(super) fn high_sum(&mut self, i: &Insn, a: &Expr, b: &Expr) -> bool {
        let name = if i.name == "adc" { Bin::Add } else { Bin::Sub };
        match self.half.take() {
            Some(Half::Sum { op, a: low_a, b: low_b, result }) if op == name && (result.is_some() || self.compares) => {
                let x = self.whole(low_a, a.clone());
                let y = self.whole(low_b, b.clone());
                let w = self.temp(Expr::bin(op, 8, x.clone(), y.clone()));
                self.write(&i.operands[0], high_half(w.clone()));
                if let Some(low) = result {
                    self.replace_low(&low, &w);
                }
                self.flags(if op == Bin::Add { FlagOp::Add } else { FlagOp::Sub }, 8, x, y, w);
                true
            }
            Some(Half::Negated { low, high: None, result }) if name == Bin::Add && b.is_const(0) => {
                if let Some(r) = number(&i.operands[0]) {
                    self.negated = Some(Half::Negated { low, high: Some((r, a.clone())), result });
                }
                false
            }
            _ => false,
        }
    }

    /// Second half of a negation.
    pub(super) fn high_negation(&mut self, i: &Insn) -> bool {
        let Some(Half::Negated { low, high: Some((r, high)), result }) = self.negated.take() else { return false };
        if number(&i.operands[0]) != Some(r) {
            return false;
        }
        let x = self.whole(low, high);
        let w = self.temp(Expr::un(Un::Neg, 8, x));
        self.set(r as usize, high_half(w.clone()));
        self.replace_low(&result, &w);
        self.set(FLAGS, Expr::Unknown(1, 0));
        true
    }

    /// Double shifts. The other half is shifted by the next instruction.
    pub(super) fn double_shift(&mut self, i: &Insn) {
        let (x, y) = (i.operands[0], i.operands[1]);
        let a = self.read(&x, 4);
        let b = self.read(&y, 4);
        let (a, b) = (self.temp(a), self.temp(b));
        let count = match i.operands.get(2) {
            Some(Operand::Imm(c)) => Expr::int(*c as u64 & 31, 8),
            _ => {
                let c = Expr::cast(Cast::Trunc, 4, 1, Expr::Var(RCX as usize));
                Expr::bin(Bin::And, 8, Expr::cast(Cast::Zext, 1, 8, c), Expr::int(31, 8))
            }
        };
        let constant = count.as_const();
        let result = if i.name == "shld" {
            high_half(Expr::bin(Bin::Shl, 8, join(b.clone(), a.clone()), count))
        } else {
            Expr::cast(Cast::Trunc, 8, 4, Expr::bin(Bin::Shr, 8, join(a.clone(), b.clone()), count))
        };
        self.write(&x, result);
        self.set(FLAGS, Expr::Unknown(1, 0));
        if let (Some(r), Some(s), Some(count)) = (number(&x), number(&y), constant) {
            self.half = Some(Half::Shifted { op: i.name, registers: (r, s), values: (a, b), count });
        }
    }

    /// The simple shift that completes a double shift.
    pub(super) fn completes_shift(&mut self, i: &Insn) -> bool {
        let Some(Half::Shifted { op, registers, values, count }) = self.half.take() else { return false };
        let Some(Operand::Imm(c)) = i.operands.get(1) else { return false };
        if number(&i.operands[0]) != Some(registers.1) || *c as u64 != count {
            return false;
        }
        let kind = match (op, i.name) {
            ("shld", "shl") => Bin::Shl,
            ("shrd", "shr") => Bin::Shr,
            ("shrd", "sar") => Bin::Sar,
            _ => return false,
        };
        let (low, high) = if op == "shld" { (values.1, values.0) } else { values };
        let x = self.whole(low, high);
        let w = self.temp(Expr::bin(kind, 8, x, Expr::int(count, 8)));
        let (low, high) = if op == "shld" { (registers.1, registers.0) } else { registers };
        self.set(low as usize, Expr::cast(Cast::Trunc, 8, 4, w.clone()));
        self.set(high as usize, high_half(w));
        self.set(FLAGS, Expr::Unknown(1, 0));
        true
    }
}

/// Operation done by a support function of the compiler on two 64-bit values.
pub fn support_function(name: &str) -> Option<Bin> {
    Some(match name.trim_start_matches('_') {
        "divdi3" | "alldiv" => Bin::SDiv,
        "udivdi3" | "aulldiv" => Bin::UDiv,
        "moddi3" | "allrem" => Bin::SRem,
        "umoddi3" | "aullrem" => Bin::URem,
        "muldi3" | "allmul" => Bin::Mul,
        _ => return None,
    })
}
