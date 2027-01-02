//! Functions with several results, for the languages that have them. The first
//! one is the result of the C function. The caller gives the address where it
//! wants each of the others, after the parameters.

use super::ir::*;
use super::lift::{Flow, Lifter};
use crate::model::Function;
use super::signature::*;
use super::{optimize, Body, Context, Facts};
use crate::ctype::CType;
use crate::image::{Image, Made, Returned, Told};
use crate::symbols::Variable;
use crate::x64::{Insn, Operand, RSP};
use std::collections::{BTreeMap, BTreeSet};

/// Position of the first of these registers in what a function returns, after
/// the two that every convention has.
const FIRST: usize = 2;

/// Position of the second result of the languages that have at most two.
pub const SECOND: usize = FIRST + 1;

/// What a function leaves in a register for results.
pub struct Prepared {
    register: usize,
    /// Set when it computed the value only to return it.
    size: Option<u8>,
    /// Functions whose own result it can be, in the same register.
    calls: Vec<u64>,
    /// One way to return leaves what was there before the function: nothing
    /// that a caller can use.
    unset: bool,
    /// One way to return leaves what a call has overwritten.
    lost: bool,
}

/// A result of another function that this one uses.
pub struct Read {
    callee: u64,
    register: usize,
    size: u8,
}

/// Puts the results of a call where the code reads them on the stack. `first`
/// is the result of the C function.
pub fn put(lifter: &mut Lifter, site: u64, results: &[Returned], first: VarId, tail: bool) {
    let (_, others) = stacked(results);
    let word = lifter.func.word;
    let back = if tail { word } else { 0 };
    for (n, r) in results.iter().take(MOST_STACKED).enumerate() {
        let v = if n == 0 { first } else { lifter.other_result(site, others[n - 1]) };
        let addr = Expr::bin(Bin::Add, word, Expr::Var(RSP.into()), Expr::int(u64::from(r.at) + u64::from(back), word));
        lifter.stmts.push(Stmt::Store { addr, size: r.size, float: r.float, value: Expr::Var(v), from: Origins::default() });
    }
}

/// Gives their type to the results of the functions that receive the description
/// of a type.
pub fn describe(func: &mut Func, told: &Told) {
    let look = &mut |e: &mut Expr| {
        let Expr::Call(c) = e else { return };
        let Callee::Address(callee) = c.callee else { return };
        let Some(maker) = told.makers.get(&callee) else { return };
        let Some(Expr::Addr(a) | Expr::Const(a, _)) = c.args.get(maker.argument) else { return };
        let Some(t) = told.types.described.get(a) else { return };
        c.result = Some(match maker.made {
            Made::Value => t.clone(),
            Made::Address => t.clone().pointer(),
            Made::Element => {
                c.types.resize(c.types.len().max(maker.argument + 2), CType::Void);
                c.types[maker.argument + 1] = t.clone();
                told.types.elements.get(a).cloned().unwrap_or(CType::Void).pointer()
            }
        });
    };
    func.for_each_expr_mut(&mut |e| e.visit_mut(look));
}

/// Reads the results that a function leaves on the stack, when it returns.
pub fn left(lifter: &mut Lifter, results: &[Returned]) -> Vec<Expr> {
    let word = lifter.func.word;
    let mut out = Vec::new();
    for r in results.iter().take(MOST_STACKED) {
        let addr = Expr::bin(Bin::Add, word, Expr::Var(RSP.into()), Expr::int(u64::from(r.at) + u64::from(word), word));
        let bits = Expr::load(addr, r.size);
        let value = if r.float { Expr::cast(Cast::BitsToFloat, r.size, r.size, bits) } else { bits };
        out.push(lifter.temp(value));
    }
    out
}

/// The values of all the registers that can hold a result.
pub fn registers(image: &Image) -> impl Iterator<Item = Expr> {
    result_registers(image).into_iter().map(Expr::Var)
}

