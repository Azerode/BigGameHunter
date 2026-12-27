//! Finds the jump table behind an indirect jump.

use super::ir::*;
use super::lift::Lifter;
use super::simplify::simplify;
use crate::arm64::{self, Op, Source};
use crate::image::{Abi, Image};
use crate::model::{CaseMap, SwitchTable};
use crate::machine::RegClass;
use crate::x64::{Insn, Operand, RSP};
use std::collections::{BTreeMap, BTreeSet};

const MAX_CASES: u64 = 4096;

/// Constant that an instruction compares a register with.
fn compared(i: &Insn) -> Option<u64> {
    if let (true, Op::AddSub { sub: true, flags: true, b: Source::Imm(v), .. }) = (i.word != 0, arm64::decode(i.word, i.addr)) {
        return Some(v);
    }
    match i.operands.get(1) {
        Some(Operand::Imm(v)) if *v >= 0 => Some(*v as u64),
        _ => None,
    }
}

/// How the table stores its targets.
enum Entry {
    /// Distances of `size` bytes, counted in units of `scale` bytes and added
    /// to a base address.
    Offset { base: u64, size: u8, signed: bool, scale: u64 },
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
    // Otherwise a jump leads there, for the values that are in the table.
    let guard = guard.or_else(|| code.values().find(|i| i.name == "j" && i.target() == Some(end)))?;
    let leads = guard.target() == Some(end);
    let mut before = Vec::new();
    end = guard.addr;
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
    let limit = before.iter().find(|i| i.name == "cmp" || subtracts(i) || i.word != 0 && compared(i).is_some()).and_then(|i| compared(i))?;
    let count = match guard.cond? {
        // The jump is taken for values above the limit: `ja`, or `jae`.
        7 if !leads => limit + 1,
        3 if !leads => limit,
        // Or for the others: `jbe`, or `jb`.
        6 if leads => limit + 1,
        2 if leads => limit,
        _ => return None,
    };
    if count == 0 || count > MAX_CASES {
        return None;
    }

    // Places of bytes read once the value is known to be small.
    let after_guard: Vec<u64> = window.iter().flat_map(|i| i.operands.get(1)).filter_map(|o| if let Operand::Mem(m) = o { Some(m.disp as u64 & mask(image.abi.word())) } else { None }).collect();
    let mut func = Func { addr: 0, word: image.abi.word(), blocks: Vec::new(), vars: Vec::new(), named: BTreeSet::new(), widths: BTreeMap::new(), inputs: BTreeMap::new(), maps: Vec::new(), loose: false, methods: BTreeSet::new(), caught: Vec::new(), passed: BTreeMap::new() };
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
    let position = position_base(image, code);
    let kept = position.as_ref().and_then(|p| p.kept.clone());
    if let Some(p) = &position {
        state.insert(p.register, Expr::Addr(p.value));
    }
    state.extend(fixed_registers(image, code).into_iter().map(|(register, value)| (register, Expr::Addr(value))));
    let resolve = |e: &mut Expr, state: &BTreeMap<VarId, Expr>| {
        e.visit_mut(&mut |e| {
            if let (Expr::Load { addr, .. }, Some(p)) = (&*e, &position) {
                if kept.as_ref() == Some(&**addr) {
                    *e = Expr::Addr(p.value);
                }
            } else if let Expr::Var(v) = e {
                if let Some(value) = state.get(v) {
                    if value.nodes() < 40 {
                        *e = value.clone();
                    }
                }
            }
        })
    };
    for s in stmts {
        if let Stmt::Assign(v, mut e, _) = s {
            resolve(&mut e, &state);
            simplify(&mut e, &func);
            state.insert(v, e);
        }
    }
    resolve(&mut target, &state);
    simplify(&mut target, &func);

