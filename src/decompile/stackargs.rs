//! Arguments passed on the stack, as x86 programs do.
//!
//! The caller writes them just below its frame, with `push` or with plain
//! stores. After most calls the caller removes them; with the Windows
//! conventions the called function does it.

use super::Context;
use super::build::{Known, called_import};
use super::ir::*;
use crate::image::{Abi, Format};
use crate::classes::trace::Target;
use crate::model::{Function, Program};
use crate::x64::*;
use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

/// What a call does to the stack.
#[derive(Default, Clone, Copy)]
pub struct Cleanup {
    /// Bytes the called function removes.
    pub removed: i64,
    /// Most argument slots the call can have, when something tells it.
    pub limit: Option<usize>,
}

/// Bytes a function removes from the stack when it returns, when it tells.
fn removed_by(cx: &Context, f: &Function, depth: u32) -> Option<i64> {
    if let Some(import) = &f.forwards {
        return system_function(cx.program, import);
    }
    let bytes = |i: &Insn| if let Some(Operand::Imm(n)) = i.operands.first() { *n } else { 0 };
    if let Some(n) = f.instructions().filter(|i| i.name == "ret").map(bytes).max() {
        return Some(n);
    }
    // The function ends in another one, which returns to the caller.
    let mut jumps = f.instructions().filter(|i| i.name == "jmp" && !f.switches.contains_key(&i.addr));
    let last = jumps.find(|i| i.target().is_none_or(|t| !f.code.contains_key(&t)))?;
    match last.target() {
        Some(t) if depth > 0 => removed_by(cx, cx.program.functions.get(&t)?, depth - 1),
        Some(_) => None,
        None => system_function(cx.program, &called_import(cx, last)?),
    }
}

/// Bytes that a call removes from the stack on x86, when the called function
/// tells.
pub fn removed(program: &Program, target: &Target) -> Option<i64> {
    match target {
        Target::Import(name) => program.pack.removed(name, &program.image).map(i64::from).or_else(|| system_function(program, name)),
        Target::Code(t) => {
            let returns = program.functions.get(t)?.instructions().filter(|i| i.name == "ret");
            returns.map(|i| if let Some(Operand::Imm(n)) = i.operands.first() { *n } else { 0 }).max()
        }
        Target::Unknown => None,
    }
}

/// The same for a function of the system. Linux has some with the names of
/// Windows, such as `socket`, and they remove nothing.
fn system_function(program: &Program, name: &str) -> Option<i64> {
    windows_function(name).filter(|_| program.image.format == Format::Pe)
}

/// What an instruction adds to the stack pointer.
pub fn stack_change(i: &Insn) -> Option<i64> {
    match (i.name, &i.operands[..]) {
        ("add", [Operand::Reg(r), Operand::Imm(n)]) if r.num == RSP => Some(*n),
        ("sub", [Operand::Reg(r), Operand::Imm(n)]) if r.num == RSP => Some(-*n),
        _ => None,
    }
}

/// Argument sizes of the Windows library functions.
const WINDOWS: &str = include_str!("stdcall.txt");

/// Bytes a function of the Windows libraries removes from the stack.
pub(crate) fn windows_function(name: &str) -> Option<i64> {
    static TABLE: OnceLock<HashMap<&'static str, i64>> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut table = HashMap::new();
        for line in WINDOWS.lines().filter(|l| !l.starts_with('#')) {
            let mut words = line.split(' ');
            let bytes = words.next().and_then(|n| n.parse().ok()).unwrap_or(0);
            table.extend(words.map(|name| (name, bytes)));
        }
        table
    });
    let both = || table.get(format!("{}*", name.strip_suffix(['A', 'W'])?).as_str());
    table.get(name).or_else(both).copied()
}