/// Instructions to look at after a call.
const AFTER: usize = 60;

/// The registers for results that the whole program reads after its calls to each
/// function: positions in the list of these registers. The code never reads one
/// that the call has only overwritten.
pub fn asked(cx: &Context) -> BTreeMap<u64, BTreeSet<usize>> {
    let program = cx.program;
    let registers = result_registers(&program.image);
    if registers.is_empty() {
        return BTreeMap::new();
    }
    let order: Vec<u64> = program.functions.keys().copied().collect();
    let one = |addr: u64| {
        let source = &program.functions[&addr];
        let calls = source.instructions().filter(|i| i.name == "call");
        let look = |i: &Insn| Some((cx.reached(i)?, read_after(cx, source, i.end(), &registers)));
        calls.filter_map(look).collect::<Vec<_>>()
    };
    let mut out: BTreeMap<u64, BTreeSet<usize>> = BTreeMap::new();
    for (callee, read) in super::spread(cx.program, &order, one).into_iter().flatten().flatten() {
        out.entry(program.behind(callee).unwrap_or(callee)).or_default().extend(read);
    }
    out
}

/// Which of the registers the code reads from a place, before it writes them.
fn read_after(cx: &Context, source: &Function, from: u64, registers: &[usize]) -> BTreeSet<usize> {
    /// Marks a register that holds no result.
    const OTHER: usize = usize::MAX;
    let mut func = Func::new(from, cx.program.image.abi.word());
    let mut out = BTreeSet::new();
    let mut start: BTreeMap<VarId, usize> = registers.iter().enumerate().map(|(i, r)| (*r, i)).collect();
    if cx.program.image.second_result().is_some() {
        int_registers(cx.program.image.abi).iter().for_each(|r| _ = start.entry(*r).or_insert(OTHER));
    }
    let mut seen: BTreeSet<u64> = BTreeSet::new();
    // Places to go on from, with the registers that nothing has written yet.
    let mut queue: Vec<(u64, BTreeMap<VarId, usize>)> = vec![(from, start)];
    while let Some((at, mut waiting)) = queue.pop() {
        let Some(i) = source.code.get(&at).filter(|_| waiting.values().any(|n| *n != OTHER) && seen.len() < AFTER && seen.insert(at)) else { continue };
        if i.name == "call" {
            // The function itself can come from a result, as a method does.
            for o in &i.operands {
                let through = match o {
                    Operand::Reg(r) => [Some(r.num), None],
                    Operand::Mem(m) => [m.base, m.index],
                    _ => [None, None],
                };
                let read = through.into_iter().flatten().filter_map(|r| waiting.get(&VarId::from(r)));
                out.extend(read.filter(|n| **n != OTHER));
            }
            // Results can go straight to another function.
            let passed = cx.reached(&i).and_then(|t| cx.told(t)).map_or(Vec::new(), |s| s.params);
            let passed = passed.iter().filter_map(|p| if let Place::Register(r) = p.place { waiting.get(&r).copied() } else { None });
            // What nothing has set shows that these parameters are a wrong guess.
            let passed: Vec<usize> = passed.collect();
            out.extend(passed.iter().filter(|_| !passed.contains(&OTHER)));
            continue;
        }
        let mut lifter = Lifter::new(&mut func);
        let flow = lifter.insn(i);
        for s in &lifter.stmts {
            // Writing a part of a register keeps the rest of it.
            let own = if let Stmt::Assign(v, ..) = s { Some(*v) } else { None };
            let mut look = |e: &Expr| e.visit(&mut |e| if let Expr::Var(v) = e {
                out.extend(waiting.get(v).filter(|n| own != Some(*v) && **n != OTHER));
            });
            s.exprs().into_iter().for_each(&mut look);
            own.map(|v| waiting.remove(&v));
        }
        match flow {
            Flow::Next => queue.push((i.end(), waiting)),
            Flow::Branch(_, target) => {
                queue.push((target, waiting.clone()));
                queue.push((i.end(), waiting));
            }
            Flow::Jump(Some(target), _) => queue.push((target, waiting)),
            _ => {}
        }
    }
    out
}

