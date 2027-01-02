//! Builds the intermediate form of a function: blocks, calls and stack frame.

use super::ir::*;
use super::lift::{Flow, Lifter};
use super::signature::*;
use super::sources::Sources;
use super::simplify::simplify;
use super::stackargs::{self, Outgoing};
use super::waiting::{self, Event, Holds};
use super::{lifetimes, objects, pairs, Context, x87};
use crate::arm64::{self, Addresses, Op};
use crate::ctype::CType;
use crate::exceptions::{Start, Step, Way};
use crate::image::{Abi, Format};
use crate::model::{Function, Program, IMPORTED};
use crate::objects::{variant, Meaning, VARIANT_SIZE};
use crate::symbols::FrameBase;
use crate::x64::{Insn, Operand, RegClass, RAX, RCX, RBP, RDX, RSP};
use std::collections::{BTreeMap, BTreeSet};

/// Memory in the stack frame whose address is used, such as an array.
#[derive(Debug, Clone, PartialEq)]
pub struct StackObject {
    pub start: i64,
    pub end: i64,
}

/// A local variable described by the symbols, at its place in the frame.
#[derive(Debug, Clone)]
pub struct NamedSlot {
    pub start: i64,
    pub end: i64,
    pub name: String,
    pub t: CType,
}

pub struct Built {
    pub func: Func,
    pub objects: Vec<StackObject>,
    pub locals: Vec<NamedSlot>,
    /// Stack slot variables that may be parameters, with their position.
    pub stack_params: BTreeMap<usize, VarId>,
    /// Parameter registers in the order the function saves them, with their size.
    pub save_order: Vec<(usize, u8)>,
    /// Where the symbols say that the variables are.
    pub sources: Sources,
}

/// `whole` are places of the stack that are known to be one object each.
pub fn build(source: &Function, cx: &Context, whole: &[StackObject]) -> Built {
    let mut func = Func::new(source.addr, cx.program.image.abi.word());
    func.loose = cx.objects().is_some();
    func.methods = source.code.keys().copied().filter(|a| !cx.program.image.told.types.records.is_empty() || cx.family(*a).is_some()).collect();
    let mut stack_calls = make_blocks(source, cx, &mut func);
    if let Some(c) = cx.program.image.abi.own() {
        let zeros = c.zeros.iter().map(|r| (*r, Expr::int(0, func.vars[*r].size)));
        let known = zeros.chain([(c.thread, Expr::Thread(func.word))]);
        let known = known.map(|(r, value)| Stmt::Assign(r, value, Origins::default())).collect::<Vec<_>>();
        // A loop can go back to the first instruction.
        func.blocks[0].stmts.splice(0..0, known);
    }
    let frame = resolve_stack(cx, source, &mut func, &mut stack_calls);
    super::later::settle(cx, &mut func);
    let locals = named_slots(cx, source.addr, frame);
    start_at_arrays(&mut func, &locals);
    if func.word == 4 {
        stackargs::forget_alignment(&mut func);
    }
    if func.loose {
        // The code tests the errors of the coprocessor, even when it did nothing.
        func.blocks[0].stmts.insert(0, Stmt::Assign(FP_STATUS, Expr::int(0, 2), Origins::default()));
    }
    let handlers = (0..func.blocks.len()).filter(|b| source.handlers.values().any(|a| *a == func.blocks[*b].addr)).collect();
    let mut kept = BTreeSet::new();
    if objects::simplify(cx, &mut func, &handlers) {
        remove_dead_assignments(&mut func);
        kept = lifetimes::separate(cx, &mut func, &handlers);
    }
    remove_dead_assignments(&mut func);
    drop_unread_saves(&mut func);
    if func.word == 4 {
        stackargs::drop_unread_addresses(&mut func, cx.program.image.got);
    }
    if cx.program.image.abi.is_arm64() {
        join_indexed_addresses(&mut func);
    }
    let save_order = save_order(&func, cx.program.image.abi);
    show_constant_sizes(&mut func);
    if cx.program.image.format == Format::Pe {
        drop_debug_fill(&mut func);
    }
    func.named = locals.iter().map(|l| l.start).collect();
    let (objects, stack_params) = promote_slots(cx, &mut func, &locals, &kept, whole);
    let sources = Sources::of(cx, source.addr, frame);
    func.starts = objects.iter().map(|o| o.start).collect();
    Built { func, objects, locals, stack_params, save_order, sources }
}

/// Finds the local variables of the symbols in the frame. `frame` tells where
/// the frame pointer and the stack pointer stay in the body of the function,
/// and where the function aligned its stack.
fn named_slots(cx: &Context, addr: u64, frame: [Option<i64>; 3]) -> Vec<NamedSlot> {
    let symbols = &cx.program.symbols;
    if !symbols.functions.contains_key(&addr) {
        return library_slots(cx.program, addr);
    }
    let mut out: Vec<NamedSlot> = Vec::new();
    for l in symbols.functions.get(&addr).map_or(&[][..], |f| &f.locals) {
        let base = frame_start(cx, l.base, frame);
        let size = i64::try_from(symbols.size(&l.t)).unwrap_or(0).min(1 << 30);
        let Some(start) = base.map(|b| b.wrapping_add(l.offset)).filter(|s| size > 0 && s.unsigned_abs() < 1 << 32) else { continue };
        // Variables of different blocks can share a place. The largest names it.
        let mut new = NamedSlot { start, end: start + size, name: l.name.clone(), t: l.t.clone() };
        while let Some(i) = out.iter().position(|o| o.start < new.end && new.start < o.end) {
            let mut old = out.remove(i);
            if old.end - old.start >= new.end - new.start {
                std::mem::swap(&mut old, &mut new);
            }
            if old.start < new.start || old.end > new.end {
                (new.start, new.end) = (new.start.min(old.start), new.end.max(old.end));
                new.t = CType::Array(Box::new(CType::Int(1, false)), (new.end - new.start) as u64);
            }
        }
        out.push(new);
    }
    out
}

/// Where the positions that the symbols count from a register start.
pub fn frame_start(cx: &Context, base: FrameBase, frame: [Option<i64>; 3]) -> Option<i64> {
    match base {
        FrameBase::Caller => Some(cx.program.image.abi.word().into()),
        FrameBase::Aligned => frame[2].or(Some(0)),
        FrameBase::FramePointer => frame[0],
        FrameBase::StackPointer => frame[1],
    }
}

/// Name for the structures on the stack that nothing describes.
const OBJECT: &str = "object";

/// The objects of libraries that the code shows in the frame. Several can share
/// a place.
pub fn library_objects(program: &Program, addr: u64) -> Vec<NamedSlot> {
    let library = &program.library;
    // On ARM64, no address is on the stack before the function starts.
    let above = if program.image.abi.is_arm64() { i64::from(program.image.abi.word()) } else { 0 };
    let known = library.locals.get(&addr).into_iter().flatten().map(|(&at, name)| {
        let start = at + above;
        let size = program.symbols.records.get(name).map_or(0, |r| r.size) as i64;
        NamedSlot { start, end: start + size, name: library.names[name].to_string(), t: CType::Record(name.clone()) }
    });
    let own = program.structs.locals.get(&addr).into_iter().flatten().map(|(&at, name)| {
        let start = at + above;
        // What follows the last field for the alignment can be another variable:
        // two `int` that the code writes together look like a larger number.
        let record = program.symbols.records.get(name);
        let size = record.and_then(|r| r.fields.iter().map(|f| f.offset + program.symbols.size(&f.t)).max()).unwrap_or(0) as i64;
        NamedSlot { start, end: start + size, name: OBJECT.to_string(), t: CType::Record(name.clone()) }
    });
    let mut all: Vec<NamedSlot> = known.chain(own).filter(|s| s.end > s.start).collect();
    all.sort_by_key(|s| s.start);
    all
}

/// Those that can each have a place of their own, with different names.
fn library_slots(program: &Program, addr: u64) -> Vec<NamedSlot> {
    let mut found: Vec<NamedSlot> = Vec::new();
    for new in library_objects(program, addr) {
        match found.last_mut().filter(|old| old.end > new.start) {
            // A part of the object before.
            Some(old) if new.end <= old.end && new.start > old.start => {}
            Some(old) if old.end - old.start >= new.end - new.start => {}
            Some(old) => *old = new,
            None => found.push(new),
        }
    }
    number(program, &mut found);
    found
}

/// Gives a number to the objects of libraries that have the same name.
pub fn number(program: &Program, found: &mut [NamedSlot]) {
    let names = &program.library.names;
    for slot in found.iter_mut() {
        if let Some(name) = if let CType::Record(r) = &slot.t { names.get(r) } else { None } {
            slot.name = name.to_string();
        }
    }
    let all: Vec<String> = found.iter().map(|s| s.name.clone()).collect();
    for (i, slot) in found.iter_mut().enumerate().filter(|(i, _)| all.iter().filter(|n| **n == all[*i]).count() > 1) {
        // The first one in the source is often the last one on the stack.
        let number = all[i..].iter().filter(|n| **n == all[i]).count();
        slot.name = format!("{}{number}", slot.name);
    }
}

/// Compilers that do not optimise compute `frame + 4 * i`, and subtract the
/// place of the array afterwards. Starts from the array instead.
fn start_at_arrays(func: &mut Func, locals: &[NamedSlot]) {
    let word = func.word;
    let inside = |k: i64| locals.iter().any(|l| (l.start..l.end).contains(&k));
    for b in &mut func.blocks {
        // Variables that hold a place of the stack, a constant and another variable.
        let mut sums: BTreeMap<VarId, (Option<i64>, i64, VarId)> = BTreeMap::new();
        for s in &mut b.stmts {
            let Stmt::Assign(v, e, _) = s else { continue };
            // Only temporaries keep their value until the subtraction.
            let of = |x: &VarId| sums.get(x).copied().or((*x >= LOCATIONS).then_some((None, 0, *x)));
            let sum = match e {
                Expr::Var(x) => of(x),
                Expr::Bin(op @ (Bin::Add | Bin::Sub), size, x, y) if *size == word => match (&**x, &**y) {
                    (Expr::Stack(k), Expr::Var(x)) | (Expr::Var(x), Expr::Stack(k)) if *op == Bin::Add => {
                        of(x).filter(|s| s.0.is_none()).map(|s| (Some(*k), s.1, s.2))
                    }
                    (Expr::Var(x), Expr::Const(c, _)) => of(x).map(|(k, sum, x)| {
                        let c = sign_extend(*c, word);
                        (k, if *op == Bin::Add { sum.wrapping_add(c) } else { sum.wrapping_sub(c) }, x)
                    }),
                    _ => None,
                },
                _ => None,
            };
            let Some((k, c, x)) = sum else {
                sums.remove(v);
                continue;
            };
            sums.insert(*v, (k, c, x));
            let Some(k) = k else { continue };
            let start = k.wrapping_add(c);
            // Nothing but the saved frame pointer is at the first place.
            let saved = locals.is_empty() && k == -i64::from(word) && c < 0;
            if c != 0 && (saved || inside(start)) {
                *e = Expr::bin(Bin::Add, word, Expr::Var(x), Expr::Stack(start));
            }
        }
    }
}

/// Removes what is written to the stack and replaced before anything reads it.
fn drop_replaced(func: &mut Func) {
    for b in &mut func.blocks {
        // Places and sizes written later in the block, with no read between.
        let mut later: Vec<(i64, i64)> = Vec::new();
        for s in b.stmts.iter_mut().rev() {
            if let Stmt::Store { addr: Expr::Stack(k), size, value, .. } = s {
                let (start, end) = (*k, *k + i64::from(*size));
                if later.iter().any(|l| l.0 <= start && end <= l.1) && !value.has_call() {
                    *s = Stmt::Eval(Expr::int(0, 4), Origins::default());
                    continue;
                }
                later.push((start, end));
            }
            for e in s.exprs() {
                if e.has_call() {
                    later.clear();
                }
                e.visit(&mut |e| match e {
                    Expr::Load { addr, size, .. } => match **addr {
                        Expr::Stack(k) => later.retain(|l| l.1 <= k || k + i64::from(*size) <= l.0),
                        _ => later.clear(),
                    },
                    _ => {}
                });
            }
        }
        b.stmts.retain(|s| !matches!(s, Stmt::Eval(Expr::Const(..), _)));
    }
}

/// Removes the frame pointer that a function saves just under the address where
/// to return. Returns whether there was one.
fn drop_saved_frame(func: &mut Func) -> bool {
    let place = Expr::Stack(-i64::from(func.word));
    let frame = Expr::Var(RBP.into());
    // A `push` takes its value first.
    let saved = |stmts: &[Stmt]| {
        let copy = |v: VarId| stmts.iter().any(|s| matches!(s, Stmt::Assign(w, e, _) if *w == v && *e == frame));
        stmts.iter().position(|s| matches!(s, Stmt::Store { addr, value: Expr::Var(v), .. } if *addr == place && (*v == usize::from(RBP) || copy(*v))))
    };
    let Some((block, at)) = func.blocks.iter().find_map(|b| Some((b.addr, saved(&b.stmts)?))) else { return false };
    func.blocks.iter_mut().filter(|b| b.addr == block).for_each(|b| _ = b.stmts.remove(at));
    let restored = |s: &Stmt| matches!(s, Stmt::Assign(v, Expr::Load { addr, .. }, _) if **addr == place && *v == usize::from(RBP));
    func.blocks.iter_mut().for_each(|b| b.stmts.retain(|s| !restored(s)));
    true
}

/// The functions of a `catch` save registers too, in their own frame. What they
/// give back is known, so that nothing reads them there.
fn drop_unread_saves(func: &mut Func) {
    let apart = |e: &Expr| if let Expr::Stack(k) = e { Some(*k).filter(|k| *k < -APART / 2) } else { None };
    let mut used = BTreeSet::new();
    let mut look = |e: &Expr| e.visit(&mut |e| used.extend(apart(e)));
    for b in &func.blocks {
        for s in &b.stmts {
            match s {
                Stmt::Store { addr, value, .. } if apart(addr).is_some() => look(value),
                s => s.exprs().into_iter().for_each(&mut look),
            }
        }
        b.term.exprs().into_iter().for_each(&mut look);
    }
    for b in &mut func.blocks {
        b.stmts.retain(|s| match s {
            Stmt::Store { addr, size, value, .. } => value.has_call() || apart(addr).is_none_or(|k| used.range(k - 7..k + i64::from(*size)).next().is_some()),
            _ => true,
        });
    }
}

/// Debug builds of Microsoft compilers fill the frame with 0xcc bytes when a
/// function starts, to reveal variables that are read too early. The source
/// has no trace of it.
fn drop_debug_fill(func: &mut Func) {
    fn saved(e: &Expr) -> Option<VarId> {
        match e {
            Expr::Var(v) => Some(*v),
            Expr::Cast(Cast::Trunc, _, _, e) => saved(e),
            _ => None,
        }
    }
    const FILL: u64 = 0xcccc_cccc;
    /// Every variable has four such bytes on both sides.
    const SHORTEST: u64 = 12;
    let Some(b) = func.blocks.first_mut() else { return };
    let mut known: BTreeMap<VarId, u64> = BTreeMap::new();
    let mut filled = Vec::new();
    let mut total = 0;
    for (i, s) in b.stmts.iter().enumerate() {
        match s {
            Stmt::Assign(v, e, _) => match constant_value(e, &known) {
                Some(c) => {
                    known.insert(*v, c);
                }
                None => {
                    known.remove(v);
                }
            },
            Stmt::Store { addr: Expr::Stack(_), size: 4, value, .. } if constant_value(value, &known) == Some(FILL) => {
                total += 4;
                filled.push(i);
            }
            // Saved registers.
            Stmt::Store { addr: Expr::Stack(_), value, .. } if saved(value).is_some_and(|v| !known.contains_key(&v)) => {}
            Stmt::Eval(Expr::Call(c), _) if matches!(&c.callee, Callee::Import(n) if n == "bgh_fill32") => {
                let [_, value, bytes] = &c.args[..] else { break };
                let bytes = constant_value(bytes, &known).filter(|_| constant_value(value, &known) == Some(FILL));
                let Some(bytes) = bytes else { break };
                total += bytes;
                filled.push(i);
            }
            _ => break,
        }
    }
    if total >= SHORTEST {
        let mut i = 0;
        b.stmts.retain(|_| {
            i += 1;
            !filled.contains(&(i - 1))
        });
    }
}