/// Whether a function keeps the room of its arguments all along, as GCC does.
/// It writes each argument at its place with `mov`, and the stack pointer only
/// moves to take back what a called function removed. A `push` of any register
/// is a short way to do that.
pub fn keeps_room(cx: &Context, source: &Function) -> bool {
    if cx.program.image.abi != Abi::X86 || cx.program.image.format != Format::Pe {
        return false;
    }
    let (mut called, mut pushed) = (false, false);
    let mut insns = source.instructions().peekable();
    while let Some(i) = insns.next() {
        match (i.name, &i.operands[..]) {
            ("call", _) if called && pushed => return false,
            ("call", _) => called = true,
            ("push", [Operand::Reg(_)]) => pushed = called,
            ("push", _) if called => return false,
            ("mov", [Operand::Mem(m), _]) if m.base == Some(RSP) && m.index.is_none() && m.disp == 0 => pushed = false,
            _ if stack_change(i).is_some_and(|n| n > 0) => {
                // Only the end of the function gives the room back.
                if called && !insns.peek().is_some_and(|i| matches!(i.name, "pop" | "ret" | "jmp")) {
                    return false;
                }
            }
            _ => {}
        }
        pushed &= !i.stops();
    }
    called
}

/// What a function that keeps its room takes back after a call.
fn room_restored(source: &Function, call: &Insn) -> i64 {
    let mut at = source.code.get(&call.end());
    if let Some(jump) = at.filter(|i| i.name == "jmp") {
        // Several calls can share what follows them.
        at = jump.target().and_then(|t| source.code.get(&t));
    }
    let mut bytes = 0;
    while let Some(i) = at.filter(|i| !i.stops() && !matches!(i.name, "j" | "call" | "pop")) {
        match (i.name, &i.operands[..]) {
            ("push", [Operand::Reg(_)]) => bytes += 4,
            ("push", _) => return 0,
            (_, [Operand::Mem(m), ..]) if m.base == Some(RSP) => break,
            _ => match stack_change(i) {
                Some(n) if n > 0 => return 0,
                Some(n) => bytes -= n,
                None => {}
            },
        }
        at = source.code.get(&i.end()).filter(|i| !source.leaders.contains(&i.addr));
    }
    if bytes <= 256 && bytes % 4 == 0 { bytes } else { 0 }
}

/// Bytes an unknown function removes, told by what the caller does next: it
/// takes the room back, or removes nothing but the padding it added before the
/// arguments. `exact` asks for a proof that the room was that of the arguments.
fn taken_back(source: &Function, call: &Insn, exact: bool) -> i64 {
    // Sum of the changes that follow, `pop` included, up to the next use.
    let (mut change, mut at) = (0, source.code.get(&call.end()));
    while let Some(i) = at.filter(|i| !i.stops() && !matches!(i.name, "j" | "call" | "push")) {
        change += stack_change(i).unwrap_or(if i.name == "pop" { 4 } else { 0 });
        at = source.code.get(&i.end()).filter(|i| change >= 0 && !source.leaders.contains(&i.addr));
    }
    if change == 0 || change < -256 || change % 4 != 0 {
        return 0;
    }
    let (mut pushed, mut stored, mut start) = (0, 0, call.addr);
    for (&addr, i) in source.code.range(..call.addr).rev() {
        if i.end() != start || i.name == "call" || i.stops() || i.name == "j" {
            break;
        }
        if let Some(n) = stack_change(i) {
            // Room a previous call took is taken back before the arguments.
            if exact || pushed > 0 {
                let removed = pushed > 0 && n < 0 && n == -change && !(exact && still_there(source, at, pushed));
                return if removed { pushed } else { 0 };
            }
        }
        match (i.name, i.operands.first()) {
            ("push", _) => pushed += 4,
            ("mov", Some(Operand::Mem(m))) if m.base == Some(RSP) && m.index.is_none() && m.disp >= 0 => stored = stored.max(m.disp + 4),
            _ => {}
        }
        if pushed.max(stored) == -change {
            return -change;
        }
        if source.leaders.contains(&addr) {
            break;
        }
        start = addr;
    }
    if !exact && pushed == 0 && stored > 0 && change < 0 { -change } else { 0 }
}