/// The results of a function, when symbols for debuggers say it and they all are
/// in registers.
fn declared(cx: &Context, addr: u64) -> Option<Vec<Extra>> {
    let outputs = cx.program.described(addr)?.outputs.as_ref()?;
    let registers = result_registers(&cx.program.image);
    let word = cx.program.image.abi.word();
    let (floats, ints): (Vec<usize>, Vec<usize>) = registers.iter().partition(|r| **r >= VECTOR);
    let (mut floats, mut ints) = (floats.into_iter(), ints.into_iter());
    let place = |v: &Variable| match v.t {
        CType::Float(size) => Some(Extra { register: floats.next()?, size }),
        _ => Some(Extra { register: ints.next()?, size: word }),
    };
    let all: Vec<Extra> = outputs.iter().map(place).collect::<Option<_>>()?;
    // Some are missing when callers use others.
    let known = |n: &usize| all.iter().any(|e| e.register == registers[*n]);
    cx.asked.get(&addr).is_none_or(|a| a.iter().all(known)).then_some(all)
}

/// Results after the first one of a function of a library, from how the program
/// uses them.
pub fn of_library(cx: &Context, addr: u64) -> Option<Vec<Extra>> {
    if let Some(places) = declared(cx, addr) {
        return Some(places.into_iter().skip(1).collect());
    }
    let read = cx.asked.get(&addr)?;
    let registers = result_registers(&cx.program.image);
    let general = registers.iter().filter(|r| **r < VECTOR).count();
    let last = |range: std::ops::Range<usize>| read.range(range).next_back().map(|n| n + 1);
    let places = (0..last(0..general).unwrap_or(0)).chain(general..last(general..registers.len()).unwrap_or(general));
    Some(places.skip(1).map(|i| Extra { register: registers[i], size: 8 }).collect())
}