/// Gives copies and fills their constant size right away, because it tells how
/// large the objects of the frame are.
fn show_constant_sizes(func: &mut Func) {
    for b in &mut func.blocks {
        let mut known: BTreeMap<VarId, u64> = BTreeMap::new();
        for s in &mut b.stmts {
            match s {
                Stmt::Assign(v, e, _) => match constant_value(e, &known) {
                    Some(c) => {
                        known.insert(*v, c);
                    }
                    None => {
                        known.remove(v);
                    }
                },
                Stmt::Eval(Expr::Call(c), _) if matches!(c.callee, Callee::Import(_)) => {
                    let size = func.word;
                    for a in c.args.iter_mut().filter(|a| matches!(a, Expr::Var(_))) {
                        if let Some(value) = constant_value(a, &known) {
                            *a = Expr::int(value, size);
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

fn constant_value(e: &Expr, known: &BTreeMap<VarId, u64>) -> Option<u64> {
    let mask = |v: u64, size: u8| if size >= 8 { v } else { v & ((1 << (8 * u32::from(size))) - 1) };
    match e {
        Expr::Const(c, size) => Some(mask(*c, *size)),
        Expr::Var(v) => known.get(v).copied(),
        Expr::Cast(Cast::Trunc | Cast::Zext, from, to, e) => Some(mask(constant_value(e, known)?, *from.min(to))),
        Expr::Bin(Bin::Mul, size, a, b) => {
            Some(mask(constant_value(a, known)?.wrapping_mul(constant_value(b, known)?), *size))
        }
        _ => None,
    }
}

/// Where the frame pointer and the stack pointer are most of the time, and where
/// the stack pointer is right after it was aligned.
fn frame_registers(func: &Func, abi: Abi, inputs: &[Option<State>]) -> [Option<i64>; 3] {
    let frame = if abi.is_arm64() { usize::from(crate::arm64::location(29)) } else { usize::from(RBP) };
    let aligned = |s: &Stmt| match s {
        Stmt::Assign(v, Expr::Bin(Bin::And, size, _, m), _) if m.as_const().is_some_and(|m| sign_extend(m, *size) < 0) => Some(*v),
        _ => None,
    };
    let first = func.blocks.first().zip(inputs.first().cloned().flatten()).and_then(|(b, mut state)| {
        state.vars.resize(func.vars.len(), None);
        b.stmts.iter().find_map(|s| {
            state.apply(s, func.word);
            match state[aligned(s)?] {
                Some(Known::Stack(k)) => Some(k),
                _ => None,
            }
        })
    });
    let usual = [frame, usize::from(RSP)].map(|register| {
        let mut seen: BTreeMap<i64, usize> = BTreeMap::new();
        for (b, input) in func.blocks.iter().zip(inputs) {
            let Some(mut state) = input.clone() else { continue };
            state.vars.resize(func.vars.len(), None);
            for s in &b.stmts {
                state.apply(s, func.word);
                if let Some(Known::Stack(k)) = state[register] {
                    *seen.entry(k).or_default() += 1;
                }
            }
        }
        seen.into_iter().max_by_key(|s| s.1).map(|s| s.0)
    });
    [usual[0], usual[1], first]
}

/// Number of named parameters of a function that accepts more arguments.
/// Such a function tests `al`, then saves every argument register.
pub fn variadic_parameters(source: &Function, abi: Abi) -> Option<usize> {
    if abi.is_arm64() {
        return variadic_arm64(source, abi);
    }
    if abi == Abi::Win64 {
        return variadic_windows(source);
    }
    if abi != Abi::SysV {
        return None;
    }
    let mut saved: BTreeMap<usize, i64> = BTreeMap::new();
    let mut tests_al = false;
    let mut vectors: BTreeSet<u8> = BTreeSet::new();
    for i in source.instructions().take(60).take_while(|i| i.name != "call") {
        match (i.name, &i.operands[..]) {
            ("mov", [Operand::Mem(m), Operand::Reg(r)]) if r.size == 8 && !m.rip => {
                saved.entry(r.num as usize).or_insert(m.disp);
            }
            ("test", [Operand::Reg(a), Operand::Reg(b)]) if a == b && a.num == RAX && a.size == 1 => tests_al = true,
            ("movaps", [Operand::Mem(_), Operand::Reg(r)]) if r.class == RegClass::Vector && r.num < 8 => {
                vectors.insert(r.num);
            }
            _ => {}
        }
    }
    if !tests_al || vectors.len() < 8 {
        return None;
    }
    let registers = int_registers(abi);
    let last = registers.len() - 1;
    let end = saved.get(&registers[last]);
    let extra = (0..=last)
        .take_while(|n| end.is_some_and(|e| saved.get(&registers[last - n]) == Some(&(e - 8 * *n as i64))))
        .count();
    (extra < registers.len()).then_some(registers.len() - extra)
}

/// Functions for Windows x64 save the registers just before the parameters on
/// the stack, then only use the address of the first one without a name.
fn variadic_windows(source: &Function) -> Option<usize> {
    let registers = int_registers(Abi::Win64);
    // The place that each register has, from the stack pointer at the start.
    let home = |at: i64| usize::try_from(at / 8 - 1).ok().filter(|n| at % 8 == 0 && *n < registers.len());
    let mut known: BTreeMap<u8, i64> = BTreeMap::from([(RSP, 0)]);
    let mut lowest = 0;
    let mut saved = [false; 4];
    let mut read = [false; 4];
    let mut first = None;
    for i in source.instructions() {
        let place = |o: &Operand| match o {
            Operand::Mem(m) if m.index.is_none() && !m.rip => home(known.get(&m.base?)? + m.disp),
            _ => None,
        };
        match (i.name, &i.operands[..]) {
            ("mov", [to, Operand::Reg(r)]) if place(to).is_some_and(|n| registers[n] == usize::from(r.num) && r.class == RegClass::Gp && r.size == 8 && !saved[n]) => {
                saved[place(to)?] = true;
                continue;
            }
            ("lea", [_, from]) => first = first.or(place(from)),
            (_, all) => all.iter().filter_map(place).for_each(|n| read[n] = true),
        }
        let value = match (i.name, &i.operands[..]) {
            ("push", _) => known.get(&RSP).map(|v| v - 8),
            ("mov", [_, Operand::Reg(r)]) if r.size == 8 => known.get(&r.num).copied(),
            ("lea", [_, Operand::Mem(m)]) if m.index.is_none() && !m.rip => m.base.and_then(|b| Some(known.get(&b)? + m.disp)),
            ("sub", [Operand::Reg(r), Operand::Imm(n)]) => known.get(&r.num).map(|v| v - n),
            ("add", [Operand::Reg(r), Operand::Imm(n)]) => known.get(&r.num).map(|v| v + n),
            // The code after the end of a branch has the whole frame.
            ("ret" | "jmp", _) => Some(lowest),
            ("cmp" | "test" | "call", _) => continue,
            _ => None,
        };
        let changed = match (i.name, i.operands.first()) {
            ("push" | "ret" | "jmp", _) => RSP,
            (_, Some(Operand::Reg(r))) if r.class == RegClass::Gp => r.num,
            _ => continue,
        };
        match value {
            Some(v) => known.insert(changed, v),
            None => known.remove(&changed),
        };
        lowest = known.get(&RSP).map_or(lowest, |v| lowest.min(*v));
    }
    let named = first.filter(|n| *n > 0)?;
    (saved[named..].iter().all(|s| *s) && read[named..].iter().all(|r| !*r)).then_some(named)
}

/// ARM64 functions save the registers without testing anything, the general
/// ones just below the parameters on the stack.
fn variadic_arm64(source: &Function, abi: Abi) -> Option<usize> {
    const TOP: u64 = 1 << 40;
    let mut known = Addresses::with_stack(TOP);
    let mut saved: BTreeMap<u8, u64> = BTreeMap::new();
    let mut vectors: BTreeSet<u8> = BTreeSet::new();
    let mut reads_stack = false;
    for i in source.instructions().take(80).take_while(|i| i.name != "call") {
        let op = arm64::decode(i.word, i.addr);
        if let Op::Access(a) = op {
            for (t, by) in [Some(a.t), a.second].into_iter().flatten().zip([0, u64::from(a.size)]) {
                let Some(at) = known.place(a.address).filter(|_| !a.load && t < 8) else { continue };
                if a.vector && a.size == 16 {
                    vectors.insert(t);
                } else if !a.vector && a.size == 8 {
                    saved.entry(t).or_insert(at + by);
                }
            }
        }
        // The other arguments start there.
        reads_stack |= known.step(&op, &|_| None).is_some_and(|k| k.1 == TOP);
    }
    // GCC leaves out the last ones when the function reads few arguments. Clang
    // puts them elsewhere, but saves the vector registers as well.
    let last = saved.iter().find(|s| reads_stack && *s.1 == TOP - 8).map(|s| *s.0);
    let last = last.or_else(|| (vectors.len() == 8 && abi == Abi::Arm64).then_some(7))?;
    let end = *saved.get(&last)?;
    let extra = (0..=last).take_while(|n| saved.get(&(last - n)) == Some(&(end - 8 * u64::from(*n)))).count();
    let named = usize::from(last) + 1 - extra;
    (named > 0).then_some(named)
}

/// Registers each function changes, itself or through the functions it calls.
/// Compilers use this to keep values in registers that a call may normally
/// destroy.
pub fn changed_registers(program: &Program, functions: &[u64]) -> BTreeMap<u64, u128> {
    let volatile: u128 = clobbered(program.image.abi).into_iter().map(|r| 1 << r).sum();
    let mut out: BTreeMap<u64, u128> = BTreeMap::new();
    let mut callees: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    let known: BTreeSet<u64> = functions.iter().copied().collect();
    for &addr in functions {
        let source = &program.functions[&addr];
        let mut func = Func::new(addr, program.image.abi.word());
        let mut lifter = Lifter::new(&mut func);
        let mut changes = 0;
        for insn in source.instructions() {
            let target = match lifter.insn(insn) {
                Flow::Call(target, _) => target,
                Flow::Jump(target, _) if source.switches.contains_key(&insn.addr) => target.or(Some(addr)),
                Flow::Jump(Some(t), _) if source.code.contains_key(&t) => Some(addr),
                Flow::Jump(target, _) => target,
                _ => Some(addr),
            };
            match target {
                Some(t) if t == addr => {}
                Some(t) if known.contains(&t) => callees.entry(addr).or_default().push(t),
                _ => changes = volatile,
            }
            for s in lifter.stmts.drain(..) {
                match s {
                    Stmt::Assign(v, _, _) if v < LOCATIONS => changes |= 1 << v,
                    Stmt::Asm(..) => changes = volatile,
                    _ => {}
                }
            }
        }
        out.insert(addr, changes & volatile);
    }
    loop {
        let mut stable = true;
        for (addr, called) in &callees {
            let all = called.iter().fold(out[addr], |all, c| all | out[c]);
            stable &= out.insert(*addr, all) == Some(all);
        }
        if stable {
            return out;
        }
    }
}

/// A call whose arguments are not filled in yet.
struct PendingCall {
    block: BlockId,
    stmt: usize,
    signature: Option<Signature>,
    name: Option<String>,
    /// For calls through a pointer: registers prepared for the call.
    prepared: usize,
    /// Registers before the one that has the pointer.
    free: usize,
    /// Reached by a jump: the return address is still on the stack.
    tail: bool,
    /// Most argument slots, when something tells it.
    limit: Option<usize>,
    /// The function removes exactly that many.
    exact: bool,
}

impl PendingCall {
    /// Counts the registers of arguments, with what they hold. What only
    /// passes through says nothing, but few pointers lead to functions without
    /// any parameter.
    fn wait_for(&mut self, holds: &[Holds]) {
        let set = &holds[..holds.iter().position(|h| *h == Holds::Lost).unwrap_or(holds.len()).min(self.free)];
        let waiting = set.iter().rposition(|h| *h == Holds::Waiting).map_or(0, |i| i + 1);
        self.prepared = self.prepared.max(waiting).max(set.len().min(1));
    }
}

/// Whether execution continues after a call.
pub(super) fn returns(cx: &Context, insn: &Insn, target: Option<u64>) -> bool {
    let function = target.and_then(|t| cx.program.functions.get(&t));
    let import = match function {
        Some(f) if f.forwards.is_none() => return f.returns && !cx.program.pack.never_returns(&f.name),
        Some(f) => f.forwards.clone(),
        None => called_import(cx, insn),
    };
    !import.is_some_and(|n| cx.program.pack.never_returns(&n))
}

/// Whether the code after an instruction tests its flags for "below".
fn compares_next(source: &Function, insn: &Insn) -> bool {
    let mut at = insn.end();
    for _ in 0..4 {
        let Some(i) = source.code.get(&at) else { return false };
        if matches!(i.name, "j" | "set" | "cmov") {
            return matches!(i.cond, Some(2 | 3 | 12 | 13));
        }
        if !matches!(i.name, "mov" | "lea") {
            return false;
        }
        at = i.end();
    }
    false
}

fn make_blocks(source: &Function, cx: &Context, func: &mut Func) -> Vec<PendingCall> {
    let abi = cx.program.image.abi;
    let mut pending = Vec::new();
    // Block numbers by start address.
    let mut starts: Vec<u64> = Vec::new();
    let mut previous_end = None;
    let mut fresh = true;
    for (&addr, insn) in &source.code {
        if fresh || source.leaders.contains(&addr) || previous_end != Some(addr) {
            starts.push(addr);
        }
        fresh = insn.stops() || insn.name == "j";
        previous_end = Some(insn.end());
    }
    // The entry must be block 0.
    starts.retain(|&s| s != source.addr);
    starts.insert(0, source.addr);
    let mut index: BTreeMap<u64, BlockId> = starts.iter().enumerate().map(|(i, &a)| (a, i)).collect();
    // A conditional jump to another function is a call in tail position.
    let mut tails: Vec<&Insn> = Vec::new();
    for i in source.instructions().filter(|i| i.name == "j") {
        let Some(t) = i.target().filter(|t| !index.contains_key(t) && cx.program.functions.contains_key(t)) else {
            continue;
        };
        index.insert(t, starts.len() + tails.len());
        tails.push(i);
    }
    let depths = x87::depths(source, cx);
    let x87_result = depths.returns;
    let first_tail = starts.len();
    starts.extend(tails.iter().map(|i| i.addr));

    let several = result_registers(&cx.program.image);
    let second = cx.program.image.second_result();
    let told = &cx.program.image.told;
    let on_stack = !told.returned.is_empty();
    let mut exits = Exits { first: starts.len(), list: Vec::new() };
    let apart = source.ways.values().flatten().any(|w| matches!(w.catch.place, Start::Apart { .. }));
    let kept = apart.then(|| Kept::new(func, cx, source));
    let listed = listed(cx, source);
    let registers = if abi == Abi::X86 || abi.own().is_some() || on_stack { &[][..] } else { int_registers(abi) };
    let mut events: Vec<Vec<Event>> = Vec::new();
    let keeps = stackargs::keeps_room(cx, source);
    let room = if abi == Abi::X86 { makes_room(source) } else { pushes_rax(source) };
    let counts_zero = source.instructions().any(super::recent::is_recent);
    for (id, &start) in starts.iter().enumerate() {
        let tail = id.checked_sub(first_tail).map(|i| tails[i]);
        let mut lifter = Lifter::new(func).with_image(&cx.program.image);
        lifter.counts_zero = counts_zero;
        if let Some(k) = kept.as_ref().filter(|_| id == 0) {
            lifter.stmts.push(Stmt::Assign(k.entry, Expr::Var(RSP.into()), Origins::default()));
        }
        // First statement of each instruction.
        let mut origins: Vec<(usize, u64)> = Vec::new();
        lifter.rounding = depths.rounding.clone();
        lifter.depth = depths.before.get(&start).copied().unwrap_or(0);
        let mut term = Term::Stop;
        let mut written: BTreeSet<usize> = BTreeSet::new();
        let mut done: Vec<Event> = Vec::new();
        let mut at = start;
        loop {
            let Some(insn) = source.code.get(&at) else {
                // Control flow left the known instructions.
                break;
            };
            let first = lifter.stmts.len();
            origins.push((first, insn.addr));
            lifter.compares = abi == Abi::X86 && insn.name == "sbb" && compares_next(source, insn);
            let listing = listed.filter(|l| is_listing(insn, *l));
            if let (Some(l), Some(k), [Operand::Mem(m), Operand::Reg(r)]) = (listing, &kept, &insn.operands[..]) {
                // Where the stack is when the function goes on after a `catch`.
                if m.disp - l == *LISTED.start() && !k.parts.iter().any(|p| (p.0..p.1).contains(&at)) {
                    lifter.stmts.push(Stmt::Assign(k.registers[0].1, Expr::Var(r.num.into()), Origins::default()));
                }
            }
            let flow = match tail {
                _ if listing.is_some() => Flow::Next,
                _ if room == Some(at) => {
                    lifter.move_stack(-i64::from(insn.size));
                    Flow::Next
                }
                Some(jump) => Flow::Jump(jump.target(), None),
                None => match lifter.insn(insn) {
                    Flow::Call(None, pointer) => Flow::Call(cx.reached(insn), pointer),
                    Flow::Jump(None, pointer) if !source.switches.contains_key(&at) => Flow::Jump(cx.reached(insn), pointer),
                    flow => flow,
                },
            };
            for s in &lifter.stmts[first..] {
                if let Stmt::Assign(v, _, _) = s {
                    if *v < LOCATIONS {
                        written.insert(*v);
                    }
                }
            }
            waiting::events(&lifter.stmts[first..], registers, &mut done);
            let mut call = |lifter: &mut Lifter, target: Option<u64>, pointer: Option<Expr>, tail: bool| {
                let (callee, mut signature, name) = resolve_callee(cx, insn, target, pointer);
                let cleanup = stackargs::cleanup(cx, source, keeps, insn, target.or_else(|| cx.shown_by(cx.family(insn.addr)?)), name.as_deref());
                // Nothing follows a jump, so nothing tells what it gives.
                let passes = tail && abi == Abi::X86 && target.is_none() && signature.is_none();
                let on_x87 = depths.results.contains(&insn.addr);
                // The register that has the address of a check does not count either.
                let check = source.guarded.get(&insn.addr).map_or(&[][..], |g| &g.written.operands);
                let used = |r: usize| insn.operands.iter().chain(check).any(|o| matches!(o, Operand::Reg(x) if x.num as usize == r));
                let free = registers.iter().take_while(|r| !used(**r)).count();
                let object = usize::from(cx.program.classes.flow.objects.contains(&insn.addr));
                let prepared = if signature.is_none() && abi.own().is_some() && !on_stack {
                    // Some can still be there since the start.
                    let stays = |r: usize| told.pairs && cx.receives(source.addr, r);
                    int_registers(abi).iter().take_while(|r| (written.contains(r) || stays(**r)) && !used(**r)).count().max(object)
                } else if abi != Abi::X86 && !on_stack {
                    object
                } else {
                    0
                };
                let changes = target.and_then(|t| cx.changes.get(&t)).copied().unwrap_or(u128::MAX);
                if signature.is_none() {
                    done.push(Event::Call(pending.len()));
                }
                // What a function takes is not for the next one.
                let takes = |r: usize| signature.iter().flat_map(|s| &s.params).any(|p| p.place == Place::Register(r));
                done.extend(registers.iter().filter(|r| changes & 1 << **r != 0 || takes(**r)).map(|r| Event::Lose(*r)));
                // The compiler can prepare arguments early, when it knows that
                // the calls before leave them alone.
                let passed = signature.as_ref().map_or(&[][..], |s| &s.params);
                written.retain(|&r| changes & 1 << r == 0 && passed.iter().all(|p| p.place != Place::Register(r)));
                let ends = |n: &String| cx.program.pack.step(n) == Some(Step::End);
                if name.as_ref().is_some_and(|n| cx.program.pack.is_invisible(n) || ends(n)) {
                    // Stack probes keep every register, and so does the rest in practice.
                    // The one of Microsoft compilers for x86 also reserves the memory.
                    if abi == Abi::X86 && name.as_ref().is_some_and(|n| cx.program.pack.reserves_stack(n)) {
                        lifter.set(RSP as usize, Expr::bin(Bin::Sub, 4, Expr::Var(RSP as usize), Expr::Var(RAX as usize)));
                    }
                    return;
                }
                let taken = name.as_ref().filter(|n| cx.program.pack.takes_float(n)).and_then(|_| lifter.take_st());
                if let (Some(top), Some(s)) = (taken, &mut signature) {
                    s.params = vec![Param { place: Place::Register(top), size: 8, float: true, extent: None, walked: false }];
                    s.prototype.iter_mut().for_each(|p| p.params = vec![CType::Float(8)]);
                }
                let signature_more = signature.as_ref().and_then(|s| s.more.clone());
                let certain = signature.as_ref().is_some_and(|s| s.prototype.is_some());
                let returns = signature.as_ref().and_then(|s| s.returns).unwrap_or(Returns::Unknown);
                let stacked = target.map_or_else(|| told.given.get(&insn.addr), |t| told.returned.get(&t));
                let returns = match returns {
                    _ if stacked.is_some() => super::signature::stacked(stacked.map_or(&[], |s| s)).0,
                    Returns::Float(s) if on_x87 => Returns::Float(s),
                    _ if on_x87 => Returns::Float(8),
                    r => r,
                };
                let structure = super::several::structure_from(cx, source, insn, target, tail).filter(|_| stacked.is_none() && !matches!(callee, Callee::Import(_)));
                let structure = structure.map(|(first, more)| (first, signature_more.clone().filter(|m| m.len() == more.len()).unwrap_or(more)));
                let returns = match (returns, &structure) {
                    (Returns::Int(_), Some((Returns::Int(_), _))) | (Returns::Float(_), Some((Returns::Float(_), _))) | (_, None) => returns,
                    (_, Some((first, _))) => *first,
                };
                let (size, float) = match returns {
                    Returns::Float(s) => (s, true),
                    Returns::Int(s) => (s, false),
                    _ => (abi.word(), false),
                };
                let is_import = matches!(callee, Callee::Import(_));
                let call = Call { site: insn.addr, callee, args: Vec::new(), types: Vec::new(), guessed_from: 0, size, float, result: None };
                let call = Expr::Call(Box::new(call));
                let result = lifter.func.new_var(size, Origin::Temp);
                lifter.func.vars[result].float = float;
                // Results come after the parameters.
                let limit = cleanup.limit.filter(|_| !passes).or_else(|| stacked.and_then(|s| s.first()).map(|r| usize::from(r.at) / usize::from(abi.word())));
                pending.push(PendingCall { block: id, stmt: lifter.stmts.len(), signature, name, prepared, free, tail, limit, exact: cleanup.removed > 0 });
                lifter.stmts.push(if returns == Returns::Nothing {
                    Stmt::Eval(call, Origins::default())
                } else {
                    Stmt::Assign(result, call, Origins::default())
                });
                let own = abi.own().is_some();
                let more = signature_more;
                let foreign = certain || is_import;
                let two = target.is_some() || second.is_none() || super::several::gives_two(cx, source, insn, tail);
                for r in clobbered(abi) {
                    let first = if matches!(returns, Returns::Float(_)) { VECTOR } else { RAX as usize };
                    let unset = Expr::Unknown(lifter.func.vars[r].size, insn.addr | UNSET);
                    let pair = second == Some(r) && two && !foreign && !target.is_some_and(|t| super::several::keeps(cx, t, r)) && more.as_ref().is_none_or(|m| !m.is_empty());
                    if let Some(e) = structure.iter().flat_map(|s| &s.1).find(|e| e.register == r) {
                        let value = lifter.result(insn.addr, *e);
                        lifter.stmts.push(Stmt::Assign(r, value, Origins::default()));
                        continue;
                    }
                    if pair || own && (r != first || returns == Returns::Nothing) {
                        // The other results, and what the call leaves in the rest.
                        let extra = match &more {
                            Some(known) => known.iter().find(|e| e.register == r).copied(),
                            None => several.contains(&r).then_some(Extra { register: r, size: 8 }),
                        };
                        let value = match extra {
                            Some(e) => lifter.result(insn.addr, e),
                            None if more.is_some() => unset,
                            None => Expr::Unknown(lifter.func.vars[r].size, 0),
                        };
                        lifter.stmts.push(Stmt::Assign(r, value, Origins::default()));
                        continue;
                    }
                    // The result is assigned even when it only passes through.
                    let holds_result = match returns {
                        Returns::Float(_) => r == VECTOR && !on_x87,
                        Returns::Int(_) => r == RAX as usize,
                        Returns::Nothing if certain => false,
                        // GCC knows which registers its own functions leave alone, and
                        // goes on using what they hold.
                        _ => (r == VECTOR || r == RAX as usize) && changes & 1 << r != 0,
                    };
                    // The call itself changes the register of the return address.
                    let link = abi.is_arm64() && r == usize::from(arm64::LINK);
                    if changes & 1 << r == 0 && !holds_result && !link {
                        continue;
                    }
                    let value = match returns {
                        Returns::Int(8) if r == RDX as usize && abi == Abi::X86 => pairs::high_half(Expr::Var(result)),
                        _ if r == RDX as usize && abi == Abi::X86 => Expr::Unknown(4, insn.addr | HIGH_HALF),
                        Returns::Int(_) | Returns::Unknown if r == RAX as usize => {
                            if size <= abi.word() {
                                Expr::cast(Cast::Zext, size, abi.word(), Expr::Var(result))
                            } else {
                                Expr::cast(Cast::Trunc, size, abi.word(), Expr::Var(result))
                            }
                        }
                        Returns::Float(_) if r == VECTOR && !on_x87 => {
                            let bits = Expr::cast(Cast::FloatToBits, size, size, Expr::Var(result));
                            Expr::cast(Cast::Zext, size, 8, bits)
                        }
                        // The tag tells which call may have produced a float.
                        _ if r == VECTOR => Expr::Unknown(8, insn.addr),
                        Returns::Nothing if r == RAX as usize => Expr::Unknown(abi.word(), insn.addr | NO_RESULT),
                        _ if r != FLAGS => unset,
                        _ => Expr::Unknown(lifter.func.vars[r].size, 0),
                    };
                    lifter.stmts.push(Stmt::Assign(r, value, Origins::default()));
                }
                if let Some(results) = stacked {
                    super::several::put(lifter, insn.addr, results, result, tail);
                }
                if on_x87 {
                    lifter.push_st(Expr::cast(Cast::FloatToFloat, size, 8, Expr::Var(result)));
                }
                if cleanup.removed > 0 {
                    lifter.move_stack(cleanup.removed);
                }
            };
            let next = insn.end();
            let block_of = |a: u64| index.get(&a).copied();
            let results = |lifter: &mut Lifter| {
                if let Some(results) = told.returned.get(&source.addr) {
                    return super::several::left(lifter, results);
                }
                let mut out = vec![Expr::Var(RAX as usize), Expr::Var(if x87_result { FP_STACK } else { VECTOR })];
                if abi == Abi::X86 {
                    out.push(Expr::Var(RDX as usize));
                }
                out.extend(super::several::registers(&cx.program.image));
                out
            };
            match flow {
                Flow::Next => {}
                Flow::Call(Some(target), _) if told.blocks.contains_key(&target) => lifter.block(&told.blocks[&target]),
                // The two ways x86 code finds its own position.
                Flow::Call(Some(target), _) if abi == Abi::X86 && target == next => {
                    lifter.push_word(Expr::Addr(next));
                }
                Flow::Call(Some(target), _)
                    if cx.program.functions.get(&target).is_some_and(|f| f.position_register().is_some()) =>
                {
                    if let Some(r) = cx.program.functions[&target].position_register() {
                        lifter.set(r as usize, Expr::Addr(next));
                    }
                }
                Flow::Call(target, pointer) => {
                    call(&mut lifter, target, pointer, false);
                    let goes_on = source.code.contains_key(&next) && returns(cx, insn, target);
                    if let Some(ways) = source.ways.get(&at) {
                        let after = block_of(next).filter(|_| goes_on);
                        term = Term::Try(after.unwrap_or(NOWHERE), exits.add(insn, ways));
                        break;
                    }
                    if !goes_on {
                        break;
                    }
                    // Goes on now, and comes back here when an error happens.
                    if let (Some(handler), Some(next)) = (source.handlers.get(&at).and_then(|t| block_of(*t)), block_of(next)) {
                        term = Term::Branch(Expr::bin(Bin::Ne, 4, Expr::Var(RAX as usize), Expr::int(0, 4)), handler, next);
                        break;
                    }
                }
                Flow::Return if source.detours.get(&at).is_some_and(|t| index.contains_key(t)) => {
                    // The function of a `catch` goes back to the one around it.
                    match &kept {
                        Some(Kept { listed: Some(listed), registers: [stack, frame], .. }) => {
                            lifter.set(stack.0, Expr::Var(stack.1));
                            lifter.set(frame.0, Expr::bin(Bin::Add, 4, Expr::Var(frame.1), Expr::int(*listed as u64, 4)));
                        }
                        Some(k) => k.registers.iter().for_each(|(register, value)| lifter.set(*register, Expr::Var(*value))),
                        None => lifter.move_stack(4),
                    }
                    term = Term::Jump(index[&source.detours[&at]]);
                    break;
                }
                Flow::Return => {
                    term = Term::Return(results(&mut lifter));
                    break;
                }
                Flow::Stop => break,
                // The source has only one of the two ways.
                Flow::Branch(_, target) if cx.program.image.told.decided.contains_key(&at) => {
                    let taken = cx.program.image.told.decided[&at];
                    if let Some(b) = block_of(if taken { target } else { next }) {
                        term = Term::Jump(b);
                    }
                    break;
                }
                Flow::Branch(c, target) => {
                    if let (Some(yes), Some(no)) = (block_of(target), block_of(next)) {
                        term = if yes == no { Term::Jump(yes) } else { Term::Branch(c, yes, no) };
                    }
                    break;
                }
                Flow::Jump(Some(target), _) if source.code.contains_key(&target) => {
                    if let Some(b) = block_of(target) {
                        term = Term::Jump(b);
                    }
                    break;
                }
                Flow::Jump(target, pointer) => {
                    if let (Some(table), Some(e)) = (source.switches.get(&at), pointer.clone()) {
                        let cases: Vec<(i64, BlockId)> = table
                            .targets
                            .iter()
                            .enumerate()
                            .filter_map(|(i, t)| Some((i as i64, block_of(*t)?)))
                            .collect();
                        lifter.func.maps.extend(table.map.clone());
                        if let Some(&(_, last)) = cases.last() {
                            let one = cases.iter().all(|c| c.1 == last);
                            term = if one { Term::Jump(last) } else { Term::Switch(e, cases, last) };
                        }
                        break;
                    }
                    call(&mut lifter, target, pointer, true);
                    term = Term::Return(results(&mut lifter));
                    break;
                }
            }
            if index.contains_key(&next) {
                term = Term::Jump(index[&next]);
                break;
            }
            at = next;
        }
        let mut stmts = std::mem::take(&mut lifter.stmts);
        for (i, &(first, addr)) in origins.iter().enumerate() {
            let end = origins.get(i + 1).map_or(stmts.len(), |o| o.0);
            // What follows a call only gives its result a name.
            let call = stmts[first..end].iter().position(|s| s.exprs().any(|e| e.has_call()));
            let end = call.map_or(end, |c| first + c + 1);
            stmts[first..end].iter_mut().for_each(|s| s.add_origins(&Origins::at(addr)));
        }
        let last = origins.last().map(|o| o.1).filter(|a| tail.is_some() || source.code[a].stops() || source.code[a].name == "j");
        let from = last.map(Origins::at).unwrap_or_default();
        func.blocks.push(Block { addr: start, phis: Vec::new(), stmts, term, from });
        events.push(done);
    }
    for (n, holds) in waiting::at_calls(&func.blocks, &events, registers) {
        pending[n].wait_for(&holds);
    }
    exits.write(source, kept.as_ref(), cx, func, &index);
    pending
}

/// Stands for the block after a call that never returns.
const NOWHERE: BlockId = usize::MAX;

/// Distance between the stack of a function and what the functions of its
/// `catch` put there.
const APART: i64 = 0x10_0000;

/// What the functions of the `catch` need from the function around them, which
/// has the same registers when it goes on.
struct Kept {
    /// The stack at the start of the function.
    entry: VarId,
    /// The stack and the frame, with the variables that keep them.
    registers: [(VarId, VarId); 2],
    /// The code of the `catch`, which has its own frame.
    parts: Vec<(u64, u64)>,
    /// For x86, where the frame has what the function keeps for exceptions.
    listed: Option<i64>,
}

/// What a function for x86 keeps in its frame for exceptions, before the place
/// that gives the frame to a `catch`: the stack to go back to, the next function
/// of the list, the handler, and the state.
const LISTED: std::ops::RangeInclusive<i64> = -16..=-4;

/// Where the frame of a function for x86 has it.
fn listed(cx: &Context, source: &Function) -> Option<i64> {
    let image = &cx.program.image;
    let protected = image.protected.iter().find(|p| p.start == source.addr);
    protected.filter(|_| image.abi == Abi::X86).and_then(|p| p.frame).map(|f| -i64::from(f.1))
}

/// Compilers for x86 make room for a variable of four bytes with a `push` of
/// `ecx`, whatever it has. Such an instruction does not read a parameter: the
/// function writes there, or gives the address, before it reads this place.
fn makes_room(source: &Function) -> Option<u64> {
    let mut place = None;
    for i in source.instructions().skip_while(|i| i.addr < source.addr).take(16) {
        match (i.name, &i.operands[..], place) {
            ("mov", [Operand::Reg(to), Operand::Reg(from)], None) if to.num == RBP && from.num == RSP => place = Some(0),
            ("push", [Operand::Reg(r)], Some(at)) if r.num == RCX && r.class == RegClass::Gp => {
                let own = |o: &Operand| matches!(o, Operand::Mem(m) if m.base == Some(RBP) && m.index.is_none() && m.segment.is_none() && m.disp == at - 4);
                let first = source.instructions().filter(|n| n.addr > i.addr).find(|n| n.operands.iter().any(own))?;
                let writes = first.name == "lea" || first.name == "mov" && first.operands.first().is_some_and(own);
                return writes.then_some(i.addr);
            }
            ("push", _, Some(at)) => place = Some(at - 4),
            ("mov" | "lea", [Operand::Reg(r), ..], _) if r.num != RCX && r.num != RSP => {}
            ("push", _, None) => {}
            _ => return None,
        }
    }
    None
}

/// Same for x64: functions start with a `push` of `rax`, which has nothing yet.
fn pushes_rax(source: &Function) -> Option<u64> {
    let mut start = source.instructions().skip_while(|i| i.addr < source.addr);
    let pushed = |i: &Insn, which: fn(u8) -> bool| i.name == "push" && matches!(i.operands[..], [Operand::Reg(r)] if r.class == RegClass::Gp && which(r.num));
    start.find(|i| !pushed(i, |r| r != RAX) && i.name != "endbr64" && !is_frame(i)).filter(|i| pushed(i, |r| r == RAX)).map(|i| i.addr)
}

/// `mov rbp, rsp`.
fn is_frame(i: &Insn) -> bool {
    i.name == "mov" && matches!(i.operands[..], [Operand::Reg(to), Operand::Reg(from)] if to.num == RBP && from.num == RSP)
}

/// Whether an instruction only puts the function in the list of those that
/// receive exceptions, takes it out, or changes the state.
fn is_listing(insn: &Insn, listed: i64) -> bool {
    let own = |o: &Operand| match o {
        Operand::Mem(m) => m.segment == Some(4) && m.base.is_none() && m.index.is_none() && m.disp == 0 || m.base == Some(RBP) && m.index.is_none() && m.segment.is_none() && LISTED.contains(&(m.disp - listed)),
        _ => false,
    };
    matches!(insn.name, "mov" | "lea" | "and" | "or") && insn.operands.iter().any(own)
}

impl Kept {
    fn new(func: &mut Func, cx: &Context, source: &Function) -> Kept {
        let word = func.word;
        // Places of the stack that no code uses.
        let mut keep = |n| func.new_var(word, Origin::StackSlot(i64::MIN + n));
        let frame = if cx.program.image.abi.is_arm64() { 29 } else { RBP.into() };
        let parts = source.ways.values().flatten().filter_map(|w| cx.program.part_at(w.start)).collect();
        Kept { entry: keep(0), registers: [(RSP.into(), keep(1)), (frame, keep(2))], parts, listed: listed(cx, source) }
    }

    fn of(&self, register: VarId) -> VarId {
        self.registers.iter().find(|r| r.0 == register).map_or(register, |r| r.1)
    }
}

/// The ways out of calls that throw. Their blocks come after all the others.
struct Exits<'a> {
    first: BlockId,
    list: Vec<(&'a Insn, &'a Way)>,
}

impl<'a> Exits<'a> {
    fn add(&mut self, call: &'a Insn, ways: &'a [Way]) -> Vec<BlockId> {
        let start = self.first + self.list.len();
        self.list.extend(ways.iter().map(|w| (call, w)));
        (start..self.first + self.list.len()).collect()
    }

    /// Each call has its own block for each `catch`, which says what changed on
    /// the way. Then comes the start of the `catch`, which they share.
    fn write(self, source: &Function, kept: Option<&Kept>, cx: &Context, func: &mut Func, index: &BTreeMap<u64, BlockId>) {
        if self.list.is_empty() {
            return;
        }
        let image = &cx.program.image;
        let mut kinds: Vec<(&Way, BlockId)> = Vec::new();
        for (_, w) in &self.list {
            if !kinds.iter().any(|k| k.0.start == w.start && k.0.catch.what == w.catch.what) {
                kinds.push((w, self.first + self.list.len() + kinds.len()));
            }
        }
        for (call, w) in &self.list {
            let mut lifter = Lifter::new(func).with_image(image);
            lifter.move_stack(image.pushed.range(..=call.end() - 1).next_back().map_or(0, |p| i64::from(*p.1)));
            if let Start::Shared { number, .. } = w.catch.place {
                lifter.set(super::caught::received(image.abi).1, Expr::int(number, image.abi.word()));
            }
            for insn in w.path.iter().filter_map(|a| cx.program.decode(*a)) {
                lifter.insn(&insn);
            }
            if let (Start::Apart { .. }, Some(kept)) = (&w.catch.place, kept) {
                // The code that throws can itself be in a `catch`.
                if !kept.parts.iter().any(|p| (p.0..p.1).contains(&call.addr)) {
                    // Functions for x86 say themselves where the stack is then.
                    let changed = usize::from(kept.listed.is_some());
                    lifter.stmts.extend(kept.registers[changed..].iter().map(|(register, value)| Stmt::Assign(*value, Expr::Var(*register), Origins::default())));
                }
                let frame = image.protected.iter().find(|p| p.start == source.addr).and_then(|p| p.frame);
                let (register, before) = frame.unwrap_or((RSP, 0));
                let (second, start) = if image.abi == Abi::X86 {
                    (RBP.into(), Expr::bin(Bin::Sub, 4, Expr::Var(kept.of(register.into())), Expr::int(before.into(), 4)))
                } else if image.abi.is_arm64() {
                    (1, Expr::Var(kept.entry))
                } else {
                    (RDX.into(), Expr::bin(Bin::Sub, 8, Expr::Var(kept.of(register.into())), Expr::int(before.into(), 8)))
                };
                lifter.set(second, start.clone());
                lifter.set(RSP.into(), start);
                lifter.move_stack(-APART);
            }
            // Memory only changes where objects are destroyed.
            let mut stmts = std::mem::take(&mut lifter.stmts);
            stmts.retain(|s| matches!(s, Stmt::Assign(..)));
            let to = kinds.iter().find(|k| k.0.start == w.start && k.0.catch.what == w.catch.what).map_or(0, |k| k.1);
            func.blocks.push(Block { addr: w.start, phis: Vec::new(), stmts, term: Term::Jump(to), from: Origins::default() });
        }
        for (w, _) in &kinds {
            let word = image.abi.word();
            let number = func.caught.len();
            func.caught.push(w.catch.what.clone());
            let call = Call { site: w.start, callee: Callee::Caught(number), args: Vec::new(), types: Vec::new(), guessed_from: 0, size: word, float: false, result: w.catch.what.as_ref().and_then(|t| cx.caught(t)) };
            let object = func.new_var(word, Origin::Temp);
            let mut stmts = vec![Stmt::Assign(object, Expr::Call(Box::new(call)), Origins::default())];
            let register = super::caught::received(image.abi).0;
            match &w.catch.place {
                Start::Shared { .. } => stmts.push(Stmt::Assign(register, Expr::Var(object), Origins::default())),
                Start::Apart { object: Some(at), copied, .. } => {
                    let second = Expr::Var(match image.abi {
                        Abi::X86 => RBP.into(),
                        abi if abi.is_arm64() => 1,
                        _ => RDX.into(),
                    });
                    let addr = Expr::bin(Bin::Add, word, second, Expr::int(*at as u64, word));
                    // Only numbers and addresses are known here with their size.
                    let known = w.catch.what.as_ref().and_then(|t| cx.caught(t));
                    let size = match known {
                        Some(CType::Pointer(t)) if *copied && t.size(word) > 0 => t.size(word),
                        _ => word,
                    };
                    let value = if *copied { Expr::load(Expr::Var(object), size) } else { Expr::Var(object) };
                    stmts.push(Stmt::Store { addr, size, float: false, value, from: Origins::default() });
                }
                Start::Apart { .. } => {}
            }
            func.blocks.push(Block { addr: w.start, phis: Vec::new(), stmts, term: index.get(&w.start).map_or(Term::Stop, |b| Term::Jump(*b)), from: Origins::default() });
        }
        // Calls that never return still need a block to go to.
        let end = func.blocks.len();
        let mut used = false;
        for b in &mut func.blocks {
            for t in b.term.targets_mut().into_iter().filter(|t| **t == NOWHERE) {
                (*t, used) = (end, true);
            }
        }
        if used {
            func.blocks.push(Block { addr: source.addr, phis: Vec::new(), stmts: Vec::new(), term: Term::Stop, from: Origins::default() });
        }
    }
}

/// The import a call reaches, directly or through a copy of its pointer.
pub fn called_import(cx: &Context, insn: &Insn) -> Option<String> {
    match insn.operands.first() {
        Some(Operand::Mem(m)) if m.rip => cx.program.import_at(m.disp as u64).map(str::to_string),
        _ => cx.calls.imports.get(&insn.addr).cloned(),
    }
}

pub(super) fn resolve_callee(
    cx: &Context,
    insn: &Insn,
    target: Option<u64>,
    pointer: Option<Expr>,
) -> (Callee, Option<Signature>, Option<String>) {
    if let Some(t) = target {
        let t = cx.program.behind(t).unwrap_or(t);
        if let Some(f) = cx.program.functions.get(&t) {
            let support = cx.program.image.abi == Abi::X86 && pairs::support_function(f.forwards.as_ref().unwrap_or(&f.name)).is_some();
            if let Some(import) = f.forwards.as_ref().filter(|_| !support) {
                return (Callee::Import(import.clone()), cx.library(import), Some(import.clone()));
            }
            // A specialised copy of a library function with variable arguments
            // still takes them all.
            if let Some((name, _)) = f.name.split_once("_constprop_") {
                if let Some(s) = cx.library(name).filter(|s| s.variadic) {
                    return (Callee::Import(name.to_string()), Some(s), Some(name.to_string()));
                }
            }
            if support {
                let param = |n| Param { place: Place::Stack(n), size: 8, float: false, extent: None, walked: false };
                let signature = Signature { params: vec![param(0), param(2)], returns: Some(Returns::Int(8)), ..Signature::default() };
                return (Callee::Address(t), Some(signature), None);
            }
            // The program's own functions win over library names, unless the
            // name belongs to code the compiler added.
            let library = if cx.program.pack.is_runtime(&f.name) { cx.library(&f.name) } else { None };
            let signature = library.or_else(|| cx.signatures.get(&t).cloned()).or_else(|| cx.of_library(t));
            return (Callee::Address(t), signature.or_else(|| Some(Signature::default())), Some(f.name.clone()));
        }
        return (Callee::Address(t), None, None);
    }
    if let Some(name) = called_import(cx, insn) {
        return (Callee::Import(name.clone()), cx.library(&name), Some(name));
    }
    if let (Some(site), Some(objects)) = (cx.calls.members.get(&insn.addr), cx.objects()) {
        let class = site.class.map_or("object", |c| &objects.classes[c].name);
        let signature = site.member.as_ref().map(|m| Signature::from_prototype(m.prototype(class), cx.program.image.abi));
        return (site.callee(), signature, None);
    }
    let pointer = pointer.unwrap_or(Expr::Unknown(cx.program.image.abi.word(), 0));
    (Callee::Pointer(Box::new(pointer)), cx.virtual_signature(insn.addr), None)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Known {
    Stack(i64),
    Const(u64),
    Addr(u64),
    /// The random value that guards the stack frame.
    Guard,
    /// The address of that value.
    GuardAddress,
}

/// Evaluates an expression to a stack address or constant, when possible.
fn evaluate(e: &Expr, state: &State, word: u8) -> Option<Known> {
    match e {
        Expr::Const(v, _) => Some(Known::Const(*v)),
        Expr::Addr(a) => Some(Known::Addr(*a)),
        Expr::Stack(k) => Some(Known::Stack(*k)),
        Expr::Unknown(s, STACK_GUARD) if *s == word => Some(Known::Guard),
        Expr::Var(v) => state[*v],
        Expr::Load { addr, size, .. } if *size == word => match evaluate(addr, state, word)? {
            Known::Stack(k) => state.slots.get(&k).copied(),
            Known::Addr(a) if Some(a) == state.guard.value => Some(Known::Guard),
            Known::Addr(a) if Some(a) == state.guard.slot => Some(Known::GuardAddress),
            Known::GuardAddress => Some(Known::Guard),
            _ => None,
        },
        Expr::Cast(kind @ (Cast::Zext | Cast::Sext | Cast::Trunc), from, to, x) => match evaluate(x, state, word)? {
            Known::Const(v) if *kind == Cast::Sext => Some(Known::Const(sign_extend(v, *from) as u64 & mask(*to))),
            Known::Const(v) => Some(Known::Const(v & mask(*to))),
            known if *from == *to => Some(known),
            _ => None,
        },
        Expr::Bin(op, size, a, b) if *size == word => {
            let (a, b) = (evaluate(a, state, word)?, evaluate(b, state, word)?);
            let signed = |c: u64| sign_extend(c, word);
            match (op, a, b) {
                (Bin::Add, Known::Stack(k), Known::Const(c)) | (Bin::Add, Known::Const(c), Known::Stack(k)) => {
                    Some(Known::Stack(k.wrapping_add(signed(c))))
                }
                (Bin::Sub, Known::Stack(k), Known::Const(c)) => Some(Known::Stack(k.wrapping_sub(signed(c)))),
                (Bin::Add, Known::Addr(a), Known::Const(c)) | (Bin::Add, Known::Const(c), Known::Addr(a)) => {
                    Some(Known::Addr(a.wrapping_add(c) & mask(word)))
                }
                (Bin::Mul, Known::Const(a), Known::Const(b)) => Some(Known::Const(a.wrapping_mul(b) & mask(word))),
                // Alignment: the stack pointer is one address below a multiple of 16 at entry.
                // Where it is for larger ones changes from call to call, and nothing can depend
                // on it: registers of 32 and 64 bytes only ask for an address that fits them.
                (Bin::And, Known::Stack(k), Known::Const(m)) if signed(m).wrapping_neg() as u64 & mask(word) != 0 && (signed(m).wrapping_neg() as u64).is_power_of_two() => {
                    let align = signed(m).wrapping_neg();
                    let word = i64::from(word);
                    (align <= 64).then(|| Known::Stack((k + word).div_euclid(align) * align - word))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// Known values at one point of a function.
#[derive(Clone, PartialEq, Default)]
struct State {
    vars: Vec<Option<Known>>,
    /// Addresses kept in stack slots, below `limit`.
    slots: BTreeMap<i64, Known>,
    /// Lowest stack address the function uses as a value. Memory from there on
    /// may change through a pointer.
    limit: i64,
    /// Address position independent code reaches its data from. It is not a
    /// value of the program, so no pointer changes its copies.
    got: Option<u64>,
    guard: Guard,
}

impl std::ops::Index<usize> for State {
    type Output = Option<Known>;

    fn index(&self, v: usize) -> &Option<Known> {
        self.vars.get(v).unwrap_or(&None)
    }
}

impl State {
    fn set(&mut self, v: VarId, known: Option<Known>) {
        self.vars.resize(self.vars.len().max(v + 1), None);
        self.vars[v] = known;
    }

    fn apply(&mut self, s: &Stmt, word: u8) {
        match s {
            Stmt::Assign(v, e, _) => self.set(*v, evaluate(e, self, word)),
            Stmt::Store { addr, size, value, .. } => {
                let Some(Known::Stack(k)) = evaluate(addr, self, word) else { return };
                let end = k + i64::from(*size);
                self.slots.retain(|&at, _| at >= end || at + i64::from(word) <= k);
                let value = evaluate(value, self, word);
                if let Some(known @ (Known::Stack(_) | Known::Addr(_))) = value.filter(|_| *size == word) {
                    if k < self.limit || matches!(known, Known::Addr(a) if Some(a) == self.got) {
                        self.slots.insert(k, known);
                    }
                }
            }
            _ => {}
        }
    }

    /// Keeps what is also true in another state. Returns whether it changed.
    fn merge(&mut self, other: &State) -> bool {
        let mut changed = false;
        for (i, o) in self.vars.iter_mut().enumerate() {
            if o.is_some() && *o != other[i] {
                *o = None;
                changed = true;
            }
        }
        let count = self.slots.len();
        self.slots.retain(|k, known| other.slots.get(k) == Some(known));
        changed || self.slots.len() != count
    }
}

/// Stack position of the stack pointer when a function starts. Position 0 is
/// where x86 calls put the return address. ARM64 calls put nothing there, so
/// parameters have the same positions for all.
fn entry_stack(abi: Abi) -> i64 {
    if abi.is_arm64() { 8 } else { 0 }
}

/// Where ARM64 programs for Linux find the random value that guards the frame.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Guard {
    value: Option<u64>,
    /// Entry of the import table that holds the address of the value.
    slot: Option<u64>,
}

fn guard_places(cx: &Context) -> Guard {
    const NAME: &str = "__stack_chk_guard";
    Guard {
        value: cx.program.objects.iter().find(|(a, o)| **a < IMPORTED && o.0 == NAME).map(|o| *o.0),
        slot: cx.program.image.imports.iter().find(|i| i.1.name == NAME).map(|i| *i.0),
    }
}

/// What is known at the start of each block.
fn known_values(func: &Func, abi: Abi, limit: i64, got: Option<u64>, guard: Guard) -> Vec<Option<State>> {
    let mut entry = State { vars: vec![None; LOCATIONS], slots: BTreeMap::new(), limit, got, guard };
    entry.set(RSP as usize, Some(Known::Stack(entry_stack(abi))));
    let mut inputs: Vec<Option<State>> = vec![None; func.blocks.len()];
    inputs[0] = Some(entry);
    let mut queue = vec![0];
    let mut budget = func.blocks.len() * 60 + 100;
    // Registers, and what `Kept` has.
    let lasting = LOCATIONS + func.vars.iter().skip(LOCATIONS).take_while(|v| matches!(v.origin, Origin::StackSlot(_))).count();
    while let Some(b) = queue.pop() {
        budget = budget.saturating_sub(1);
        if budget == 0 {
            break;
        }
        let Some(mut output) = inputs[b].clone() else { continue };
        output.vars.resize(func.vars.len(), None);
        func.blocks[b].stmts.iter().for_each(|s| output.apply(s, func.word));
        output.vars.truncate(lasting);
        for t in func.blocks[b].term.targets() {
            let changed = match &mut inputs[t] {
                Some(old) => old.merge(&output),
                None => {
                    inputs[t] = Some(output.clone());
                    true
                }
            };
            if changed {
                queue.push(t);
            }
        }
    }
    inputs
}

/// Lowest stack address that a register other than the stack and frame
/// pointers receives.
fn lowest_address(func: &Func, inputs: &[Option<State>]) -> i64 {
    let mut lowest = 0;
    for (b, input) in func.blocks.iter().zip(inputs) {
        let Some(mut state) = input.clone() else { continue };
        for s in &b.stmts {
            state.apply(s, func.word);
            if let Stmt::Assign(v, e, _) = s {
                // A copy of the stack pointer serves to write arguments.
                let frame = *v == RSP as usize || matches!(e, Expr::Var(x) if *x == RSP as usize);
                if let (true, Some(Known::Stack(k))) = (*v < VECTOR && !frame, state[*v]) {
                    lowest = lowest.min(k);
                }
            }
        }
    }
    lowest
}

/// Collects where the known values come from that are about to replace the
/// variables of an expression. Moves of the stack pointer say nothing, nor does
/// the address that position independent code starts from.
fn computed(e: &Expr, state: &State, written: &BTreeMap<VarId, Origins>, got: Option<u64>, from: &mut Origins) {
    e.visit(&mut |e| {
        let Expr::Var(v) = e else { return };
        let base = match state[*v] {
            None => true,
            Some(Known::Stack(_)) => [RSP, RBP].map(usize::from).contains(v),
            Some(Known::Addr(a)) => Some(a) == got,
            _ => false,
        };
        if let Some(o) = written.get(v).filter(|_| !base) {
            from.add(o);
        }
    });
}

/// A function that ends in a jump through a pointer leaves its own parameters
/// to the other function, on x86 in the memory where it received them. When the
/// called function removes its arguments, both have the same number. Otherwise
/// the other function can have fewer, and only those written for it are certain.
fn pass_parameters(cx: &Context, func: &Func, removes: bool, inputs: &[Option<State>], pending: &mut [PendingCall]) {
    let abi = cx.program.image.abi;
    let waits = |p: &PendingCall| p.tail && p.signature.is_none() && p.limit.is_none();
    if abi != Abi::X86 || !pending.iter().any(waits) {
        return;
    }
    let word = func.word;
    let first = entry_stack(abi) + i64::from(word);
    let slot = |addr: &Expr, state: &State| match evaluate(addr, state, word) {
        Some(Known::Stack(k)) if k >= first => Some((k - first) / i64::from(word)).filter(|n| *n < MOST_PASSED),
        _ => None,
    };
    let (mut count, mut stored) = (0, BTreeSet::new());
    for (b, input) in func.blocks.iter().zip(inputs) {
        let Some(mut state) = input.clone() else { continue };
        state.vars.resize(func.vars.len(), None);
        for s in &b.stmts {
            for e in s.exprs() {
                e.visit(&mut |e| {
                    if let Expr::Load { addr, .. } = e {
                        count = slot(addr, &state).map_or(count, |n| count.max(n + 1));
                    }
                });
            }
            if let Stmt::Store { addr, .. } = s {
                stored.extend(slot(addr, &state));
            }
            state.apply(s, word);
        }
    }
    let written = (0..).take_while(|n| stored.contains(n)).count();
    let count = if written > 0 && !removes { written } else { written.max(count as usize) };
    for p in pending.iter_mut().filter(|p| waits(p)) {
        p.limit = Some(count);
        p.exact = true;
    }
}

/// Several ways can lead to one call, and each one writes the arguments before
/// it joins the others. Counts those that every way writes.
fn join_parameters(abi: Abi, func: &Func, inputs: &[Option<State>], pending: &mut [PendingCall]) {
    let waits = |p: &PendingCall| !p.tail && p.signature.is_none() && !p.exact;
    if abi != Abi::X86 || !pending.iter().any(waits) {
        return;
    }
    let ways = Ways { func, inputs, before: func.predecessors() };
    for p in pending.iter_mut().filter(|p| waits(p)) {
        let Some(Written { places, top, highest, called: false }) = ways.block(p.block, p.stmt) else { continue };
        let mut all = ways.before(p.block, WAYS).split_off(&highest);
        all.extend(places.iter());
        // Code that does not move the stack pointer for each call has its own
        // variables right after the arguments.
        let sure = |n: usize, pushed: bool| n == 0 || pushed || p.limit.is_some();
        let count = |set: &Places| (0..p.limit.unwrap_or(MOST_PASSED as usize)).take_while(|n| set.get(&(top + 4 * *n as i64)).is_some_and(|pushed| sure(*n, *pushed))).count();
        if count(&all) > count(&places) {
            p.limit = Some(count(&all));
            p.exact = true;
        }
    }
}

/// How many blocks in a row are looked at before a call.
const WAYS: usize = 4;

/// Places of the stack, and whether a `push` wrote each one.
type Places = BTreeMap<i64, bool>;

/// What a block writes to the stack after its last call.
struct Written {
    places: Places,
    /// The stack pointer at the end, and the highest one in the block: what is
    /// below it is gone.
    top: i64,
    highest: i64,
    called: bool,
}

/// What the blocks before a call write to the stack.
struct Ways<'a> {
    func: &'a Func,
    inputs: &'a [Option<State>],
    before: Vec<Vec<BlockId>>,
}

impl Ways<'_> {
    /// What a block does up to a statement.
    fn block(&self, b: BlockId, to: usize) -> Option<Written> {
        let word = self.func.word;
        let mut state = self.inputs[b].clone()?;
        state.vars.resize(self.func.vars.len(), None);
        let pointer = |state: &State| if let Some(Known::Stack(top)) = state[RSP as usize] { Some(top) } else { None };
        let mut out = Written { places: Places::new(), top: 0, highest: pointer(&state)?, called: false };
        // What holds the value that a register had when the function started.
        let mut first: BTreeSet<VarId> = if b == 0 { (0..VECTOR).collect() } else { BTreeSet::new() };
        // The stack pointer just moved down by one place.
        let mut moved = false;
        for s in &self.func.blocks[b].stmts[..to] {
            if s.exprs().into_iter().any(Expr::has_call) {
                out.places.clear();
                out.called = true;
            }
            if let Stmt::Store { addr, size, value, .. } = s {
                // A register that the function saves is no argument.
                let saved = matches!(value, Expr::Var(r) if first.contains(r));
                if let Some(Known::Stack(k)) = evaluate(addr, &state, word).filter(|_| *size >= 4 && !saved) {
                    let pushed = moved && pointer(&state) == Some(k);
                    out.places.extend((0..i64::from(*size) / 4).map(|n| (k + 4 * n, pushed)));
                }
            }
            let before = pointer(&state)?;
            state.apply(s, word);
            if let Stmt::Assign(v, value, _) = s {
                let same = matches!(value, Expr::Var(r) if first.contains(r));
                if same { first.insert(*v) } else { first.remove(v) };
                if *v == RSP as usize {
                    let top = pointer(&state)?;
                    moved = top == before - 4;
                    out.places = out.places.split_off(&top);
                    out.highest = out.highest.max(top);
                }
            }
        }
        out.top = pointer(&state)?;
        Some(out)
    }

    /// The places that all the ways to a block write.
    fn before(&self, b: BlockId, depth: usize) -> Places {
        let mut ways = self.before[b].iter().map(|&q| {
            let Some(mut way) = self.block(q, self.func.blocks[q].stmts.len()) else { return Places::new() };
            if !way.called && depth > 0 {
                let mut places = self.before(q, depth - 1).split_off(&way.highest);
                places.append(&mut way.places);
                way.places = places;
            }
            way.places
        });
        let first = ways.next().unwrap_or_default();
        ways.fold(first, |all, way| all.into_iter().filter_map(|(k, pushed)| Some((k, pushed && *way.get(&k)?))).collect())
    }
}

/// Further than that, it is not a parameter.
const MOST_PASSED: i64 = 32;

fn resolve_stack(cx: &Context, source: &Function, func: &mut Func, pending: &mut [PendingCall]) -> [Option<i64>; 3] {
    let word = func.word;
    let count = func.vars.len();
    let got = cx.program.image.got;
    let abi = cx.program.image.abi;
    let guard = if abi.is_arm64() { guard_places(cx) } else { Guard::default() };
    let mut inputs = known_values(func, abi, i64::MIN, None, guard);
    let addresses = func.blocks.iter().flat_map(|b| &b.stmts).any(|s| {
        matches!(s, Stmt::Store { addr: Expr::Var(_) | Expr::Bin(..), size, .. } if *size == word)
    });
    if addresses {
        inputs = known_values(func, abi, lowest_address(func, &inputs), got, guard);
    }
    let described = cx.program.symbols.functions.get(&func.addr).is_some_and(|f| !f.locals.is_empty());
    let frame = if described { frame_registers(func, abi, &inputs) } else { [None; 3] };
    let on_stack = abi == Abi::X86 || !cx.program.image.told.returned.is_empty();
    let removes = cx.program.image.format == Format::Pe && !source.instructions().any(|i| i.name == "ret" && i.operands.is_empty());
    pass_parameters(cx, func, removes, &inputs, pending);
    join_parameters(abi, func, &inputs, pending);
    for b in 0..func.blocks.len() {
        let mut state = inputs[b].clone().unwrap_or_default();
        state.vars.resize(count, None);
        let mut stmts = std::mem::take(&mut func.blocks[b].stmts);
        let mut outgoing = Outgoing::default();
        // Where the value of each variable was computed in this block.
        let mut written: BTreeMap<VarId, Origins> = BTreeMap::new();
        for i in 0..stmts.len() {
            let (before, rest) = stmts.split_at_mut(i);
            let s = &mut rest[0];
            let mut from = Origins::default();
            if let Some(p) = pending.iter_mut().find(|p| p.block == b && p.stmt == i) {
                let (Stmt::Assign(_, Expr::Call(call), _) | Stmt::Eval(Expr::Call(call), _)) = s else { continue };
                if on_stack && p.signature.is_none() {
                    prepare_stack(p, &outgoing, &state, word);
                }
                fill_arguments(cx, abi, call, p, &state, &outgoing);
                call.args.iter().for_each(|a| computed(a, &state, &written, got, &mut from));
                for a in &mut call.args {
                    let (Expr::Load { .. } | Expr::Cast(Cast::BitsToFloat, ..)) = a else { continue };
                    let load = if let Expr::Cast(_, _, _, x) = a { &mut **x } else { a };
                    let Expr::Load { addr, size, .. } = load else { continue };
                    let Some(Known::Stack(k)) = evaluate(addr, &state, word) else { continue };
                    if let Some(value) = outgoing.take(func, before, k, *size).filter(|_| on_stack) {
                        *load = value;
                    }
                }
                from.add(&std::mem::take(&mut outgoing.taken));
                for a in &mut call.args {
                    let size = func.size_of(a);
                    if let Some(Known::Const(v)) = evaluate(a, &state, word) {
                        *a = Expr::int(v, size);
                    }
                }
            }
            if let Stmt::Assign(_, e @ Expr::Call(_), _) = s {
                if let Some(whole) = support_operation(cx, e) {
                    *e = whole;
                }
            }
            for e in s.exprs_mut() {
                computed(e, &state, &written, got, &mut from);
                substitute(e, &state, word, cx.program.image.got);
                simplify(e, func);
            }
            s.add_origins(&from);
            if let Stmt::Assign(v, _, from) = s {
                written.insert(*v, from.clone());
            }
            if let (Stmt::Store { value, .. }, Some(_)) = (&mut *s, cx.objects()) {
                // The type of a variant can come from a register.
                if let Some(Known::Const(c)) = evaluate(value, &state, word) {
                    *value = Expr::int(c, func.size_of(value));
                }
            }
            if let Stmt::Assign(v, e @ Expr::Call(_), _) = s {
                let Expr::Call(call) = e else { continue };
                let to = objects::returned_address(cx, call).and_then(|i| call.args.get(i));
                state.set(*v, to.and_then(|to| evaluate(to, &state, word)));
            } else if let Stmt::Assign(v, e, _) = s {
                let known = evaluate(e, &state, word);
                match known {
                    Some(Known::Stack(k)) => *e = Expr::Stack(k),
                    // The program never returns these on purpose.
                    Some(Known::Guard) => *e = Expr::Unknown(word, STACK_GUARD),
                    Some(Known::GuardAddress) => *e = Expr::Unknown(word, 0),
                    _ => {}
                }
                if let (true, Some(Known::Stack(k))) = (*v == RSP as usize, known) {
                    func.bottom = func.bottom.min(k);
                }
                state.set(*v, known);
            } else {
                state.apply(s, word);
            }
            if on_stack {
                let known = match s {
                    Stmt::Store { value, .. } => evaluate(value, &state, word),
                    _ => None,
                };
                outgoing.note(i, s, known);
            }
        }
        // The stack pointer has no meaning in the output.
        stmts.retain(|s| !matches!(s, Stmt::Assign(v, _, _) if *v == RSP as usize) && !matches!(s, Stmt::Eval(Expr::Const(..), _)));
        func.blocks[b].stmts = stmts;
        let mut term = std::mem::replace(&mut func.blocks[b].term, Term::Stop);
        for e in term.exprs_mut() {
            computed(e, &state, &written, got, &mut func.blocks[b].from);
            substitute(e, &state, word, cx.program.image.got);
            simplify(e, func);
        }
        func.blocks[b].term = term;
    }
    frame
}

/// Calls to compiler support functions for 64-bit values are plain operations.
fn support_operation(cx: &Context, e: &Expr) -> Option<Expr> {
    let Expr::Call(call) = e else { return None };
    let Callee::Address(a) = call.callee else { return None };
    let f = cx.program.functions.get(&a)?;
    let op = pairs::support_function(f.forwards.as_ref().unwrap_or(&f.name))?;
    match &call.args[..] {
        [a, b] if cx.program.image.abi == Abi::X86 => Some(Expr::bin(op, 8, a.clone(), b.clone())),
        _ => None,
    }
}

fn substitute(e: &mut Expr, state: &State, word: u8, got: Option<u64>) {
    e.visit_mut(&mut |e| {
        if let Expr::Var(v) = e {
            match state[*v] {
                Some(Known::Stack(k)) => *e = Expr::Stack(k),
                Some(Known::Guard) => *e = Expr::Unknown(word, STACK_GUARD),
                // Position independent x86 code keeps an address in a register.
                Some(Known::Addr(a)) if word == 4 => *e = Expr::Addr(a),
                _ => {}
            }
        } else if let Expr::Load { addr, size: 4, .. } = e {
            // With few registers, compilers keep addresses in the stack itself.
            let Expr::Stack(k) = **addr else { return };
            match state.slots.get(&k) {
                Some(Known::Stack(k)) => *e = Expr::Stack(*k),
                Some(Known::Addr(a)) if Some(*a) == got => *e = Expr::Addr(*a),
                _ => {}
            }
        }
    });
}

/// Decides which values written to the stack are arguments of a call to a
/// function nothing is known about.
fn prepare_stack(p: &mut PendingCall, outgoing: &Outgoing, state: &State, word: u8) {
    let Some(Known::Stack(top)) = state[RSP as usize] else { return };
    let top = top + if p.tail { i64::from(word) } else { 0 };
    let mut slot = 0;
    let mut params = Vec::new();
    for size in outgoing.prepared(top, p.limit, word) {
        // Only the x87 unit stores 8 bytes at once.
        params.push(Param { place: Place::Stack(slot), size, float: size == 8 && word == 4, extent: None, walked: false });
        slot += usize::from(size.div_ceil(word));
    }
    // The code can check something between two arguments.
    let missing = p.limit.filter(|_| p.exact).unwrap_or(0).saturating_sub(slot);
    params.extend((slot..slot + missing).map(|n| Param { place: Place::Stack(n), size: word, float: false, extent: None, walked: false }));
    p.signature = Some(Signature { params, ..Signature::default() });
}

fn fill_arguments(cx: &Context, abi: Abi, call: &mut Call, p: &PendingCall, state: &State, outgoing: &Outgoing) {
    let word = abi.word();
    let tail = p.tail && !abi.is_arm64();
    let argument = |place: Place, size: u8, float: bool| match place {
        Place::Register(r) => {
            let bits = Expr::cast(Cast::Trunc, if r < VECTOR { word } else { 8 }, size, Expr::Var(r));
            if float { Expr::cast(Cast::BitsToFloat, size, size, bits) } else { bits }
        }
        Place::Stack(n) => {
            let distance = (n as u64 + u64::from(tail)) * u64::from(word);
            let addr = Expr::bin(Bin::Add, word, Expr::Var(RSP as usize), Expr::int(distance, word));
            // A variant is followed by its address.
            if abi == Abi::X86 && size == VARIANT_SIZE {
                return addr;
            }
            let bits = Expr::load(addr, size);
            if float { Expr::cast(Cast::BitsToFloat, size, size, bits) } else { bits }
        }
        // The emitter adds them.
        Place::Result(_) => Expr::Unknown(size, 0),
    };
    let known = |place: Place| match place {
        Place::Register(r) => state[r],
        Place::Stack(n) => match state[RSP as usize] {
            Some(Known::Stack(top)) => outgoing.known(top + (n as i64 + i64::from(tail)) * i64::from(word)),
            _ => None,
        },
        Place::Result(_) => None,
    };
    call_arguments(cx, abi, call, p, &known, &argument);
    let hardened = p.name.as_deref().and_then(|n| cx.program.pack.unchecked(n));
    if let Some((name, extra)) = hardened {
        for &i in extra.iter().rev() {
            if i >= call.args.len() {
                continue;
            }
            call.args.remove(i);
            call.types.remove(i);
            call.guessed_from = call.guessed_from.saturating_sub(1);
        }
        call.callee = Callee::Import(name.to_string());
    }
}

/// More than any call of a source has.
const MOST_VALUES: u64 = 60;

fn call_arguments(
    cx: &Context,
    abi: Abi,
    call: &mut Call,
    p: &PendingCall,
    known_at: &dyn Fn(Place) -> Option<Known>,
    argument: &dyn Fn(Place, u8, bool) -> Expr,
) {
    let Some(signature) = &p.signature else {
        call.args = int_registers(abi)[..p.prepared].iter().map(|&r| Expr::Var(r)).collect();
        // The object of a virtual call is certain.
        call.guessed_from = cx.program.classes.flow.objects.contains(&call.site).into();
        return;
    };
    let mut kinds: Vec<(u8, bool)> = signature.params.iter().map(|q| (q.size, q.float)).collect();
    call.args = signature.params.iter().map(|q| argument(q.place, q.size, q.float)).collect();
    call.guessed_from = call.args.len();
    if let Some(p) = &signature.prototype {
        call.types = p.params.clone();
    } else if signature.variadic {
        call.types = vec![CType::Void; signature.params.len()];
    }
    // The object of a library that the program includes.
    let given = &cx.program.image.told.types.receives;
    let object = given.get(&call.site).or_else(|| if let Callee::Address(f) = call.callee { given.get(&f) } else { None });
    if let Some(t) = object.filter(|_| !call.args.is_empty()) {
        call.types.resize(call.args.len().max(call.types.len()), CType::Void);
        call.types[0] = t.clone();
    }
    if !signature.variadic {
        return;
    }
    let last = signature.params.last();
    let meaning = p.name.as_deref().and_then(|n| cx.program.pack.meaning(n));
    if let (Some(Meaning::Free { list: true }), Some(Param { place: Place::Stack(slot), .. })) = (meaning, last) {
        if let Some(Known::Const(n)) = last.and_then(|q| known_at(q.place)).filter(|n| matches!(n, Known::Const(n) if *n <= MOST_VALUES)) {
            call.args.extend((1..=n as usize).map(|i| argument(Place::Stack(slot + i), 4, false)));
            call.guessed_from = call.args.len();
        }
        return;
    }
    let counted = p.name.as_deref().and_then(|n| cx.program.pack.meaning(n)).filter(|m| m.has_values());
    if let (Some(_), Some(Param { place: Place::Stack(slot), .. })) = (counted, last) {
        // The last parameter tells how many variants follow it.
        let count = match last.and_then(|q| known_at(q.place)) {
            Some(Known::Const(n)) if n <= MOST_VALUES => n as usize,
            _ => 0,
        };
        for i in 0..count {
            call.args.push(argument(Place::Stack(slot + 1 + 4 * i), VARIANT_SIZE, false));
            call.types.push(variant());
        }
        call.guessed_from = call.args.len();
        return;
    }
    // The format string gives the number and types of the other arguments.
    let format = signature.params.last().and_then(|q| known_at(q.place));
    let text = match format {
        Some(Known::Addr(a) | Known::Const(a)) => cx.program.image.c_string(a),
        _ => None,
    };
    let scan = p.name.as_ref().is_some_and(|n| n.contains("scanf"));
    let types = text.and_then(|t| format_arguments(&t, scan, abi));
    let known: Vec<Option<u64>> = signature
        .params
        .iter()
        .map(|q| match known_at(q.place) {
            Some(Known::Const(v)) => Some(v & mask(q.size)),
            _ => None,
        })
        .collect();
    let extra = p.name.as_deref().and_then(|n| cx.program.pack.extra_arguments(n, &known, &cx.program.image));
    let types = types.or_else(|| extra.map(|n| vec![CType::Int(abi.word(), true); n]));
    let guessed = types.is_none();
    let types = types.unwrap_or_else(|| {
        // Without a format, keep the integer registers whose value is known.
        let used = kinds.iter().filter(|k| !k.1).count();
        vec![CType::Int(abi.word(), true); int_registers(abi).len().saturating_sub(used)]
    });
    call.types.extend(types.iter().cloned());
    kinds.extend(types.iter().map(|t| (t.size(abi.word()), t.is_float())));
    let fixed = call.args.len();
    // On Windows for ARM64, these functions receive everything in general registers.
    let general: Vec<(u8, bool)> = kinds.iter().map(|k| (k.0, k.1 && abi != Abi::WinArm64)).collect();
    for (place, (size, float)) in places(abi, &general).into_iter().zip(&kinds).skip(fixed) {
        call.args.push(argument(place, *size, *float));
    }
    call.guessed_from = if guessed { fixed } else { call.args.len() };
}

/// Removes assignments to locations and temporaries that nothing reads.
fn remove_dead_assignments(func: &mut Func) {
    let n = func.vars.len();
    let mut live_in: Vec<Vec<bool>> = vec![vec![false; LOCATIONS]; func.blocks.len()];
    let read = |e: &Expr, live: &mut Vec<bool>| {
        e.visit(&mut |e| {
            if let Expr::Var(v) = e {
                live[*v] = true;
            }
        })
    };
    let live_out = |func: &Func, b: BlockId, live_in: &[Vec<bool>]| {
        let mut live = vec![false; n];
        for t in func.blocks[b].term.targets() {
            for (l, i) in live.iter_mut().zip(&live_in[t]) {
                *l |= *i;
            }
        }
        for e in func.blocks[b].term.exprs() {
            read(e, &mut live);
        }
        live
    };
    let step = |s: &Stmt, live: &mut Vec<bool>| -> bool {
        if let Stmt::Assign(v, e, _) = s {
            if !live[*v] && !e.has_call() {
                return false;
            }
            live[*v] = false;
        }
        s.exprs().into_iter().for_each(|e| read(e, live));
        true
    };
    let mut changed = true;
    while changed {
        changed = false;
        for b in (0..func.blocks.len()).rev() {
            let mut live = live_out(func, b, &live_in);
            for s in func.blocks[b].stmts.iter().rev() {
                step(s, &mut live);
            }
            live.truncate(LOCATIONS);
            if live != live_in[b] {
                live_in[b] = live;
                changed = true;
            }
        }
    }
    for b in 0..func.blocks.len() {
        let mut live = live_out(func, b, &live_in);
        let mut stmts = std::mem::take(&mut func.blocks[b].stmts);
        stmts.reverse();
        stmts.retain(|s| step(s, &mut live));
        stmts.reverse();
        func.blocks[b].stmts = stmts;
    }
}

fn entry_register(e: &Expr) -> Option<usize> {
    match e {
        Expr::Var(v) if *v < LOCATIONS => Some(*v),
        Expr::Cast(Cast::Trunc, _, _, x) => entry_register(x),
        _ => None,
    }
}

/// ARM64 code computes `array + index` in a register, then reads at a distance
/// from it. Joining both shows which part of the frame it reaches.
fn join_indexed_addresses(func: &mut Func) {
    fn join(addr: &mut Expr, sums: &BTreeMap<VarId, (i64, Expr)>) {
        let (base, by) = match &*addr {
            Expr::Bin(Bin::Add, 8, x, c) => (&**x, c.as_const()),
            Expr::Bin(Bin::Sub, 8, x, c) => (&**x, c.as_const().map(u64::wrapping_neg)),
            x => (x, Some(0)),
        };
        if let (Expr::Var(v), Some(by)) = (base, by) {
            if let Some((k, index)) = sums.get(v) {
                *addr = Expr::bin(Bin::Add, 8, Expr::Stack(k.wrapping_add(by as i64)), index.clone());
            }
        }
    }
    for b in 0..func.blocks.len() {
        // Registers that hold `array + index`.
        let mut sums: BTreeMap<VarId, (i64, Expr)> = BTreeMap::new();
        let mut out = Vec::new();
        for mut s in std::mem::take(&mut func.blocks[b].stmts) {
            for e in s.exprs_mut() {
                e.visit_mut(&mut |e| {
                    if let Expr::Load { addr, .. } = e {
                        join(addr, &sums);
                    }
                });
            }
            match &mut s {
                Stmt::Store { addr, .. } => join(addr, &sums),
                Stmt::Assign(v, e, from) => {
                    let v = *v;
                    sums.remove(&v);
                    // The index is often a counter that changes before the access.
                    for (_, index) in sums.values_mut().filter(|s| s.1.any(&mut |e| *e == Expr::Var(v))) {
                        let kept = func.new_var(8, Origin::Temp);
                        out.push(Stmt::Assign(kept, std::mem::replace(index, Expr::Var(kept)), from.clone()));
                    }
                    if let Expr::Bin(Bin::Add, 8, array, index) = e {
                        let plain = !index.reads_memory() && !index.has_call() && !index.any(&mut |e| *e == Expr::Var(v));
                        if let (Expr::Stack(k), true) = (&**array, plain) {
                            sums.insert(v, (*k, (**index).clone()));
                        }
                    }
                }
                _ => {}
            }
            out.push(s);
        }
        func.blocks[b].stmts = out;
    }
}

/// Order in which parameter registers are first saved. Unoptimised code saves
/// them in the order of the source declaration.
fn save_order(func: &Func, abi: Abi) -> Vec<(usize, u8)> {
    let mut out = Vec::new();
    let mut changed: BTreeSet<VarId> = BTreeSet::new();
    for s in &func.blocks[0].stmts {
        if let Stmt::Assign(v, _, _) = s {
            changed.insert(*v);
        }
        match s {
            Stmt::Store { addr: Expr::Stack(_), value, size, .. } => {
                if let Some(r) = entry_register(value).filter(|r| !changed.contains(r)) {
                    let argument = int_registers(abi).contains(&r) || float_registers(abi).contains(&r);
                    if argument && !out.iter().any(|o: &(usize, u8)| o.0 == r) {
                        out.push((r, *size));
                    }
                }
            }
            Stmt::Assign(_, e, _) if e.has_call() => break,
            Stmt::Eval(_, _) => break,
            _ => {}
        }
    }
    out
}

#[derive(Default, Clone)]
struct Slot {
    sizes: BTreeSet<u8>,
    written: BTreeSet<u8>,
    reads: usize,
    /// Used like a plain variable: changed in place, compared, or a saved register.
    scalar: bool,
    /// Holds a parameter, as it came.
    received: bool,
    /// May be read before any direct write, so something else wrote it.
    outside: bool,
}

/// Damaged code can reach any distance above the stack.
const MAX_STACK_PARAMS: i64 = 127;

/// The slot that keeps the random guard of the stack frame is not part of the
/// program. Returns its position.
fn remove_guard(func: &mut Func) -> Option<i64> {
    let guard = |s: &Stmt| match s {
        Stmt::Store { addr: Expr::Stack(k), value: Expr::Unknown(_, STACK_GUARD), .. } => Some(*k),
        _ => None,
    };
    let slot = func.blocks.iter().flat_map(|b| &b.stmts).find_map(guard)?;
    for b in &mut func.blocks {
        b.stmts.retain(|s| guard(s) != Some(slot));
    }
    let word = func.word;
    func.for_each_expr_mut(&mut |e| {
        e.visit_mut(&mut |e| {
            if matches!(e, Expr::Load { addr, size, .. } if *size == word && **addr == Expr::Stack(slot)) {
                *e = Expr::Unknown(word, STACK_GUARD);
            }
        })
    });
    Some(slot)
}

/// `kept` are the slots that must stay in memory.
fn promote_slots(cx: &Context, func: &mut Func, locals: &[NamedSlot], kept: &BTreeSet<i64>, whole: &[StackObject]) -> (Vec<StackObject>, BTreeMap<usize, VarId>) {
    let guard = remove_guard(func);
    // Nothing of the source is above the frame of the caller.
    let told = &cx.program.image.told;
    if told.clears {
        drop_replaced(func);
    }
    let frame_end = if told.clears && func.word == 8 && !cx.program.image.abi.is_arm64() && drop_saved_frame(func) { -i64::from(func.word) } else { entry_stack(cx.program.image.abi) };
    let escapes = collect_escapes(cx, func);
    if func.word == 4 {
        stackargs::widen(func, &|k| escapes.contains_key(&k));
    }
    separate_arguments(func);
    let slots = collect_slots(func, frame_end, cx.program.image.abi);
    let mut objects: Vec<StackObject> = Vec::new();

    // Slots accessed with overlapping ranges are kept in memory.
    let ordered: Vec<(&i64, &Slot)> = slots.iter().collect();
    for (i, (&k, s)) in ordered.iter().enumerate() {
        let largest = s.sizes.last().copied().unwrap_or(1);
        let mut end = k + i64::from(largest);
        let partial_write = s.written.iter().any(|&w| w < largest);
        let mut overlaps = false;
        for (&k2, s2) in &ordered[i + 1..] {
            if k2 >= end {
                break;
            }
            overlaps = true;
            end = end.max(k2 + i64::from(s2.sizes.last().copied().unwrap_or(1)));
        }
        // Such code never reads more than it wrote.
        let partial_write = partial_write && (!func.loose || escapes.contains_key(&k));
        if partial_write || overlaps || kept.contains(&k) {
            objects.push(StackObject { start: k, end });
        }
    }

    // The end of an array, kept in a register to stop a loop, is no object.
    // Languages with a garbage collector never point after an array.
    let only_kept = if told.clears { BTreeSet::new() } else { addresses_only_kept(func, &escapes) };
    let starts: Vec<i64> =
        escapes.keys().copied().filter(|k| !only_kept.contains(k)).collect();
    for (i, &start) in starts.iter().enumerate() {
        let boundary = match starts.get(i + 1) {
            Some(&next) => next,
            None if start < frame_end => frame_end,
            None => i64::MAX,
        };
        let boundary = guard.filter(|&g| g > start).map_or(boundary, |g| g.min(boundary));
        let (known, exact) = escapes[&start];
        if let Some(l) = locals.iter().find(|l| (l.start..l.end).contains(&start)) {
            // Another variable, unknown to the symbols, can use the same memory.
            objects.push(StackObject { start: l.start, end: l.end.max(start + known as i64) });
            continue;
        }
        if known > 0 {
            objects.push(StackObject { start, end: start + known as i64 });
        }
        if exact {
            continue;
        }
        // Unknown extent: decide which following slots belong to the object.
        let direct = slots.get(&start).map_or(0, |s| i64::from(s.sizes.last().copied().unwrap_or(0)));
        let mut end = start + direct;
        let mut stop = boundary;
        for (&k, s) in slots.range(start + 1..boundary) {
            let adjacent = direct > 0 && k == end;
            let member = s.outside || s.reads == 0 || (adjacent && !s.scalar);
            // Optimised code has no reason to keep a parameter that it never
            // reads: whoever receives the object reads it.
            let given = s.received && s.reads == 0 && adjacent;
            if s.scalar && !s.outside && !given || !member {
                stop = k;
                break;
            }
            end = k + i64::from(s.sizes.last().copied().unwrap_or(1));
        }
        if stop == i64::MAX {
            stop = end.max(start + 8);
        }
        objects.push(StackObject { start, end: stop.max(end) });
    }
    // `a[i]` and `a[i + 1]` reach the same array from two addresses.
    let mut reached: BTreeMap<String, i64> = BTreeMap::new();
    for (k, index) in indexed_accesses(func) {
        let first = *reached.entry(index).or_insert(k);
        let (low, high) = (k.min(first), k.max(first));
        if word_apart(high - low) {
            objects.push(StackObject { start: low, end: high + 1 });
        }
    }
    // `a[i - 3]` is compiled as an access before the array. Nothing is stored
    // at that place itself, so it belongs to what follows.
    // Frames of 32-bit code have no gaps, so a larger one is an array.
    let max_bias = if func.word == 4 { 12 } else { MAX_BIAS };
    for start in indexed_bases(func) {
        let next = starts.iter().chain(slots.keys()).copied().filter(|&k| k > start).min();
        if let Some(next) = next.filter(|n| !slots.contains_key(&start) && n - start <= max_bias) {
            objects.push(StackObject { start, end: next + 1 });
        }
    }
    objects.extend(below_frame(func));
    objects.extend(texts(cx, func));
    objects.extend(whole.iter().cloned());
    // Structures and arrays stay whole, even when only some parts are used.
    // Those that the function receives are its parameters, one for each part.
    let received = |l: &&NamedSlot| l.start >= i64::from(func.word) && !escapes.keys().any(|k| (l.start..l.end).contains(k));
    let whole = locals.iter().filter(|l| matches!(l.t, CType::Record(_) | CType::Array(..)) && !received(l));
    objects.extend(whole.map(|l| StackObject { start: l.start, end: l.end }));
    objects.sort_by_key(|o| (o.start, o.end));
    let mut merged: Vec<StackObject> = Vec::new();
    for o in objects {
        match merged.last_mut() {
            Some(last) if o.start < last.end => last.end = last.end.max(o.end),
            _ => merged.push(o),
        }
    }
    // A slot at the end is part of the object as a whole, and so is one that
    // starts before it.
    for o in &mut merged {
        let before = slots.range(o.start - 16..o.start).find(|(&k, s)| k + i64::from(s.sizes.last().copied().unwrap_or(1)) > o.start);
        o.start = before.map_or(o.start, |b| *b.0);
        for (&k, s) in slots.range(o.start..o.end) {
            o.end = o.end.max(k + i64::from(s.sizes.last().copied().unwrap_or(1)));
        }
    }

    // Everything else becomes a variable.
    let mut variables: BTreeMap<i64, VarId> = BTreeMap::new();
    for (&k, s) in &slots {
        let size = s.sizes.last().copied().unwrap_or(func.word);
        if !merged.iter().any(|o| k < o.end && k + i64::from(size) > o.start) {
            variables.insert(k, func.new_var(size, Origin::StackSlot(k)));
        }
    }
    let sizes: BTreeMap<i64, u8> = variables.iter().map(|(&k, &v)| (k, func.vars[v].size)).collect();
    func.for_each_expr_mut(&mut |e| {
        e.visit_mut(&mut |e| {
            if let Expr::Load { addr, size, float } = e {
                if let Expr::Stack(k) = **addr {
                    if let Some(&v) = variables.get(&k) {
                        let (size, float) = (*size, *float);
                        *e = Expr::cast(Cast::Trunc, sizes[&k], size, Expr::Var(v));
                        if float {
                            *e = Expr::cast(Cast::BitsToFloat, size, size, e.clone());
                        }
                    }
                }
            }
        })
    });
    for b in &mut func.blocks {
        for s in &mut b.stmts {
            if let Stmt::Store { addr: Expr::Stack(k), value, from, size, float } = s {
                if let Some(&v) = variables.get(k) {
                    if *size < sizes[k] {
                        let bits = if *float { Expr::cast(Cast::FloatToBits, *size, *size, value.clone()) } else { value.clone() };
                        *value = Expr::cast(Cast::Zext, *size, sizes[k], bits);
                    }
                    *s = Stmt::Assign(v, value.clone(), from.clone());
                }
            }
        }
    }
    let word = i64::from(func.word);
    let params = variables
        .iter()
        .filter(|(&k, _)| (word..=word * MAX_STACK_PARAMS).contains(&k) && k % word == 0)
        .map(|(&k, &v)| ((k / word - 1) as usize, v))
        .collect();
    (merged, params)
}

/// The texts of a library that start with the address of their own memory, or
/// that the program compares with it.
fn texts(cx: &Context, func: &Func) -> Vec<StackObject> {
    let Some(text) = cx.program.pack.text_object(&cx.program.image).filter(|t| t.small > t.text) else { return Vec::new() };
    /// What a register holds: an address of the stack, or what is there.
    #[derive(Clone, Copy, PartialEq)]
    enum Held {
        Address(i64),
        Content(i64),
    }
    let mut out = Vec::new();
    let inside = (text.small - text.text) as i64;
    for b in &func.blocks {
        let mut held: BTreeMap<VarId, Held> = BTreeMap::new();
        let known = |held: &BTreeMap<VarId, Held>, e: &Expr| match e {
            Expr::Stack(k) => Some(Held::Address(*k)),
            Expr::Load { addr, size, .. } if *size == func.word => if let Expr::Stack(k) = **addr { Some(Held::Content(k)) } else { None },
            Expr::Var(x) => held.get(x).copied(),
            _ => None,
        };
        let mut note = |place: i64, address: Option<Held>| {
            if address == Some(Held::Address(place + inside)) {
                let start = place - text.text as i64;
                out.push(StackObject { start, end: start + text.size as i64 });
            }
        };
        let compared = |held: &BTreeMap<VarId, Held>, e: &Expr, note: &mut dyn FnMut(i64, Option<Held>)| {
            e.visit(&mut |e| {
                let (Expr::Flags { op: FlagOp::Sub, a, b, .. } | Expr::Bin(Bin::Eq | Bin::Ne, _, a, b)) = e else { return };
                for (x, y) in [(a, b), (b, a)] {
                    if let Some(Held::Content(k)) = known(held, x) {
                        note(k, known(held, y));
                    }
                }
            })
        };
        for s in &b.stmts {
            s.exprs().into_iter().for_each(|e| compared(&held, e, &mut note));
            match s {
                Stmt::Assign(v, e, _) => {
                    let value = known(&held, e);
                    held.remove(v);
                    held.extend(value.map(|k| (*v, k)));
                }
                Stmt::Store { addr: Expr::Stack(k), value, .. } => note(*k, known(&held, value)),
                _ => {}
            }
        }
        b.term.exprs().into_iter().for_each(|e| compared(&held, e, &mut note));
    }
    // The address of a text can be just before it: what looks like the memory of
    // a first text is then the text itself.
    let starts: BTreeSet<i64> = out.iter().map(|o| o.start).collect();
    out.retain(|o| !starts.contains(&(o.start + inside)));
    out
}

/// The bottom of the frame holds the arguments of each call in turn. When they
/// have different sizes, each one becomes a variable of its own.
fn separate_arguments(func: &mut Func) {
    // Nothing that is reached through a pointer is below the first address
    // that is used as a value.
    let mut lowest = i64::MAX;
    let mut slots: BTreeMap<i64, BTreeSet<u8>> = BTreeMap::new();
    let mut look = |e: &Expr, whole: bool| {
        if whole && matches!(e, Expr::Stack(_)) {
            return;
        }
        let mut direct: Vec<*const Expr> = Vec::new();
        e.visit(&mut |e| match e {
            Expr::Load { addr, size, .. } if matches!(**addr, Expr::Stack(_)) => {
                let Expr::Stack(k) = **addr else { return };
                slots.entry(k).or_default().insert(*size);
                direct.push(&**addr);
            }
            Expr::Stack(k) if !direct.contains(&std::ptr::from_ref(e)) => lowest = lowest.min(*k),
            _ => {}
        });
    };
    for b in &func.blocks {
        for s in &b.stmts {
            match s {
                Stmt::Store { addr, value, .. } => {
                    look(addr, true);
                    look(value, false);
                }
                _ => s.exprs().into_iter().for_each(|e| look(e, false)),
            }
        }
        b.term.exprs().into_iter().for_each(|e| look(e, false));
    }
    for s in func.blocks.iter().flat_map(|b| &b.stmts) {
        if let Stmt::Store { addr: Expr::Stack(k), size, .. } = s {
            slots.entry(*k).or_default().insert(*size);
        }
    }
    let end = |k: i64, sizes: &BTreeSet<u8>| k + sizes.last().map_or(0, |s| i64::from(*s));
    let alone = |k: i64, to: i64| slots.range(k + 1..to).next().is_none() && slots.range(..k).next_back().is_none_or(|(b, s)| end(*b, s) <= k);
    let mixed: Vec<i64> = slots.iter().filter(|(k, s)| s.len() > 1 && end(**k, s) <= lowest && alone(**k, end(**k, s))).map(|s| *s.0).collect();
    for k in mixed {
        // Each read must follow a write of the same size in the same block.
        let mut good = true;
        for b in &func.blocks {
            let mut now = None;
            let mut read = |e: &Expr, now: Option<u8>| e.visit(&mut |e| if let Expr::Load { addr, size, .. } = e {
                good &= **addr != Expr::Stack(k) || now == Some(*size);
            });
            for s in &b.stmts {
                s.exprs().into_iter().for_each(|e| read(e, now));
                if let Stmt::Store { addr: Expr::Stack(a), size, .. } = s {
                    now = if *a == k { Some(*size) } else { now };
                }
            }
            b.term.exprs().into_iter().for_each(|e| read(e, now));
        }
        if !good {
            continue;
        }
        let mut blocks = std::mem::take(&mut func.blocks);
        for block in &mut blocks {
            let mut now = None;
            let replace = |e: &mut Expr, now: Option<VarId>| e.visit_mut(&mut |e| if let (Expr::Load { addr, size, float }, Some(v)) = (&*e, now) {
                if **addr == Expr::Stack(k) {
                    *e = if *float { Expr::cast(Cast::BitsToFloat, *size, *size, Expr::Var(v)) } else { Expr::Var(v) };
                }
            });
            for s in &mut block.stmts {
                s.exprs_mut().into_iter().for_each(|e| replace(e, now));
                if let Stmt::Store { addr: Expr::Stack(a), size, value, from, .. } = s {
                    if *a == k {
                        let v = func.new_var(*size, Origin::StackSlot(k));
                        now = Some(v);
                        *s = Stmt::Assign(v, value.clone(), from.clone());
                    }
                }
            }
            block.term.exprs_mut().into_iter().for_each(|e| replace(e, now));
        }
        func.blocks = blocks;
    }
}

/// A loop whose index starts far from zero reads an array from an address below
/// the whole frame, where no variable can be. Another access with the same index
/// tells which array it is.
fn below_frame(func: &Func) -> Option<StackObject> {
    let lowest = func.bottom - RED_ZONE;
    let accesses = indexed_accesses(func);
    let below = accesses.iter().filter(|a| a.0 < lowest);
    below
        .filter_map(|(start, index)| {
            let end = accesses.iter().filter(|(k, i)| i == index && *k >= func.bottom).map(|a| a.0).min()?;
            Some(StackObject { start: *start, end: end + 1 })
        })
        .min_by_key(|o| o.start)
}

/// What a function that calls nothing can use below its stack pointer.
const RED_ZONE: i64 = 128;

/// Largest distance between an array and the address its accesses start from.
const MAX_BIAS: i64 = 64;

fn word_apart(distance: i64) -> bool {
    (1..=8).contains(&distance)
}

/// Stack addresses of accesses with an index, with that index.
fn indexed_accesses(func: &Func) -> Vec<(i64, String)> {
    let mut out = Vec::new();
    let mut note = |addr: &Expr| {
        if let Expr::Bin(Bin::Add, _, a, b) = addr {
            if let Expr::Stack(k) = **a {
                out.push((k, format!("{b:?}")));
            }
        }
    };
    func.for_each_expr(&mut |e| {
        e.visit(&mut |e| {
            if let Expr::Load { addr, .. } = e {
                note(addr);
            }
        })
    });
    for s in func.blocks.iter().flat_map(|b| &b.stmts) {
        if let Stmt::Store { addr, .. } = s {
            note(addr);
        }
    }
    out
}

/// Stack addresses only used with an index, inside the address of an access.
fn indexed_bases(func: &Func) -> BTreeSet<i64> {
    let stack = |e: &Expr, out: &mut Vec<i64>| {
        e.visit(&mut |e| {
            if let Expr::Stack(k) = e {
                out.push(*k);
            }
        })
    };
    let (mut all, mut indexed) = (Vec::new(), Vec::new());
    let blocks = func.blocks.iter();
    for e in blocks.flat_map(|b| b.stmts.iter().flat_map(|s| s.exprs()).chain(b.term.exprs())) {
        stack(e, &mut all);
        e.visit(&mut |e| {
            if let Expr::Load { addr, .. } = e {
                if let Expr::Bin(Bin::Add, _, a, b) = &**addr {
                    indexed.extend([a, b].into_iter().filter_map(|x| if let Expr::Stack(k) = **x { Some(k) } else { None }));
                }
            }
        });
    }
    for s in func.blocks.iter().flat_map(|b| &b.stmts) {
        if let Stmt::Store { addr: Expr::Bin(Bin::Add, _, a, b), .. } = s {
            indexed.extend([a, b].into_iter().filter_map(|x| if let Expr::Stack(k) = **x { Some(k) } else { None }));
        }
    }
    let mut others: BTreeMap<i64, usize> = BTreeMap::new();
    all.iter().for_each(|&k| *others.entry(k).or_default() += 1);
    for k in &indexed {
        if let Some(n) = others.get_mut(k) {
            *n -= 1;
        }
    }
    indexed.into_iter().filter(|k| others.get(k) == Some(&0)).collect()
}

fn collect_slots(func: &Func, frame_end: i64, abi: Abi) -> BTreeMap<i64, Slot> {
    let mut slots: BTreeMap<i64, Slot> = BTreeMap::new();
    let arguments = int_registers(abi);
    // Temporaries that hold the value of a slot, and what was computed from it.
    let mut loaded: BTreeMap<VarId, i64> = BTreeMap::new();
    let mut derived: BTreeMap<VarId, i64> = BTreeMap::new();
    // Temporaries that hold a register to be saved by `push`.
    let mut saved: BTreeSet<VarId> = BTreeSet::new();
    let mut changed: BTreeSet<VarId> = BTreeSet::new();
    for (id, b) in func.blocks.iter().enumerate() {
        for s in &b.stmts {
            if let (0, Stmt::Assign(v, e, _)) = (id, s) {
                changed.insert(*v);
                if matches!(e, Expr::Var(r) if *r < LOCATIONS && !changed.contains(r)) {
                    saved.insert(*v);
                }
            }
            for e in s.exprs() {
                e.visit(&mut |e| match e {
                    Expr::Load { addr, size, .. } => {
                        if let Expr::Stack(k) = **addr {
                            let slot = slots.entry(k).or_default();
                            slot.sizes.insert(*size);
                            slot.reads += 1;
                        }
                    }
                    Expr::Flags { op: FlagOp::Sub, a, b, .. } => {
                        for x in [a, b] {
                            if let Expr::Var(v) = &**x {
                                if let Some(k) = loaded.get(v) {
                                    slots.entry(*k).or_default().scalar = true;
                                }
                            }
                        }
                    }
                    _ => {}
                });
            }
            match s {
                Stmt::Assign(v, Expr::Load { addr, .. }, _) => {
                    if let (Expr::Stack(k), true) = (&**addr, *v >= LOCATIONS) {
                        loaded.insert(*v, *k);
                    }
                }
                Stmt::Assign(v, Expr::Bin(_, _, a, _), _) => {
                    if let Expr::Var(x) = &**a {
                        if let Some(&k) = loaded.get(x) {
                            derived.insert(*v, k);
                        }
                    }
                }
                Stmt::Store { addr: Expr::Stack(k), size, value, .. } => {
                    let slot = slots.entry(*k).or_default();
                    slot.sizes.insert(*size);
                    slot.written.insert(*size);
                    if matches!(value, Expr::Var(v) if derived.get(v) == Some(k)) {
                        slot.scalar = true;
                    }
                    slot.received |= id == 0 && entry_register(value).is_some_and(|r| arguments.contains(&r) && !changed.contains(&r));
                    // Saved registers and parameters.
                    if id == 0 && (entry_register(value).is_some_and(|r| !changed.contains(&r)) || matches!(value, Expr::Var(v) if saved.contains(v))) {
                        slot.scalar = true;
                    }
                }
                _ => {}
            }
        }
        for e in b.term.exprs() {
            e.visit(&mut |e| {
                if let Expr::Load { addr, size, .. } = e {
                    if let Expr::Stack(k) = **addr {
                        let slot = slots.entry(k).or_default();
                        slot.sizes.insert(*size);
                        slot.reads += 1;
                    }
                }
            });
        }
    }
    mark_outside_writes(func, &mut slots, frame_end);
    slots
}

/// Finds slots that can be read before the function itself wrote them.
fn mark_outside_writes(func: &Func, slots: &mut BTreeMap<i64, Slot>, frame_end: i64) {
    let keys: Vec<i64> = slots.keys().copied().filter(|k| *k < frame_end).collect();
    let number: BTreeMap<i64, usize> = keys.iter().enumerate().map(|(i, k)| (*k, i)).collect();
    let mut inputs: Vec<Option<Vec<bool>>> = vec![None; func.blocks.len()];
    inputs[0] = Some(vec![false; keys.len()]);
    let mut queue = vec![0];
    while let Some(b) = queue.pop() {
        let Some(mut written) = inputs[b].clone() else { continue };
        for s in &func.blocks[b].stmts {
            for e in s.exprs() {
                e.visit(&mut |e| {
                    if let Expr::Load { addr, .. } = e {
                        if let Expr::Stack(k) = **addr {
                            if number.get(&k).is_some_and(|&i| !written[i]) {
                                if let Some(slot) = slots.get_mut(&k) {
                                    slot.outside = true;
                                }
                            }
                        }
                    }
                });
            }
            if let Stmt::Store { addr: Expr::Stack(k), .. } = s {
                if let Some(&i) = number.get(k) {
                    written[i] = true;
                }
            }
        }
        for t in func.blocks[b].term.targets() {
            match &mut inputs[t] {
                None => {
                    inputs[t] = Some(written.clone());
                    queue.push(t);
                }
                Some(old) => {
                    let mut changed = false;
                    for (o, n) in old.iter_mut().zip(&written) {
                        if *o && !*n {
                            *o = false;
                            changed = true;
                        }
                    }
                    if changed {
                        queue.push(t);
                    }
                }
            }
        }
    }
}

/// Addresses that are only copied to a register, and that come right after
/// memory the function uses or only mark a position in it.
fn addresses_only_kept(func: &Func, escapes: &BTreeMap<i64, (u64, bool)>) -> BTreeSet<i64> {
    let mut kept: BTreeSet<i64> = BTreeSet::new();
    let mut used: BTreeSet<i64> = BTreeSet::new();
    let mut accessed: BTreeSet<i64> = BTreeSet::new();
    let mut compared: BTreeSet<i64> = BTreeSet::new();
    let mut note = |s: &Stmt| {
        if let Stmt::Assign(_, Expr::Stack(k), _) = s {
            kept.insert(*k);
            return;
        }
        if let Stmt::Store { addr: Expr::Stack(k), size, .. } = s {
            accessed.insert(k + i64::from(*size));
        }
        for e in s.exprs() {
            // Comparing with the end of an array is the normal case.
            if matches!(e, Expr::Flags { .. }) {
                e.visit(&mut |e| {
                    if let Expr::Stack(k) = e {
                        kept.insert(*k);
                        compared.insert(*k);
                    }
                });
                continue;
            }
            // Half an address only serves to compute a distance.
            let mut distances: BTreeMap<i64, usize> = BTreeMap::new();
            if matches!(s, Stmt::Store { addr, .. } if std::ptr::eq(addr, e)) && matches!(e, Expr::Stack(_)) {
                continue;
            }
            e.visit(&mut |e| {
                if let Expr::Cast(Cast::Trunc, _, _, x) | Expr::Bin(Bin::Sub, 4, x, _) = e {
                    if let Expr::Stack(k) = **x {
                        *distances.entry(k).or_default() += 1;
                        kept.insert(k);
                        compared.insert(k);
                    }
                }
            });
            e.visit(&mut |e| match e {
                Expr::Stack(k) => match distances.get_mut(k) {
                    Some(n) if *n > 0 => *n -= 1,
                    _ => {
                        used.insert(*k);
                    }
                },
                Expr::Load { addr, size, .. } => {
                    if let Expr::Stack(k) = **addr {
                        // The address itself is visited next.
                        *distances.entry(k).or_default() += 1;
                        accessed.insert(k + i64::from(*size));
                    }
                }
                _ => {}
            });
        }
    };
    func.blocks.iter().flat_map(|b| &b.stmts).for_each(&mut note);
    let first = escapes.keys().next().copied().unwrap_or(0);
    kept.retain(|k| !used.contains(k) && (accessed.contains(k) || compared.contains(k)) && *k > first);
    kept
}

/// Stack addresses used as values, with the largest known size of the memory
/// behind them, and whether every use tells a size.
fn collect_escapes(cx: &Context, func: &Func) -> BTreeMap<i64, (u64, bool)> {
    let mut out: BTreeMap<i64, (u64, bool)> = BTreeMap::new();
    let mut note = |k: i64, extent: Option<u64>| {
        let entry = out.entry(k).or_insert((1, true));
        entry.0 = entry.0.max(extent.unwrap_or(0));
        entry.1 &= extent.is_some();
    };
    fn walk(cx: &Context, e: &Expr, note: &mut dyn FnMut(i64, Option<u64>)) {
        match e {
            Expr::Load { addr, .. } if matches!(**addr, Expr::Stack(_)) => {}
            Expr::Stack(k) => note(*k, None),
            Expr::Call(call) => {
                for (i, a) in call.args.iter().enumerate() {
                    match a {
                        Expr::Stack(k) => note(*k, cx.argument_extent(call, i)),
                        _ => walk(cx, a, note),
                    }
                }
                if let Callee::Pointer(p) = &call.callee {
                    walk(cx, p, note);
                }
            }
            _ => e.children().into_iter().for_each(|c| walk(cx, c, note)),
        }
    }
    for b in &func.blocks {
        for s in &b.stmts {
            match s {
                Stmt::Store { addr: Expr::Stack(_), value, .. } => walk(cx, value, &mut note),
                _ => s.exprs().into_iter().for_each(|e| walk(cx, e, &mut note)),
            }
        }
        // A stack address left in a result register is not a real use.
        if !matches!(b.term, Term::Return(_)) {
            b.term.exprs().into_iter().for_each(|e| walk(cx, e, &mut note));
        }
    }
    out
}