/// Slots pushed for a call since the code made room for it. Clang can remove only
/// a part of them, when the next call needs less.
fn in_new_room(source: &Function, call: &Insn) -> usize {
    let (mut slots, mut start) = (0, call.addr);
    for (&addr, i) in source.code.range(..call.addr).rev() {
        if i.end() != start || i.stops() || matches!(i.name, "call" | "pop" | "j") || source.leaders.contains(&start) {
            return 0;
        }
        match stack_change(i) {
            Some(n) => return if n < 0 { slots } else { 0 },
            None => slots += usize::from(i.name == "push"),
        }
        start = addr;
    }
    0
}

/// The caller leaves the arguments of a call where they are, and removes them
/// with those of the next one. `at` is where it pushes them.
fn still_there<'a>(source: &'a Function, mut at: Option<&'a Insn>, bytes: i64) -> bool {
    let (mut pushed, mut called) = (0, false);
    while let Some(i) = at.filter(|i| !i.stops() && i.name != "j") {
        match stack_change(i) {
            Some(n) => return called && n == pushed + bytes,
            None if i.name == "push" && !called => pushed += 4,
            None if matches!(i.name, "push" | "pop") || called && i.name == "call" => return false,
            None => called |= i.name == "call",
        }
        at = source.code.get(&i.end());
    }
    false
}

/// Slots pushed right before a call. The value above them is then one that the
/// compiler keeps for later, because it does not write some arguments in
/// another way.
fn pushed(source: &Function, call: &Insn) -> Option<usize> {
    let (mut bytes, mut stored, mut start) = (0, false, call.addr);
    if source.leaders.contains(&start) {
        return None;
    }
    for (&addr, i) in source.code.range(..call.addr).rev() {
        if i.name == "call" && i.end() == start && bytes > 0 && stored {
            // The place of an argument of that call serves again.
            bytes += 4;
        }
        if i.end() != start || matches!(i.name, "call" | "j") || i.stops() {
            break;
        }
        match (i.name, i.operands.first(), stack_change(i)) {
            ("push", ..) => (bytes, stored) = (bytes + 4, false),
            // Room for a number of the floating-point unit, written at once.
            (_, _, Some(n)) if n < 0 && stored => (bytes, stored) = (bytes - n, false),
            ("pop", ..) | (_, _, Some(_)) => break,
            (_, Some(Operand::Mem(m)), _) => stored |= m.base == Some(RSP) && m.index.is_none() && m.disp == 0,
            _ => {}
        }
        if source.leaders.contains(&addr) {
            break;
        }
        start = addr;
    }
    (bytes > 0).then_some(bytes as usize / 4)
}