/// Looks at what each `return` finds in the registers, before anything is
/// simplified.
pub fn prepared(cx: &Context, func: &Func, entries: &BTreeMap<usize, VarId>) -> Vec<Prepared> {
    let registers = result_registers(&cx.program.image);
    if registers.is_empty() {
        return Vec::new();
    }
    // What registers hold at the start, except the parameters.
    let told = cx.told(func.addr);
    let received = |r: usize| told.as_ref().is_none_or(|s| s.params.iter().any(|p| p.place == Place::Register(r)));
    let foreign: BTreeSet<VarId> = entries.iter().filter(|(r, _)| !received(**r)).map(|(_, v)| *v).collect();
    let mut definition: BTreeMap<VarId, &Expr> = BTreeMap::new();
    let mut phi: BTreeMap<VarId, &Phi> = BTreeMap::new();
    let mut used: BTreeSet<VarId> = BTreeSet::new();
    let mut returned: Vec<&Vec<Expr>> = Vec::new();
    let mut targets: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    for b in &func.blocks {
        phi.extend(b.phis.iter().map(|p| (p.var, p)));
        let mut use_all = |e: &Expr| e.visit(&mut |e| used.extend(if let Expr::Var(v) = e { Some(*v) } else { None }));
        for s in &b.stmts {
            if let Stmt::Assign(v, e, _) = s {
                definition.insert(*v, e);
            }
            s.exprs().into_iter().for_each(&mut use_all);
        }
        match &b.term {
            Term::Return(values) => returned.push(values),
            t => t.exprs().into_iter().for_each(&mut use_all),
        }
    }
    // What a variable receives is used when the variable is.
    let mut queue: Vec<VarId> = used.iter().copied().collect();
    while let Some(v) = queue.pop() {
        let sources = phi.get(&v).into_iter().flat_map(|p| &p.args);
        queue.extend(sources.filter_map(|a| if let Expr::Var(x) = a.1 { Some(x).filter(|x| used.insert(*x)) } else { None }));
    }
    for e in definition.values() {
        if let Expr::Call(c) = e {
            if !matches!(c.callee, Callee::Result(_)) {
                targets.insert(c.site, cx.targets(c));
            }
        }
    }
    let pair = cx.program.image.second_result().is_some();
    let look = |(i, &register): (usize, &usize)| {
        let mut out = Prepared { register, size: None, calls: Vec::new(), unset: false, lost: false };
        let mut queue: Vec<&Expr> = returned.iter().filter_map(|r| r.get(FIRST + i)).collect();
        let mut seen: BTreeSet<VarId> = BTreeSet::new();
        while let Some(e) = queue.pop() {
            let Expr::Var(v) = e else { continue };
            if !seen.insert(*v) {
                continue;
            }
            out.unset |= foreign.contains(v);
            if let Some(p) = phi.get(v) {
                queue.extend(p.args.iter().map(|a| &a.1));
                continue;
            }
            let Some(value) = definition.get(v) else { continue };
            let (mut inner, mut size) = (*value, None);
            while let Expr::Cast(kind, from, _, x) = inner {
                if *kind == Cast::Zext {
                    size = Some(if register < VECTOR { (*from).max(4) } else { *from });
                }
                inner = x;
            }
            let source = if let Expr::Var(x) = inner { definition.get(x) } else { None };
            let library = |t: &u64| cx.program.functions.get(t).is_some_and(|f| f.library);
            let from_library = matches!(source, Some(Expr::Call(c)) if targets.get(&c.site).is_some_and(|t| t.iter().any(library)));
            // The sources of the library say it for most of them.
            let asks = |t: &u64| if let Some(all) = declared(cx, *t) { all.iter().any(|e| e.register == register) } else { cx.asked.get(t).is_some_and(|a| !pair || a.contains(&i)) };
            match source {
                // What nobody ever reads after such a call is not a result.
                Some(Expr::Call(c)) if from_library => match targets.get(&c.site).is_some_and(|t| t.iter().any(asks)) {
                    true => out.size = out.size.max(Some(8)),
                    false => out.lost = true,
                },
                Some(Expr::Call(c)) => out.calls.extend(targets.get(&c.site).into_iter().flatten()),
                _ if matches!(inner, Expr::Unknown(..)) => out.lost = true,
                _ if used.contains(v) => {}
                // A division leaves both of its results.
                _ if pair && matches!(inner, Expr::Bin(Bin::URem | Bin::SRem, ..)) => {}
                _ => out.size = out.size.max(size.or(Some(func.vars[*v].size))),
            }
        }
        out
    };
    registers.iter().enumerate().map(look).collect()
}

/// Results of the functions that this one calls, when it does something with
/// them. Those that it only returns say nothing: the register is always there.
pub fn read(cx: &Context, func: &Func) -> Vec<Read> {
    let mut targets: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    let mut results: BTreeMap<VarId, (u64, usize)> = BTreeMap::new();
    func.for_each_expr(&mut |e| {
        e.visit(&mut |e| if let Expr::Call(c) = e {
            if !matches!(c.callee, Callee::Result(_)) {
                targets.insert(c.site, cx.targets(c));
            }
        })
    });
    for s in func.blocks.iter().flat_map(|b| &b.stmts) {
        if let Stmt::Assign(v, Expr::Call(c), _) = s {
            if let Callee::Result(register) = c.callee {
                results.insert(*v, (c.site, register));
            }
        }
    }
    let mut out = Vec::new();
    if results.is_empty() {
        return out;
    }
    let mut look = |e: &Expr| {
        e.visit(&mut |e| {
            let Expr::Var(v) = e else { return };
            let Some((site, register)) = results.get(v) else { return };
            let new = |&callee: &u64| Read { callee, register: *register, size: func.vars[*v].size };
            out.extend(targets.get(site).into_iter().flatten().map(new));
        })
    };
    for b in &func.blocks {
        b.stmts.iter().flat_map(Stmt::exprs).for_each(&mut look);
        if !matches!(b.term, Term::Return(_)) {
            b.term.exprs().into_iter().for_each(&mut look);
        } else {
            b.term.exprs().into_iter().flat_map(Expr::arguments).for_each(&mut look);
        }
    }
    out
}

