//! Finds the jump table behind an indirect jump.

use super::ir::*;
use super::lift::Lifter;
use super::simplify::simplify;
use crate::arm64::{self, Op, Source};
use crate::image::{Abi, Image};
use crate::model::{CaseMap, Function, SwitchTable};
use crate::machine::RegClass;
use crate::x64::{Insn, Mem, Operand, RSP};
use std::collections::{BTreeMap, BTreeSet};

const MAX_CASES: u64 = 4096;

/// Constant that an instruction compares a register with.
fn compared(i: &Insn) -> Option<u64> {
    if let (true, Op::AddSub { sub: true, flags: true, b: Source::Imm(v), .. }) = (i.word != 0, arm64::decode(i.word, i.addr)) {
        return Some(v);
    }
    match i.operands[..] {
        // The constants of small comparisons are read with their sign.
        [Operand::Reg(r), Operand::Imm(v)] if r.size < 8 => Some(v as u64 & mask(r.size)),
        [_, Operand::Imm(v)] if v >= 0 => Some(v as u64),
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

/// How many entries the check before a jump leaves. Its place is where the
/// straight line that leads to the jump starts.
fn checked(code: &BTreeMap<u64, Insn>, guard: &Insn, start: u64) -> (Vec<Insn>, Option<u64>) {
    let leads = guard.target() == Some(start);
    let mut before: Vec<Insn> = Vec::new();
    let mut end = guard.addr;
    for (_, insn) in code.range(..guard.addr).rev().take(8) {
        if insn.end() != end || insn.stops() || matches!(insn.name, "j" | "call") {
            break;
        }
        end = insn.addr;
        before.push(insn.clone());
        if insn.name == "cmp" {
            break;
        }
    }
    // Some compilers compare with a subtraction whose result is not used.
    let compares = |(n, i): &(usize, &Insn)| i.name == "cmp" || i.name == "sub" && *n == 0 || i.word != 0 && compared(i).is_some();
    let limit = before.iter().enumerate().find(compares).and_then(|(_, i)| compared(i));
    let count = limit.zip(guard.cond).and_then(|(limit, cond)| match cond {
        // The jump is taken for values above the limit: `ja`, or `jae`.
        7 if !leads => Some(limit + 1),
        3 if !leads => Some(limit),
        // Or for the others: `jbe`, or `jb`.
        6 if leads => Some(limit + 1),
        2 if leads => Some(limit),
        _ => None,
    });
    (before, count.filter(|c| (1..=MAX_CASES).contains(c)))
}

/// How many values a number can have from its smallest one, when the check before
/// a jump only leaves those: the index then starts from that one.
fn above(before: &[Insn], guard: &Insn, start: u64, index: &Expr) -> Option<u64> {
    let compare = before.iter().find(|i| i.name == "cmp")?;
    let Some(Operand::Reg(r)) = compare.operands.first().filter(|_| compare.word == 0) else { return None };
    let limit = compared(compare).filter(|_| r.size < 8)?;
    let smallest = match (guard.cond?, guard.target() == Some(start)) {
        (2, false) | (3, true) => limit,
        (6, false) | (7, true) => limit + 1,
        _ => return None,
    };
    let count = (mask(r.size) + 1).checked_sub(smallest).filter(|c| (1..=MAX_CASES).contains(c))?;
    index.any(&mut |e| matches!(e, Expr::Bin(Bin::Add, _, _, c) if c.as_const().is_some_and(|c| c & mask(r.size) == count)) || matches!(e, Expr::Bin(Bin::Sub, _, _, c) if c.is_const(smallest))).then_some(count)
}

/// What an indirect jump does.
pub enum Jump {
    /// It goes on in the function, at one of these places.
    Table(SwitchTable),
    /// It reads a table too, but nothing tells its size.
    Lost,
    /// It can be a call in tail position.
    Other,
}

/// Finds where an indirect jump leads.
pub fn read(image: &Image, f: &Function, at: u64, inside: &dyn Fn(u64) -> bool) -> Jump {
    let mut distances = false;
    match find_table(image, f, at, inside, &mut distances) {
        Some(table) => Jump::Table(table),
        None if distances => Jump::Lost,
        None => Jump::Other,
    }
}

/// Finds the table of a jump. The compiler leaves out the check of the index
/// when it knows that all its values are in the table: then `inside` tells what
/// can be a target, and the table ends before something else starts.
/// `distances` tells whether the jump adds a distance from a table to a fixed
/// address, which no call through a pointer does.
fn find_table(image: &Image, f: &Function, at: u64, inside: &dyn Fn(u64) -> bool, distances: &mut bool) -> Option<SwitchTable> {
    let code = &f.code;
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
    let guard = guard.or_else(|| code.values().find(|i| i.name == "j" && i.target() == Some(end)));
    let (before, count) = guard.map_or((Vec::new(), None), |g| checked(code, g, end));
    let starts = &image.told.starts;

    // Places of bytes read once the value is known to be small.
    let after_guard: Vec<u64> = window.iter().flat_map(|i| i.operands.get(1)).filter_map(|o| if let Operand::Mem(m) = o { Some(m.disp as u64 & mask(image.abi.word())) } else { None }).collect();
    let mut func = Func { addr: 0, word: image.abi.word(), blocks: Vec::new(), vars: Vec::new(), bottom: 0, starts: BTreeSet::new(), named: BTreeSet::new(), widths: BTreeMap::new(), inputs: BTreeMap::new(), maps: Vec::new(), loose: false, methods: BTreeSet::new(), caught: Vec::new(), passed: BTreeMap::new() };
    for _ in 0..LOCATIONS {
        func.new_var(func.word, Origin::Temp);
    }
    let mut lifter = Lifter::new(&mut func);
    // The address that x86 code computes from its own position is already known.
    let position = position_base(image, code);
    let computes = |i: &Insn| {
        let register = position.as_ref().filter(|p| i.addr <= p.from).map(|p| p.register);
        register.is_some_and(|p| matches!(i.operands.first(), Some(Operand::Reg(r)) if VarId::from(r.num) == p))
    };
    for insn in before.iter().rev().chain(window).filter(|i| !computes(i)) {
        lifter.insn(insn);
    }
    let super::lift::Flow::Jump(None, Some(mut target)) = lifter.insn(code.get(&at)?) else { return None };
    let stmts = std::mem::take(&mut lifter.stmts);
    let mut state: BTreeMap<VarId, Expr> = BTreeMap::new();
    let kept = position.as_ref().and_then(|p| p.kept.clone());
    if let Some(p) = &position {
        state.insert(p.register, Expr::Addr(p.value));
    }
    state.extend(fixed_registers(image, f, at).into_iter().map(|(register, value)| (register, Expr::Addr(value))));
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

    // On this way, the code already knows the case.
    if let Some(t) = known_value(image, &target).filter(|t| inside(*t) && !starts.is_empty()) {
        return Some(SwitchTable { targets: vec![t], map: None });
    }
    let (table, entry, index) = parts(&target).or_else(|| {
        // Several places can read the address, and share the jump.
        let index = index_of_addresses(&target, image.abi.word()).or_else(|| matches!(target, Expr::Var(_) | Expr::Load { .. }).then(|| Expr::Unknown(image.abi.word(), 0)))?;
        Some((only_table(image, code, position.as_ref(), inside)?, Entry::Address, index))
    })?;
    *distances = matches!(entry, Entry::Offset { .. });
    let count = count.or_else(|| above(&before, guard?, end, &index));
    // Without a check, only the entries tell where such a table ends, and where
    // the next one starts.
    let unsure = count.is_none() && starts.is_empty() && !matches!(entry, Entry::Address);
    if unsure && image.abi.is_arm64() {
        return None;
    }
    let map = first_table(&index).filter(|(t, _)| after_guard.contains(t)).and_then(|(addr, _)| {
        let cases = image.bytes_at(addr).get(..count? as usize)?.to_vec();
        Some(CaseMap { table, addr, cases })
    });
    // What starts after the table limits it better than a check, which can be for
    // another value.
    let limited = map.is_none() && !starts.is_empty() && !matches!(entry, Entry::Offset { size: 1 | 2, .. });
    let count = count.filter(|_| !limited);
    let sure = map.as_ref().map(|m| m.cases.iter().max().map_or(0, |m| u64::from(*m) + 1)).or(count);
    let size = if let Entry::Offset { size, .. } = entry { size.into() } else { u64::from(image.abi.word()) };
    let room = starts.range(table + 1..).next().map_or(MAX_CASES, |next| (next - table) / size);
    let room = if unsure { next_address(image, f.addr, table, inside).map_or(room, |next| room.min((next - table) / size)) } else { room };
    let count = sure.unwrap_or_else(|| values(&index).min(room).min(MAX_CASES));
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
        if sure.is_none() && !inside(t) {
            break;
        }
        if !image.is_code(t) {
            return None;
        }
        targets.push(t);
    }
    if targets.is_empty() || unsure && targets.len() < 2 {
        return None;
    }
    Some(SwitchTable { targets, map })
}

/// The first address after a table that x64 code of the same function computes:
/// another table can follow, and would look like more entries.
fn next_address(image: &Image, function: u64, table: u64, inside: &dyn Fn(u64) -> bool) -> Option<u64> {
    if image.abi.word() != 8 {
        return None;
    }
    let code = image.bytes_at(function).windows(7).enumerate().take_while(|(i, _)| *i == 0 || inside(function + *i as u64));
    // lea register, [rip + distance]
    let addresses = code.filter(|(_, w)| w[0] & 0xf8 == 0x48 && w[1] == 0x8d && w[2] & 0xc7 == 5).map(|(i, w)| {
        let distance = i32::from_le_bytes([w[3], w[4], w[5], w[6]]);
        (function + i as u64 + 7).wrapping_add(i64::from(distance) as u64)
    });
    addresses.filter(|a| *a > table).min()
}

/// The index in a table of addresses whose place does not show.
fn index_of_addresses(target: &Expr, word: u8) -> Option<Expr> {
    let Expr::Load { addr, size, .. } = target else { return None };
    let Expr::Bin(Bin::Add, _, a, b) = &**addr else { return None };
    let index = |e: &Expr| match e {
        Expr::Bin(Bin::Mul, _, index, scale) if *size == word && scale.is_const(word.into()) => Some((**index).clone()),
        _ => None,
    };
    index(a).or_else(|| index(b))
}

/// The only table of places of a function, among the addresses that its code
/// computes. Nothing else in a program looks like one.
fn only_table(image: &Image, code: &BTreeMap<u64, Insn>, position: Option<&Position>, inside: &dyn Fn(u64) -> bool) -> Option<u64> {
    /// Fewer could be something else.
    const SHORTEST: u64 = 3;
    let word = u64::from(image.abi.word());
    let mut known = arm64::Addresses::default();
    let mut found = BTreeSet::new();
    for i in code.values() {
        let of_memory = |m: &Mem| match (m.base, position) {
            _ if m.rip => Some(m.disp as u64),
            (None, _) => Some(m.disp as u64 & mask(image.abi.word())),
            // Another register can have the position too.
            (Some(_), Some(p)) => Some(p.value.wrapping_add(m.disp as u64) & mask(4)),
            _ => None,
        };
        let address = match (i.name, i.operands.get(1)) {
            _ if i.word != 0 => known.step(&arm64::decode(i.word, i.addr), &|_| None).map(|a| a.1),
            ("lea" | "mov", Some(Operand::Mem(m))) => of_memory(m),
            ("mov", Some(Operand::Imm(v))) => Some(*v as u64 & mask(image.abi.word())),
            _ => None,
        };
        let leads_inside = |a: &u64| (0..SHORTEST).all(|n| image.read_uint(a.wrapping_add(n * word), word).is_some_and(inside));
        found.extend(address.filter(leads_inside));
    }
    found.pop_first().filter(|_| found.is_empty())
}

/// The value of an expression that only reads constants.
fn known_value(image: &Image, e: &Expr) -> Option<u64> {
    let cut = |v: u64, size: u8| v & mask(size);
    match e {
        Expr::Addr(a) => Some(*a),
        Expr::Const(c, _) => Some(*c),
        Expr::Load { addr, size, float: false } => {
            let place = known_value(image, addr).filter(|a| image.is_kept(*a))?;
            image.read_uint(place, (*size).into())
        }
        Expr::Bin(Bin::Add, size, a, b) => Some(cut(known_value(image, a)?.wrapping_add(known_value(image, b)?), *size)),
        Expr::Cast(Cast::Sext, from, to, x) => Some(cut(sign_extend(known_value(image, x)?, *from) as u64, *to)),
        Expr::Cast(Cast::Zext | Cast::Trunc, from, to, x) => Some(cut(known_value(image, x)?, (*from).min(*to))),
        _ => None,
    }
}

/// How many values an index can have, as far as it shows.
fn values(index: &Expr) -> u64 {
    match index {
        Expr::Bin(Bin::And, _, _, bits) => bits.as_const().map_or(u64::MAX, |b| b.saturating_add(1)),
        Expr::Cast(Cast::Zext, 1, ..) => 256,
        Expr::Cast(Cast::Zext, _, _, x) => values(x),
        _ => u64::MAX,
    }
}

/// Address that x86 code computes from its own position.
struct Position {
    register: VarId,
    value: u64,
    /// Place in the stack frame where it is kept.
    kept: Option<Expr>,
    /// The instruction that finishes to compute it.
    from: u64,
}

/// The register where a function of x86 only puts the address after its call:
/// `mov reg, [esp]; ret`.
pub fn gives_position(image: &Image, function: u64) -> Option<u8> {
    let bytes = image.bytes_at(function);
    let bytes = bytes.strip_prefix(&[0xf3, 0x0f, 0x1e, 0xfb]).unwrap_or(bytes);
    let [0x8b, register, 0x24, 0xc3, ..] = bytes else { return None };
    (register & 0xc7 == 4).then_some(register >> 3 & 7)
}

fn position_base(image: &Image, code: &BTreeMap<u64, Insn>) -> Option<Position> {
    if image.abi != Abi::X86 {
        return None;
    }
    /// Instructions of something else before the last one.
    const BETWEEN: usize = 6;
    let next = |i: &Insn| code.get(&i.end());
    let add_to = |after: u64, register: u8| {
        let is_own = |i: &&Insn| matches!(i.operands.first(), Some(Operand::Reg(r)) if r.num == register);
        std::iter::successors(code.get(&after), |i| next(i)).take(BETWEEN).take_while(|i| !matches!(i.name, "j" | "jmp" | "call")).find(is_own)
    };
    code.values().filter(|i| i.name == "call").find_map(|call| {
        let target = call.target()?;
        let (register, add) = if target == call.end() {
            let pop = next(call).filter(|i| i.name == "pop")?;
            let Operand::Reg(r) = pop.operands.first()? else { return None };
            (r.num, add_to(pop.end(), r.num)?)
        } else {
            let register = gives_position(image, target)?;
            (register, add_to(call.end(), register)?)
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
                Some(Position { register: register as VarId, value, kept, from: add.addr })
            }
            _ => None,
        }
    })
}