/// Finds what a call removes from the stack. `keeps` is what `keeps_room` says
/// of the function that calls.
pub fn cleanup(cx: &Context, source: &Function, keeps: bool, call: &Insn, target: Option<u64>, import: Option<&str>) -> Cleanup {
    let image = &cx.program.image;
    if image.abi != Abi::X86 {
        return Cleanup::default();
    }
    if let Some(slots) = cx.calls.members.get(&call.addr).and_then(|s| s.slots(4)) {
        return Cleanup { removed: 4 * slots as i64, limit: Some(slots) };
    }
    let own = target.and_then(|t| cx.program.functions.get(&t)).filter(|f| f.forwards.is_none());
    if let Some(removed) = own.and_then(|f| removed_by(cx, f, 4)) {
        return Cleanup { removed, limit: (removed > 0).then_some(removed as usize / 4) };
    }
    // What the code right after the call removes belongs to this call.
    let next = source.code.get(&call.end());
    let after = next.and_then(stack_change).filter(|n| (1..1 << 12).contains(n));
    let caller = Cleanup { removed: 0, limit: after.map(|n| (n as usize / 4).max(in_new_room(source, call))).or_else(|| pushed(source, call)) };
    if let Some((name, removed)) = import.and_then(|n| Some((n, cx.program.pack.removed(n, image)?))) {
        let limit = cx.library(name).filter(|s| !s.variadic).map(|s| s.slots());
        return Cleanup { removed: removed.into(), limit };
    }
    if image.format != Format::Pe {
        let removed = if import.is_none() && target.is_none() { taken_back(source, call, true) } else { 0 };
        return if removed > 0 { Cleanup { removed, limit: Some(removed as usize / 4) } } else { caller };
    }
    if let Some(name) = import {
        let library = image.imports.values().find(|i| i.name == name).map(|i| i.library.to_lowercase());
        let runtime = ["msvc", "ucrt", "vcruntime", "api-ms-win-crt", "crtdll", "libgcc", "libstdc"];
        // The code of a function of the C library can also be in the program.
        let inside = library.is_none() && target.is_some() && windows_function(name).is_none();
        if inside || library.is_some_and(|l| runtime.iter().any(|r| l.starts_with(r))) {
            return caller;
        }
        if let Some(removed) = windows_function(name) {
            return Cleanup { removed, limit: Some(removed as usize / 4) };
        }
        if let Some(s) = cx.library(name).filter(|s| !s.variadic) {
            let slots = s.slots();
            return Cleanup { removed: 4 * slots as i64, limit: Some(slots) };
        }
        // Only the caller knows how many arguments there are.
        if cx.objects().is_some() && cx.library(name).is_some_and(|s| s.variadic) {
            return caller;
        }
    }
    // GCC takes back the room the called function removed.
    let restored = room_restored(source, call);
    let removed = if restored > 0 && keeps { restored } else { taken_back(source, call, false) };
    if removed > 0 {
        return Cleanup { removed, limit: Some(removed as usize / 4) };
    }
    if let Some(n) = next.and_then(stack_change).filter(|n| (-256..0).contains(n) && n % 4 == 0) {
        return Cleanup { removed: -n, limit: Some(-n as usize / 4) };
    }
    if after.is_some() || next.is_some_and(|i| i.name == "pop" && matches!(i.operands[..], [Operand::Reg(r)] if r.num == RCX)) {
        return caller;
    }
    let (mut pushed, mut stored) = (0, false);
    let mut start = call.addr;
    for (&addr, i) in source.code.range(..call.addr).rev() {
        if i.end() != start || i.name == "call" || i.stops() || i.name == "j" {
            break;
        }
        match (i.name, i.operands.first()) {
            ("push", _) => pushed += 1,
            ("pop", _) => break,
            ("mov", Some(Operand::Mem(m))) => stored |= m.base == Some(RSP) && m.index.is_none() && m.disp == 0,
            // The same through a copy of the stack pointer.
            ("mov", Some(Operand::Reg(_))) => stored |= matches!(i.operands.get(1), Some(Operand::Reg(r)) if r.num == RSP && r.class == RegClass::Gp),
            _ => {}
        }
        if source.leaders.contains(&addr) {
            break;
        }
        start = addr;
    }
    // Clang writes arguments in room that stays reserved.
    if pushed == 0 && stored {
        return Cleanup::default();
    }
    // The caller may remove the arguments of several calls at once.
    let mut total = pushed;
    let mut at = call.end();
    while let Some(i) = source.code.get(&at).filter(|i| !i.stops() && i.name != "j") {
        match stack_change(i) {
            Some(n) if n > 0 && n >= 4 * total => return Cleanup { removed: 0, limit: Some(pushed as usize) },
            Some(n) if n > 0 => break,
            _ => {}
        }
        total += i64::from(i.name == "push");
        at = i.end();
    }
    Cleanup { removed: 4 * pushed, limit: Some(pushed as usize) }
}

/// A value written below the frame, not used by a call yet.
struct Written {
    stmt: usize,
    size: u8,
    known: Option<Known>,
    /// Something else read it.
    read: bool,
}

/// Values one block has written to the stack.
#[derive(Default)]
pub struct Outgoing {
    /// Where the values come from that `take` gave.
    pub taken: Origins,
    slots: BTreeMap<i64, Written>,
    last_call: usize,
}