/// What tells how many results a function has, floating point ones aside.
struct Evidence {
    /// The program calls it by its address, so its callers can be looked at.
    called: bool,
    /// Another function returns what it returns.
    passed: bool,
    /// How many results the callers do something with.
    asked: usize,
    /// How many registers hold something on every way to return.
    set: usize,
    /// Those with a value computed for nothing else.
    computed: Vec<usize>,
    /// How many registers can hold one.
    registers: usize,
}

/// More registers than this, when nothing else tells, hold what the last calls
/// left there.
const PLAIN: usize = 3;

/// The most likely number of results. A caller is free to ignore results, and a
/// function leaves other values in registers, so this is only an estimate: the
/// rules are those that were right most often in a program that says the truth.
fn count(e: &Evidence) -> usize {
    if e.asked > 0 || e.called && !(e.passed && (PLAIN..=PLAIN + 1).contains(&e.set)) {
        return e.asked;
    }
    // All of them, one after the other and nothing in the next one.
    let clean = e.computed.len() < e.registers && e.computed.iter().copied().eq(0..e.computed.len());
    match &e.computed[..] {
        [0, .., last] if e.computed.len() <= PLAIN || clean => (last + 1).min(e.set),
        [0] => 1,
        _ if e.set <= PLAIN || e.called => e.set,
        // A value and an error, which takes two registers, are the most common.
        _ => if e.set > PLAIN + 1 { 3 } else { 2 },
    }
}