    let (table, entry, index) = parts(&target)?;
    let map = first_table(&index).filter(|(t, _)| after_guard.contains(t)).and_then(|(addr, _)| {
        let cases = image.bytes_at(addr).get(..count as usize)?.to_vec();
        Some(CaseMap { table, addr, cases })
    });
    let count = map.as_ref().map_or(count, |m| m.cases.iter().max().map_or(0, |m| u64::from(*m) + 1));
    let mut targets = Vec::new();
    for i in 0..count {
        let t = match entry {
            Entry::Offset { base, size, signed, scale } => {
                let entry = image.read_uint(table + i * u64::from(size), size.into())?;
                let distance = if signed { sign_extend(entry, size) as u64 } else { entry };
                base.wrapping_add(distance.wrapping_mul(scale)) & mask(image.abi.word())
            }
            Entry::Address => {
                let word = u64::from(image.abi.word());
                image.read_uint(table + i * word, word)?
            }
        };
        if !image.is_code(t) {
            return None;
        }
        targets.push(t);
    }
    Some(SwitchTable { targets, map })
}

/// Address that x86 code computes from its own position.
struct Position {
    register: VarId,
    value: u64,
    /// Place in the stack frame where it is kept.
    kept: Option<Expr>,
}

fn position_base(image: &Image, code: &BTreeMap<u64, Insn>) -> Option<Position> {
    if image.abi != Abi::X86 {
        return None;
    }
    let next = |i: &Insn| code.get(&i.end());
    code.values().filter(|i| i.name == "call").find_map(|call| {
        let target = call.target()?;
        let (register, add) = if target == call.end() {
            let pop = next(call).filter(|i| i.name == "pop")?;
            let Operand::Reg(r) = pop.operands.first()? else { return None };
            (r.num, next(pop)?)
        } else {
            // mov reg, [esp]; ret
            let bytes = image.bytes_at(target);
            let bytes = bytes.strip_prefix(&[0xf3, 0x0f, 0x1e, 0xfb]).unwrap_or(bytes);
            let [0x8b, register, 0x24, 0xc3, ..] = bytes else { return None };
            (register >> 3 & 7, next(call)?)
        };
        match (add.name, &add.operands[..]) {
            ("add", [Operand::Reg(r), Operand::Imm(n)]) if r.num == register => {
                let kept = next(add).and_then(|i| match (i.name, &i.operands[..]) {
                    ("mov", [Operand::Mem(m), Operand::Reg(r)]) if r.num == register && m.index.is_none() => {
                        let (base, distance) = (Expr::Var(m.base? as usize), m.disp);
                        Some(Expr::bin(Bin::Add, 4, base, Expr::int(distance as u64, 4)))
                    }
                    _ => None,
                });
                let value = call.end().wrapping_add(*n as u64) & mask(4);
                Some(Position { register: register as VarId, value, kept })
            }
            _ => None,
        }
    })
}

/// Registers that have the same address in the whole function on x64, such as the
/// start of the program for all the tables of a loop.
fn fixed_registers(image: &Image, code: &BTreeMap<u64, Insn>) -> Vec<(VarId, u64)> {
    let kept: &[u8] = match image.abi {
        Abi::Win64 => &[3, 5, 6, 7, 12, 13, 14, 15],
        Abi::SysV => &[3, 5, 12, 13, 14, 15],
        _ => return Vec::new(),
    };
    let mut found: BTreeMap<u8, Option<u64>> = BTreeMap::new();
    for i in code.values() {
        let Some(Operand::Reg(r)) = i.operands.first().filter(|_| !matches!(i.name, "push" | "cmp" | "test")) else { continue };
        if r.class != RegClass::Gp || !kept.contains(&r.num) {
            continue;
        }
        let value = match (i.name, i.operands.get(1)) {
            // The caller gets back what was there.
            ("pop", _) => continue,
            ("mov", Some(Operand::Mem(m))) if matches!(m.base, Some(RSP | 11)) => continue,
            ("lea", Some(Operand::Mem(m))) if m.rip => Some(m.disp as u64),
            _ => None,
        };
        let known = found.entry(r.num).or_insert(value);
        *known = known.filter(|v| Some(*v) == value);
    }
    found.into_iter().filter_map(|(r, v)| Some((r.into(), v?))).collect()
}