impl Outgoing {
    pub fn known(&self, at: i64) -> Option<Known> {
        self.slots.get(&at).and_then(|w| w.known)
    }

    /// Records what a finished statement writes and reads.
    pub fn note(&mut self, stmt: usize, s: &Stmt, known: Option<Known>) {
        for e in s.exprs() {
            e.visit(&mut |e| {
                if let Expr::Load { addr, size, .. } = e {
                    if let Expr::Stack(k) = **addr {
                        self.overlapping(k, *size).for_each(|w| w.read = true);
                    }
                }
            });
            if e.has_call() {
                self.last_call = stmt;
            }
        }
        if let Stmt::Store { addr: Expr::Stack(k), size, .. } = s {
            let end = k + i64::from(*size);
            self.slots.retain(|&at, w| at >= end || at + i64::from(w.size) <= *k);
            self.slots.insert(*k, Written { stmt, size: *size, known, read: false });
        }
    }

    fn overlapping(&mut self, k: i64, size: u8) -> impl Iterator<Item = &mut Written> {
        let end = k + i64::from(size);
        self.slots.range_mut(k - 8..end).filter(move |(at, w)| **at + i64::from(w.size) > k).map(|x| x.1)
    }

    /// Sizes of the values written side by side from `from` upwards, for a call
    /// to a function nothing is known about.
    pub fn prepared(&self, from: i64, limit: Option<usize>, word: u8) -> Vec<u8> {
        let mut out = Vec::new();
        let mut at = from;
        while let Some(w) = self.slots.get(&at) {
            let slot = (at - from) as usize / usize::from(word);
            if w.stmt < self.last_call && limit.is_none() || limit.is_some_and(|l| slot >= l) || w.size < 4 {
                break;
            }
            out.push(w.size);
            at += i64::from(w.size.next_multiple_of(word));
        }
        out
    }

    /// The value written at a place, taken out of the frame: the called
    /// function owns that memory from now on.
    pub fn take(&mut self, func: &mut Func, stmts: &mut [Stmt], at: i64, size: u8) -> Option<Expr> {
        let w = self.slots.get(&at)?;
        if w.size == size {
            return self.take_one(func, stmts, at);
        }
        if w.size == 8 && size == 4 {
            return self.take_one(func, stmts, at).map(|e| Expr::cast(Cast::Trunc, 8, 4, e));
        }
        if w.size == 4 && size == 8 {
            let high = self.slots.get(&(at + 4)).filter(|w| w.size == 4)?.stmt;
            let low = w.stmt;
            if let Some(whole) = loaded_whole(stmts, low, high) {
                let from = stmts[low].origins().with(&stmts[high].origins());
                self.taken.add(&from);
                let whole = Stmt::Assign(func.new_var(8, Origin::Temp), whole, from);
                let Stmt::Assign(v, _, _) = whole else { return None };
                stmts[low.max(high)] = whole;
                stmts[low.min(high)] = Stmt::Eval(Expr::int(0, 4), Origins::default());
                self.slots.remove(&at);
                self.slots.remove(&(at + 4));
                return Some(Expr::Var(v));
            }
            let low = self.take_one(func, stmts, at)?;
            let high = self.take_one(func, stmts, at + 4)?;
            return Some(join(low, high));
        }
        None
    }

    fn take_one(&mut self, func: &mut Func, stmts: &mut [Stmt], at: i64) -> Option<Expr> {
        let w = self.slots.get(&at).filter(|w| !w.read)?;
        let Stmt::Store { value, from, .. } = &stmts[w.stmt] else { return None };
        self.taken.add(from);
        if let Expr::Const(..) | Expr::Addr(_) | Expr::Stack(_) = value {
            let value = value.clone();
            stmts[w.stmt] = Stmt::Eval(Expr::int(0, 4), Origins::default());
            self.slots.remove(&at);
            return Some(value);
        }
        let v = func.new_var(w.size, Origin::Temp);
        stmts[w.stmt] = Stmt::Assign(v, value.clone(), from.clone());
        self.slots.remove(&at);
        Some(Expr::Var(v))
    }
}