/// Decides which results each function has. `returns` receives the first ones.
pub(super) fn decide(cx: &Context, facts: &BTreeMap<u64, Facts>, returns: &mut BTreeMap<u64, Returns>) -> BTreeMap<u64, Vec<Extra>> {
    let registers = result_registers(&cx.program.image);
    if registers.is_empty() {
        return BTreeMap::new();
    }
    let word = cx.program.image.abi.word();
    let mut found: BTreeMap<u64, BTreeMap<usize, u8>> = BTreeMap::new();
    // Results that a caller does something with.
    let mut asked: BTreeSet<(u64, usize)> = BTreeSet::new();
    let place = |r: usize| registers.iter().position(|x| *x == r).unwrap_or(0);
    let mut note = |f: u64, register: usize, size: u8| {
        let old = found.entry(f).or_default().entry(place(register)).or_insert(0);
        *old = size.max(*old);
    };
    for (addr, read) in cx.asked.iter().filter(|a| facts.contains_key(a.0)) {
        for n in read {
            note(*addr, registers[*n], 0);
            asked.insert((*addr, *n));
        }
    }
    // The calls say it all, except those whose results another function returns.
    let passed: BTreeSet<u64> = facts.values().flat_map(|f| f.prepared.iter().flat_map(|p| p.calls.iter().copied())).collect();
    let settled = |f: &u64| cx.asked.contains_key(f) && !passed.contains(f);
    for (addr, f) in facts {
        for p in f.prepared.iter().filter(|_| !settled(addr)) {
            if let Some(size) = p.size {
                note(*addr, p.register, size);
            }
        }
        for r in &f.read {
            note(r.callee, r.register, r.size);
            asked.insert((r.callee, place(r.register)));
        }
        for (callee, kind) in &f.used_results {
            if let Returns::Int(size) = kind {
                note(*callee, registers[0], *size);
                asked.insert((*callee, 0));
            }
        }
    }
    // So does a function that surely returns it.
    for addr in facts.keys() {
        asked.extend(declared(cx, *addr).unwrap_or_default().iter().map(|e| (*addr, place(e.register))));
    }
    // What callers do with a result says that the functions behind it have it.
    let mut queue: Vec<u64> = facts.keys().copied().collect();
    while let Some(addr) = queue.pop() {
        for p in facts.get(&addr).map_or(&[][..], |f| &f.prepared).iter().filter(|p| asked.contains(&(addr, place(p.register)))).collect::<Vec<_>>() {
            queue.extend(p.calls.iter().filter(|c| asked.insert((**c, place(p.register)))));
        }
    }
    // Places that one way to return does not set, there or in a function behind.
    let mut missing: BTreeSet<(u64, usize)> = BTreeSet::new();
    let pair = cx.program.image.second_result().is_some();
    let all = || facts.iter().flat_map(|(addr, f)| f.prepared.iter().map(move |p| (*addr, p)));
    loop {
        let before = missing.len();
        for (addr, p) in all() {
            let n = place(p.register);
            let behind = p.calls.iter().any(|c| missing.contains(&(*c, n)));
            let first = if p.register < VECTOR { 0 } else { registers.len() - registers.iter().filter(|r| **r >= VECTOR).count() };
            // They follow each other.
            let after = n > first && missing.contains(&(addr, n - 1));
            // In a pair, the second one can have no sense: `None` has no value.
            let wanted = pair && n == 1 && asked.contains(&(addr, n));
            if p.unset && !wanted || !asked.contains(&(addr, n)) && (p.lost || behind || after) {
                missing.insert((addr, n));
            }
        }
        if missing.len() == before {
            break;
        }
    }
    for (addr, known) in &mut found {
        known.retain(|n, _| !missing.contains(&(*addr, *n)));
    }
    if cx.program.image.told.rare_pairs {
        for (addr, known) in &mut found {
            known.retain(|n, _| *n == 0 || asked.contains(&(*addr, *n)));
        }
    }
    // A result that comes from another function is one there too.
    let mut queue: Vec<u64> = facts.keys().copied().collect();
    while let Some(addr) = queue.pop() {
        let Some(f) = facts.get(&addr) else { continue };
        for p in &f.prepared {
            let place = place(p.register);
            let Some(size) = found.get(&addr).and_then(|r| r.get(&place)).copied() else { continue };
            for callee in p.calls.iter().filter(|c| !missing.contains(&(**c, place))) {
                let old = found.entry(*callee).or_default().entry(place).or_insert(0);
                if *old < size {
                    *old = size;
                    queue.push(*callee);
                }
            }
        }
    }
    let general = registers.iter().filter(|r| **r < VECTOR).count();
    let mut out = BTreeMap::new();
    for addr in facts.keys() {
        let known = found.remove(addr).unwrap_or_default();
        if cx.program.image.told.silent.contains(addr) {
            returns.insert(*addr, Returns::Nothing);
            out.insert(*addr, Vec::new());
            continue;
        }
        if let Some(second) = cx.program.image.second_result() {
            // The first one is decided as for the other functions.
            if known.contains_key(&1) {
                returns.entry(*addr).and_modify(|r| if !matches!(r, Returns::Int(_)) { *r = Returns::Int(word) });
            }
            out.insert(*addr, known.get(&1).map(|_| Extra { register: second, size: word }).into_iter().collect());
            continue;
        }
        // They follow each other, among numbers and among floating point numbers.
        let last = |range: std::ops::Range<usize>| known.range(range).next_back().map(|k| *k.0);
        let ints = 0..count(&Evidence {
            called: cx.asked.contains_key(addr),
            passed: passed.contains(addr),
            asked: asked.range((*addr, 0)..(*addr, general)).next_back().map_or(0, |a| a.1 + 1),
            set: missing.range((*addr, 0)..(*addr, general)).next().map_or(general, |m| m.1),
            computed: known.range(..general).map(|k| *k.0).collect(),
            registers: general,
        });
        let floats = last(general..registers.len()).map_or(0..0, |n| general..n + 1);
        let size = |i: usize| known.get(&i).copied().filter(|s| *s >= 4).unwrap_or(8);
        let guessed = || ints.chain(floats).map(|i| Extra { register: registers[i], size: if i < general { word } else { size(i) } }).collect();
        let mut all: Vec<Extra> = declared(cx, *addr).unwrap_or_else(guessed);
        let first = if all.is_empty() { None } else { Some(all.remove(0)) };
        let decided = match (first, returns.get(addr)) {
            (None, _) => Returns::Nothing,
            (Some(e), _) if e.float() => Returns::Float(e.size),
            (Some(_), Some(r @ Returns::Int(_))) => *r,
            _ => Returns::Int(word),
        };
        returns.insert(*addr, decided);
        out.insert(*addr, all);
    }
    out
}