/// Registers that have an address since long before a jump on x64: the same one in
/// the whole function, such as the start of the program for all the tables of a
/// loop, or the one of the code that leads there.
fn fixed_registers(image: &Image, f: &Function, at: u64) -> Vec<(VarId, u64)> {
    let code = &f.code;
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
    let ways = ways_to(f);
    let one = |r: u8| {
        let everywhere = found.get(&r).copied().flatten();
        Some((r.into(), everywhere.or_else(|| address_before(code, &ways, at, r, kept.contains(&r)))?))
    };
    (0..16).filter(|r| *r != RSP).filter_map(one).collect()
}

/// The jumps that lead to each place.
fn ways_to(f: &Function) -> BTreeMap<u64, Vec<u64>> {
    let mut out: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    for (at, table) in &f.switches {
        table.targets.iter().for_each(|t| out.entry(*t).or_default().push(*at));
    }
    for i in f.code.values().filter(|i| i.name != "call") {
        if let Some(t) = i.target() {
            out.entry(t).or_default().push(i.addr);
        }
    }
    out
}

/// The address that a register has at a place, when all the code before it that
/// sets this register puts the same one there. Calls change it, unless it is
/// `kept`.
fn address_before(code: &BTreeMap<u64, Insn>, ways: &BTreeMap<u64, Vec<u64>>, at: u64, register: u8, kept: bool) -> Option<u64> {
    let mut found = None;
    let mut seen: BTreeSet<u64> = BTreeSet::new();
    let mut queue = vec![at];
    while let Some(at) = queue.pop() {
        let previous = code.range(..at).next_back().map(|p| p.1).filter(|i| i.end() == at && !i.stops());
        let jumps = ways.get(&at).into_iter().flatten().filter_map(|a| code.get(a));
        for i in previous.into_iter().chain(jumps) {
            if i.name == "call" && !kept {
                return None;
            }
            let sets = i.operands.iter().take(if i.name == "xchg" { 2 } else { 1 }).any(|o| matches!(o, Operand::Reg(r) if r.num == register && r.class == RegClass::Gp));
            if !sets || matches!(i.name, "push" | "cmp" | "test" | "call" | "jmp") {
                if seen.insert(i.addr) {
                    queue.push(i.addr);
                }
                continue;
            }
            let value = match (i.name, i.operands.get(1)) {
                ("lea", Some(Operand::Mem(m))) if m.rip => m.disp as u64,
                _ => return None,
            };
            if found.is_some_and(|f| f != value) {
                return None;
            }
            found = Some(value);
        }
    }
    found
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