/// A 64-bit value from its two halves.
pub fn join(low: Expr, high: Expr) -> Expr {
    let high = Expr::bin(Bin::Shl, 8, Expr::cast(Cast::Zext, 4, 8, high), Expr::int(32, 8));
    Expr::bin(Bin::Or, 8, high, Expr::cast(Cast::Zext, 4, 8, low))
}

/// When two statements copy the halves of one 64-bit value in memory, a load
/// of all of it.
fn loaded_whole(stmts: &[Stmt], low: usize, high: usize) -> Option<Expr> {
    let stored = |i: usize| match &stmts[i] {
        Stmt::Store { value, .. } => source(stmts, value.clone(), i),
        _ => None,
    };
    let ((a, i), (b, j)) = (stored(low)?, stored(high)?);
    let quiet = stmts[i.min(j)..low.max(high)].iter().all(|s| match s {
        Stmt::Store { addr, .. } => matches!(addr, Expr::Stack(_)),
        s => !s.has_effect(),
    });
    let overwritten = stmts[i.min(j)..low.max(high)].iter().any(|s| match (s, &a) {
        (Stmt::Store { addr: Expr::Stack(k), size, .. }, Expr::Stack(a)) => *k < a + 8 && k + i64::from(*size) > *a,
        _ => false,
    });
    (quiet && !overwritten && after(&a, &b)).then(|| Expr::load(a, 8))
}

/// Address a value was loaded from, through copies, and the statement that did.
pub fn source(stmts: &[Stmt], mut value: Expr, mut before: usize) -> Option<(Expr, usize)> {
    loop {
        match value {
            Expr::Load { addr, size: 4, .. } => {
                // The registers in the address still have the same value.
                return Some((*addr, before));
            }
            Expr::Var(v) => {
                let i = stmts[..before].iter().rposition(|s| matches!(s, Stmt::Assign(x, _, _) if *x == v))?;
                let Stmt::Assign(_, e, _) = &stmts[i] else { return None };
                value = e.clone();
                before = i;
            }
            _ => return None,
        }
    }
}

/// True when `b` is the address 4 bytes after `a`.
pub fn after(a: &Expr, b: &Expr) -> bool {
    let split = |e: &Expr| match e {
        Expr::Stack(k) => (Expr::Stack(0), *k),
        Expr::Addr(k) => (Expr::Addr(0), *k as i64),
        Expr::Bin(Bin::Add, 4, x, c) if c.as_const().is_some() => ((**x).clone(), sign_extend(c.as_const().unwrap_or(0), 4)),
        e => (e.clone(), 0),
    };
    let ((x, i), (y, j)) = (split(a), split(b));
    x == y && j == i + 4
}

/// A function that aligns its stack, like `main`, saves the address of its
/// parameters and copies its return address. Neither is part of the program.
pub fn forget_alignment(func: &mut Func) {
    let first = Expr::Stack(4);
    let mut kept = None;
    let saves = |s: &Stmt| match s {
        Stmt::Store { addr: Expr::Stack(k), size: 4, value, .. } if *k < 0 && *value == first => Some(*k),
        _ => None,
    };
    let Some(block) = func.blocks.first_mut() else { return };
    if let Some(i) = block.stmts.iter().position(|s| saves(s).is_some()) {
        kept = saves(&block.stmts.remove(i));
    }
    let Some(slot) = kept else { return };
    let returns = |e: &Expr, stmts: &[Stmt], i| matches!(source(stmts, e.clone(), i), Some((Expr::Stack(0), _)));
    let copy = block.stmts.iter().enumerate().position(|(i, s)| {
        matches!(s, Stmt::Store { addr: Expr::Stack(k), size: 4, value, .. } if *k < 0 && returns(value, &block.stmts, i))
    });
    if let Some(i) = copy {
        block.stmts.remove(i);
    }
    func.for_each_expr_mut(&mut |e| {
        e.visit_mut(&mut |e| {
            if matches!(e, Expr::Load { addr, size: 4, .. } if **addr == Expr::Stack(slot)) {
                *e = Expr::Stack(4);
            }
        })
    });
}