/// The values that a function returns after the first one, in the order of
/// `more`.
pub fn returned(values: &[Expr], more: &[Extra], image: &Image) -> Vec<Expr> {
    let registers = result_registers(image);
    let value = |e: &Extra| {
        let place = registers.iter().position(|r| *r == e.register)?;
        let bits = Expr::cast(Cast::Trunc, 8, e.size, values.get(FIRST + place)?.clone());
        Some(if e.float() { Expr::cast(Cast::BitsToFloat, e.size, e.size, bits) } else { bits })
    };
    more.iter().map(|e| value(e).unwrap_or(Expr::Unknown(e.size, 0))).collect()
}

/// Writes the results after the first one where the caller wants them, and gives
/// the function a parameter for each.
pub fn write(body: &mut Body, more: &[Extra], image: &Image) {
    if more.is_empty() {
        return;
    }
    let word = body.func.word;
    let first = body.params.len();
    for e in more {
        let v = body.func.new_var(word, Origin::Temp);
        body.func.vars[v].param = Some(body.params.len());
        body.params.push(Param { place: Place::Result(e.register), size: word, float: false, extent: Some(e.size.into()), walked: false });
        body.param_vars.push(Some(v));
    }
    let places: Vec<VarId> = body.param_vars[first..].iter().flatten().copied().collect();
    for b in &mut body.func.blocks {
        let Term::Return(values) = &mut b.term else { continue };
        let others = values.split_off(1.min(values.len()));
        for ((value, e), place) in others.into_iter().zip(more).zip(&places) {
            // Nothing reads what was never set.
            if !matches!(value, Expr::Unknown(..)) {
                b.stmts.push(Stmt::Store { addr: Expr::Var(*place), size: e.size, float: e.float(), value, from: b.from.clone() });
            }
        }
    }
    pass_on(&mut body.func, &places);
    optimize::optimize(&mut body.func, image);
}

/// Results of a call that the function returns at once go straight to its own
/// caller.
fn pass_on(func: &mut Func, places: &[VarId]) {
    let uses = func.use_counts();
    for b in &mut func.blocks {
        let mut results: BTreeMap<VarId, (u64, usize)> = BTreeMap::new();
        let mut gone: BTreeSet<usize> = BTreeSet::new();
        let mut at: BTreeMap<VarId, usize> = BTreeMap::new();
        for (i, s) in b.stmts.iter().enumerate() {
            match s {
                Stmt::Assign(v, Expr::Call(c), _) => {
                    if let Callee::Result(register) = c.callee {
                        results.insert(*v, (c.site, register));
                        at.insert(*v, i);
                    }
                }
                Stmt::Store { addr: Expr::Var(p), value: Expr::Var(v), .. } if places.contains(p) && uses[*v] == 1 => {
                    if let Some(result) = results.get(v) {
                        func.passed.insert(*result, *p);
                        gone.extend([i, at[v]]);
                    }
                }
                _ => {}
            }
        }
        let mut i = 0;
        b.stmts.retain(|_| {
            i += 1;
            !gone.contains(&(i - 1))
        });
    }
}

