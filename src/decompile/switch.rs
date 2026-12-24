//! Finds the jump table behind an indirect jump.

use super::ir::*;
use super::lift::Lifter;
use super::simplify::simplify;
use crate::image::Image;
use crate::model::SwitchTable;
use crate::x64::Insn;
use std::collections::BTreeMap;

const MAX_CASES: u64 = 4096;

/// How the table stores its targets.
enum Entry {
    /// 32-bit offsets added to a base address.
    Offset(u64),
    Address,
}

pub fn find_table(image: &Image, code: &BTreeMap<u64, Insn>, at: u64) -> Option<SwitchTable> {
    // Walk back over the instructions that lead here in a straight line, to
    // the comparison that limits the index.
    let mut window: Vec<&Insn> = Vec::new();
    let mut end = at;
    let mut guard = None;
    for (_, insn) in code.range(..at).rev().take(32) {
        if insn.end() != end || insn.name == "call" || insn.stops() {
            break;
        }
        end = insn.addr;
        if insn.name == "j" {
            guard = Some(insn);
            break;
        }
        window.push(insn);
    }
    window.reverse();
    // The jump is taken for values above the limit: `ja`, or `jae`.
    let guard = guard?;
    let mut before = Vec::new();
    let mut end = guard.addr;
    for (_, insn) in code.range(..guard.addr).rev().take(8) {
        if insn.end() != end || insn.stops() || matches!(insn.name, "j" | "call") {
            break;
        }
        end = insn.addr;
        before.push(insn);
        if insn.name == "cmp" {
            break;
        }
    }
    // Some compilers compare with a subtraction whose result is not used.
    let subtracts = |i: &&&Insn| i.name == "sub" && std::ptr::eq(**i, before[0]);
    let limit = before.iter().find(|i| i.name == "cmp" || subtracts(i)).and_then(|i| match i.operands.get(1) {
        Some(crate::x64::Operand::Imm(v)) if *v >= 0 => Some(*v as u64),
        _ => None,
    })?;
    let count = match guard.cond? {
        7 => limit + 1,
        3 => limit,
        _ => return None,
    };
    if count == 0 || count > MAX_CASES {
        return None;
    }

    let mut func = Func { addr: 0, word: image.abi.word(), blocks: Vec::new(), vars: Vec::new() };
    for _ in 0..LOCATIONS {
        func.new_var(func.word, Origin::Temp);
    }
    let mut lifter = Lifter::new(&mut func);
    for insn in before.iter().rev().copied().chain(window) {
        lifter.insn(insn);
    }
    let super::lift::Flow::Jump(None, Some(mut target)) = lifter.insn(code.get(&at)?) else { return None };
    let stmts = std::mem::take(&mut lifter.stmts);
    let mut state: BTreeMap<VarId, Expr> = BTreeMap::new();
    let resolve = |e: &mut Expr, state: &BTreeMap<VarId, Expr>| {
        e.visit_mut(&mut |e| {
            if let Expr::Var(v) = e {
                if let Some(value) = state.get(v) {
                    if value.nodes() < 40 {
                        *e = value.clone();
                    }
                }
            }
        })
    };
    for s in stmts {
        if let Stmt::Assign(v, mut e) = s {
            resolve(&mut e, &state);
            simplify(&mut e, &func);
            state.insert(v, e);
        }
    }
    resolve(&mut target, &state);
    simplify(&mut target, &func);

    let (table, entry) = table_address(&target)?;
    let mut targets = Vec::new();
    for i in 0..count {
        let t = match entry {
            Entry::Offset(base) => base.wrapping_add(sign_extend(image.read_uint(table + i * 4, 4)?, 4) as u64),
            Entry::Address => {
                let word = u64::from(image.abi.word());
                image.read_uint(table + i * word, word)?
            },
        };
        if !image.is_code(t) {
            return None;
        }
        targets.push(t);
    }
    Some(SwitchTable { targets })
}

fn constant(e: &Expr) -> Option<u64> {
    match e {
        Expr::Addr(a) => Some(*a),
        Expr::Const(c, _) => Some(*c),
        _ => None,
    }
}

/// Splits `table + index * scale`, whatever the order of the terms.
fn scaled(e: &Expr, scale: u64) -> Option<(u64, &Expr)> {
    let Expr::Bin(Bin::Add, _, a, b) = e else { return None };
    for (t, i) in [(a, b), (b, a)] {
        if let (Some(table), Expr::Bin(Bin::Mul, _, index, s)) = (constant(t), &**i) {
            if s.is_const(scale) {
                return Some((table, index));
            }
        }
        // (index*4 + rva) + image base
        if let (Some(base), Expr::Bin(Bin::Add, _, x, y)) = (constant(t), &**i) {
            if let (Expr::Bin(Bin::Mul, _, index, s), Some(rva)) = (&**x, constant(y)) {
                if s.is_const(scale) {
                    return Some((base.wrapping_add(rva), index));
                }
            }
        }
    }
    None
}

fn parts(target: &Expr) -> Option<(u64, Entry, &Expr)> {
    match target {
        Expr::Load { addr, size: size @ (4 | 8), .. } => {
            let (table, index) = scaled(addr, u64::from(*size))?;
            Some((table, Entry::Address, index))
        }
        // Position independent x86 code stores distances from its base register.
        Expr::Bin(Bin::Add, 4, a, b) => {
            for (base, offset) in [(a, b), (b, a)] {
                if let (Some(base), Expr::Load { addr, size: 4, .. }) = (constant(base), &**offset) {
                    let (table, index) = scaled(addr, 4)?;
                    return Some((table, Entry::Offset(base), index));
                }
            }
            None
        }
        Expr::Bin(Bin::Add, 8, a, b) => {
            for (base, offset) in [(a, b), (b, a)] {
                if let (Some(base), Expr::Cast(_, 4, 8, load)) = (constant(base), &**offset) {
                    if let Expr::Load { addr, size: 4, .. } = &**load {
                        let (table, index) = scaled(addr, 4)?;
                        return Some((table, Entry::Offset(base), index));
                    }
                }
            }
            None
        }
        _ => None,
    }
}

fn table_address(target: &Expr) -> Option<(u64, Entry)> {
    parts(target).map(|(table, entry, _)| (table, entry))
}

/// The index expression inside a computed jump target.
pub fn index(target: &Expr) -> Option<Expr> {
    parts(target).map(|(_, _, index)| index.clone())
}