/// Removes the addresses of stack memory that were stored in the stack, once
/// everything that read them uses the address itself.
pub fn drop_unread_addresses(func: &mut Func, got: Option<u64>) {
    let slot = |s: &Stmt| match s {
        Stmt::Store { addr: Expr::Stack(k), size: 4, value: Expr::Stack(_), .. } if *k < 0 => Some(*k),
        Stmt::Store { addr: Expr::Stack(k), size: 4, value: Expr::Addr(a), .. } if *k < 0 && Some(*a) == got => Some(*k),
        _ => None,
    };
    let mut slots: Vec<i64> = func.blocks.iter().flat_map(|b| &b.stmts).filter_map(slot).collect();
    slots.sort_unstable();
    slots.dedup();
    let mut taken = Vec::new();
    let mut positions = Vec::new();
    for b in &func.blocks {
        for s in &b.stmts {
            if matches!(s, Stmt::Store { value: Expr::Addr(a), .. } if Some(*a) == got) {
                positions.extend(slot(s));
            }
            for e in s.exprs() {
                note_taken(e, matches!(s, Stmt::Store { addr, .. } if std::ptr::eq(addr, e)), &mut taken);
            }
        }
    }
    for k in slots {
        // Memory after an address that is used may be reached through it.
        if !positions.contains(&k) && taken.iter().any(|&t| t <= k) {
            continue;
        }
        let reads = |mut s: Parts| {
            let near = |e: &Expr| matches!(e, Expr::Load { addr, size, .. }
                if matches!(**addr, Expr::Stack(a) if a < k + 4 && a + i64::from(*size) > k));
            s.any(|e| e.any(&mut |e| near(e)))
        };
        let writes = |s: &Stmt| matches!(s, Stmt::Store { addr: Expr::Stack(a), size, .. } if *a <= k && a + i64::from(*size) >= k + 4);
        // Whether the slot is read later, before it changes.
        let step = |live: bool, s: &Stmt| reads(s.exprs()) || live && !writes(s);
        let mut live = vec![false; func.blocks.len()];
        let after = |b: &Block, live: &[bool]| reads(b.term.exprs()) || b.term.targets().iter().any(|&t| live[t]);
        let mut changed = true;
        while changed {
            changed = false;
            for (i, b) in func.blocks.iter().enumerate().rev() {
                let now = b.stmts.iter().rev().fold(after(b, &live), step);
                changed |= now != live[i];
                live[i] = now;
            }
        }
        let ends: Vec<bool> = func.blocks.iter().map(|b| after(b, &live)).collect();
        for (b, end) in func.blocks.iter_mut().zip(ends) {
            let mut needed = end;
            let mut keep = Vec::with_capacity(b.stmts.len());
            for s in b.stmts.iter().rev() {
                keep.push(needed || slot(s) != Some(k));
                needed = step(needed, s);
            }
            let mut keep = keep.into_iter().rev();
            b.stmts.retain(|_| keep.next().unwrap_or(true));
        }
    }
}

/// Stack addresses used as values, and not only to reach their memory.
fn note_taken(e: &Expr, is_address: bool, out: &mut Vec<i64>) {
    match e {
        Expr::Stack(k) if !is_address => out.push(*k),
        Expr::Load { addr, .. } => note_taken(addr, true, out),
        _ => e.children().into_iter().for_each(|c| note_taken(c, false, out)),
    }
}