fn constant(e: &Expr) -> Option<u64> {
    match e {
        Expr::Addr(a) => Some(*a),
        Expr::Const(c, _) => Some(*c),
        _ => None,
    }
}

/// Splits `table + index * scale`, whatever the order of the terms.
fn scaled(e: &Expr, scale: u64) -> Option<(u64, Expr)> {
    // (table + index * scale) - n * scale
    if let Expr::Bin(op @ (Bin::Add | Bin::Sub), size, inside, c) = e {
        if let Some(n) = c.as_const().filter(|c| c % scale == 0) {
            if let Some((table, index)) = scaled(inside, scale) {
                return Some((table, Expr::bin(*op, *size, index, Expr::int(n / scale, *size))));
            }
        }
    }
    let Expr::Bin(Bin::Add, _, a, b) = e else { return None };
    if scale == 1 {
        return constant(a).map(|t| (t, (**b).clone())).or_else(|| Some((constant(b)?, (**a).clone())));
    }
    for (t, i) in [(a, b), (b, a)] {
        if let (Some(table), Expr::Bin(Bin::Mul, _, index, s)) = (constant(t), &**i) {
            if s.is_const(scale) {
                return Some((table, (**index).clone()));
            }
        }
        // (index*4 + rva) + image base
        if let (Some(base), Expr::Bin(Bin::Add, _, x, y)) = (constant(t), &**i) {
            if let (Expr::Bin(Bin::Mul, _, index, s), Some(rva)) = (&**x, constant(y)) {
                if s.is_const(scale) {
                    return Some((base.wrapping_add(rva), (**index).clone()));
                }
            }
        }
    }
    None
}

/// Distances as x86 compilers store them.
fn near(base: u64) -> Entry {
    Entry::Offset { base, size: 4, signed: true, scale: 1 }
}

fn parts(target: &Expr) -> Option<(u64, Entry, Expr)> {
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
                    return Some((table, near(base), index));
                }
            }
            None
        }
        Expr::Bin(Bin::Add, 8, a, b) => {
            for (base, offset) in [(a, b), (b, a)] {
                let Some(base) = constant(base) else { continue };
                let (offset, scale) = match &**offset {
                    Expr::Bin(Bin::Mul, _, x, c) => (&**x, c.as_const()?),
                    Expr::Bin(Bin::Shl, _, x, c) => (&**x, 1 << c.as_const().filter(|c| *c < 8)?),
                    x => (x, 1),
                };
                let mut signed = None;
                let mut load = offset;
                while let Expr::Cast(kind @ (Cast::Zext | Cast::Sext), _, _, x) = load {
                    signed = Some(*kind == Cast::Sext);
                    load = x;
                }
                if let (Some(signed), Expr::Load { addr, size: size @ (1 | 2 | 4), .. }) = (signed, load) {
                    let (mut table, mut index) = scaled(addr, (*size).into())?;
                    // No table is at the start of the program: it is further.
                    if let (true, Expr::Bin(Bin::Add, _, inner, n)) = (table == base, &index) {
                        if let Some(n) = n.as_const() {
                            table = table.wrapping_add(n.wrapping_mul((*size).into()));
                            index = (**inner).clone();
                        }
                    }
                    return Some((table, Entry::Offset { base, size: *size, signed, scale }, index));
                }
            }
            None
        }
        _ => None,
    }
}

/// When the index comes from a table of bytes, this table and its own index.
pub fn first_table(index: &Expr) -> Option<(u64, Expr)> {
    match index {
        Expr::Cast(Cast::Zext, _, _, x) => first_table(x),
        Expr::Load { addr, size: 1, .. } => scaled(addr, 1),
        _ => None,
    }
}

/// The address of the table in a computed jump target, and the index in it.
pub fn index(target: &Expr) -> Option<(u64, Expr)> {
    parts(target).map(|(table, _, index)| (table, index))
}