/// A call through a pointer says nothing about its results. When only a floating
/// point number is used, it is the first one.
pub fn settle(func: &mut Func) {
    let uses = func.use_counts();
    let mut found: BTreeMap<u64, Vec<(usize, VarId)>> = BTreeMap::new();
    for s in func.blocks.iter().flat_map(|b| &b.stmts) {
        if let Stmt::Assign(v, Expr::Call(c), _) = s {
            if let Callee::Result(register) = c.callee {
                found.entry(c.site).or_default().push((register, *v));
            }
        }
    }
    found.retain(|_, all| matches!(all[..], [(VECTOR, _)]));
    for b in &mut func.blocks {
        let mut replaced: BTreeSet<VarId> = BTreeSet::new();
        for s in &mut b.stmts {
            let (v, e, from) = match s {
                Stmt::Eval(e, from) => (None, e, from),
                Stmt::Assign(v, e, from) => (Some(*v), e, from),
                _ => continue,
            };
            let Expr::Call(c) = e else { continue };
            let Some((_, result)) = found.get(&c.site).map(|f| f[0]) else { continue };
            if matches!(c.callee, Callee::Pointer(_)) && v.is_none_or(|v| uses[v] == 0) {
                (c.float, c.size) = (true, 8);
                *s = Stmt::Assign(result, e.clone(), from.clone());
                replaced.insert(result);
            }
        }
        b.stmts.retain(|s| !matches!(s, Stmt::Assign(v, Expr::Call(c), _) if replaced.contains(v) && matches!(c.callee, Callee::Result(_))));
    }
}

/// The registers of the results of a call after the first one, when they are
/// known.
pub fn returned_in(cx: &Context, c: &Call) -> Option<Vec<usize>> {
    let told = &cx.program.image.told;
    let (known, stacked, library) = match c.callee {
        Callee::Address(a) => (cx.signatures.get(&a).and_then(|s| s.more.clone()), told.returned.get(&a), of_library(cx, a)),
        _ => (None, told.given.get(&c.site), None),
    };
    let known = known.or_else(|| stacked.map(|s| super::signature::stacked(s).1)).or(library)?;
    Some(known.iter().map(|e| e.register).collect())
}

/// Where the caller wants each result after the first one, by the call: the
/// variables that receive them.
pub fn wanted(func: &Func) -> BTreeMap<(u64, usize), VarId> {
    let stmts = func.blocks.iter().flat_map(|b| &b.stmts);
    stmts
        .filter_map(|s| match s {
            Stmt::Assign(v, Expr::Call(c), _) => if let Callee::Result(r) = c.callee { Some(((c.site, r), *v)) } else { None },
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callers_say_how_many_results_there_are() {
        let result = |called, asked, set, computed: &[usize]| count(&Evidence { called, passed: false, asked, set, computed: computed.to_vec(), registers: 9 });
        assert_eq!(result(true, 2, 9, &[0, 1, 2]), 2);
        // Nobody uses them, and nothing tells more.
        assert_eq!(result(true, 0, 9, &[0, 1]), 0);
        // Only called through pointers.
        assert_eq!(result(false, 0, 9, &[0, 1, 2]), 3);
        assert_eq!(result(false, 0, 9, &[0]), 1);
        assert_eq!(result(false, 0, 1, &[]), 1);
        assert_eq!(result(false, 0, 4, &[]), 2);
        assert_eq!(result(false, 0, 9, &[]), 3);
        // A slice and an error, computed one after the other.
        assert_eq!(result(false, 0, 5, &[0, 1, 2, 3, 4]), 5);
    }
}