/// Compilers for x86 copy a 64-bit variable one half at a time. Accesses to
/// the halves of such a variable become accesses to the whole.
pub fn widen(func: &mut Func, escapes: &dyn Fn(i64) -> bool) {
    let mut accesses: BTreeMap<i64, u8> = BTreeMap::new();
    let mut narrow: BTreeMap<i64, u8> = BTreeMap::new();
    let mut copies: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
    let mut note = |k: i64, size: u8| {
        let largest = accesses.entry(k).or_insert(size);
        *largest = size.max(*largest);
        let smallest = narrow.entry(k).or_insert(size);
        *smallest = size.min(*smallest);
    };
    func.for_each_expr(&mut |e| {
        e.visit(&mut |e| {
            if let Expr::Load { addr, size, .. } = e {
                if let Expr::Stack(k) = **addr {
                    note(k, *size);
                }
            }
        })
    });
    for b in &func.blocks {
        for (i, s) in b.stmts.iter().enumerate() {
            let Stmt::Store { addr: Expr::Stack(k), size, value, .. } = s else { continue };
            note(*k, *size);
            if *size == 4 {
                if let Some((Expr::Stack(from), _)) = source(&b.stmts, value.clone(), i) {
                    copies.entry(*k).or_default().push(from);
                }
            }
        }
    }
    let whole = |k: i64| {
        let inside = (k - 7..k + 8).all(|a| match (a - k, accesses.get(&a), narrow.get(&a)) {
            (_, None, _) => true,
            (0, Some(_), Some(&n)) => n >= 4,
            (4, Some(&n), Some(&m)) => n == 4 && m == 4,
            (d, Some(&n), _) => d < 0 && d + i64::from(n) <= 0,
        });
        inside && !(k..k + 8).any(escapes)
    };
    let mut wide: Vec<i64> = accesses.iter().filter(|(&k, &n)| n == 8 && whole(k)).map(|x| *x.0).collect();
    let copied = |k: i64, from: i64| {
        let one = |k: &i64, from: &i64| copies.get(k).is_some_and(|c| c.contains(from));
        one(&k, &from) && one(&(k + 4), &(from + 4))
    };
    let mut next = 0;
    while let Some(&k) = wide.get(next) {
        next += 1;
        let from = copies.get(&k).into_iter().flatten().copied().filter(|&p| copied(k, p));
        let to = copies.keys().copied().filter(|&d| copied(d, k));
        for p in from.chain(to).collect::<Vec<_>>() {
            if whole(p) && !wide.iter().any(|&w| (w - p).abs() < 8) {
                wide.push(p);
            }
        }
    }
    let half = |k: i64| wide.iter().find_map(|&w| (k == w || k == w + 4).then_some((w, k != w)));
    let part = |w: i64, high: bool| {
        let all = Expr::load(Expr::Stack(w), 8);
        Expr::cast(Cast::Trunc, 8, 4, if high { Expr::bin(Bin::Shr, 8, all, Expr::int(32, 8)) } else { all })
    };
    func.for_each_expr_mut(&mut |e| {
        e.visit_mut(&mut |e| {
            let Expr::Load { addr, size: 4, float } = e else { return };
            let Expr::Stack(k) = **addr else { return };
            if let Some((w, high)) = half(k) {
                let bits = part(w, high);
                *e = if *float { Expr::cast(Cast::BitsToFloat, 4, 4, bits) } else { bits };
            }
        })
    });
    for s in func.blocks.iter_mut().flat_map(|b| &mut b.stmts) {
        let Stmt::Store { addr: Expr::Stack(k), size: 4, float, value, from } = s else { continue };
        let Some((w, high)) = half(*k) else { continue };
        let value = if *float { Expr::cast(Cast::FloatToBits, 4, 4, value.clone()) } else { value.clone() };
        let value = if high { join(part(w, false), value) } else { join(value, part(w, true)) };
        *s = Stmt::Store { addr: Expr::Stack(w), size: 8, float: false, value, from: from.clone() };
    }
}

#[cfg(test)]
mod tests {
    use super::windows_function;

    #[test]
    fn windows_functions_remove_their_arguments() {
        assert_eq!(windows_function("GetTickCount"), Some(0));
        assert_eq!(windows_function("CreateFileW"), Some(28));
        assert_eq!(windows_function("CreateFileA"), Some(28));
        assert_eq!(windows_function("WriteFile"), Some(20));
        assert_eq!(windows_function("printf"), None);
    }
}
