//! From machine code to structured C.
//!
//! Each function goes through these steps:
//! 1. `build`: instructions become expressions, and the stack frame is resolved.
//! 2. `ssa`: each value gets its own variable.
//! 3. `optimize`: expressions are combined, and unused values removed.
//! 4. `structure`: jumps become `if`, loops and `switch`.
//! 5. `types` and `emit`: variables get types and names, and C is written.

mod arm64;
mod arm64_vector;
mod bits;
mod build;
mod caught;
mod copied;
mod creation;
mod compute;
mod dispatch;
mod emit;
mod ends;
mod formats;
mod graph;
mod grown;
mod helpers;
mod hidden;
mod imports;
pub mod ir;
mod joined;
mod lifetimes;
mod kinds;
mod later;
mod made;
mod lift;
mod links;
mod listed;
mod lists;
mod methods;
mod objects;
mod optimize;
pub(crate) mod pairs;
mod phrases;
mod reactions;
mod received;
mod records;
mod reals;
mod recent;
mod several;
mod shared;
mod signature;
mod simplify;
mod sources;
mod split;
mod ssa;
pub(crate) mod stackargs;
mod structure;
pub mod switch;
mod syscalls;
mod tables;
mod tries;
mod twins;
mod types;
mod unread;
mod vector;
mod waiting;
mod whole;
mod x87;
mod zeroed;

pub(crate) use caught::follow;
pub(crate) use emit::string_at;
pub use emit::{Output, SourceFile, Summary, TypePlace};
pub use hidden::{Contact, Hidden};
pub use links::{Called, Callback, Link};
pub use reactions::Reaction;
pub(crate) use stackargs::removed;

use crate::arm64::{Op, LAST};
use crate::ctype::{CType, Prototype};
use crate::image::{Image, Abi, Format};
use crate::model::{Function, Program};
use crate::objects::{is_variant, VARIANT_SIZE};
use crate::progress;
use crate::x64::Insn;
use build::{NamedSlot, StackObject};
use ir::*;
use signature::*;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub struct Context<'a> {
    pub program: &'a Program,
    signatures: BTreeMap<u64, Signature>,
    /// Registers each function changes, itself or through its calls, as bits.
    changes: BTreeMap<u64, u128>,
    /// Functions that leave their result on the x87 stack, or not, once known.
    x87_results: BTreeMap<u64, bool>,
    /// What calls through a pointer reach.
    calls: imports::Calls,
    /// Global variables that always have an object, with its class.
    instances: BTreeMap<u64, usize>,
    /// For conventions with several results, those that the program reads after
    /// its calls to each function.
    asked: BTreeMap<u64, BTreeSet<usize>>,
    received: BTreeMap<u64, BTreeSet<usize>>,
}

/// Signature of a library function.
fn library(program: &Program, name: &str) -> Option<Signature> {
    let (pack, image) = (program.pack, &program.image);
    let mut s = Signature::from_prototype(pack.prototype(name, image)?, image.abi);
    s.start_in_registers(pack.in_registers(name, image));
    if let (Some(at), Some(register)) = (pack.result_place(name, image), result_address(image.abi)) {
        s.receive_result(at, register, image.abi);
    }
    Some(s)
}

/// Types of the parameters of a library function, by position: on x86, 0 is
/// `ecx` and 1 the first one on the stack.
pub fn positions(program: &Program, name: &str) -> Vec<(u8, CType)> {
    let Some(s) = library(program, name) else { return Vec::new() };
    let types = s.prototype.iter().flat_map(|p| &p.params);
    s.params.iter().zip(types).filter_map(|(p, t)| Some((position(program.image.abi, p.place)?, t.clone()))).collect()
}

/// The same for a function that symbols or the user describe.
pub fn declared_positions(program: &Program, f: &crate::symbols::FunctionSymbols) -> Vec<(u8, CType)> {
    let types: Vec<CType> = f.params.iter().map(|p| p.t.clone()).collect();
    let s = Signature::from_prototype(Prototype { name: String::new(), result: CType::Void, params: types.clone(), variadic: false }, program.image.abi);
    s.params.iter().zip(types).filter_map(|(p, t)| Some((position(program.image.abi, p.place)?, t))).collect()
}

fn position(abi: Abi, place: Place) -> Option<u8> {
    let n = match place {
        Place::Stack(n) if abi == Abi::X86 => n + 1,
        Place::Stack(n) if abi == Abi::Win64 => n,
        Place::Register(1) if abi == Abi::X86 => 0,
        Place::Register(r) if abi != Abi::X86 => {
            let registers = int_registers(abi);
            registers.iter().position(|x| *x == r).or_else(|| (result_address(abi) == Some(r)).then_some(registers.len()))?
        }
        _ => return None,
    };
    u8::try_from(n).ok()
}

impl Context<'_> {
    /// What the tables of the program say about the parameters of a function.
    fn told(&self, addr: u64) -> Option<Signature> {
        let image = &self.program.image;
        let mut out = image.told.received.get(&addr).or_else(|| image.told.named.get(&addr)).map(|p| Signature::from_tables(p, image.abi))?;
        out.set_stacked(image, addr);
        Some(out)
    }

    /// The same for a function of a library, with the results that the program
    /// uses.
    fn of_library(&self, addr: u64) -> Option<Signature> {
        let told = self.told(addr);
        let more = several::of_library(self, addr);
        if told.is_none() && more.is_none() {
            return None;
        }
        let told = told.unwrap_or_default();
        Some(Signature { more: told.more.or(more), ..told })
    }

    /// The same, with what the code also reads: it is right when they differ.
    fn received_with(&self, addr: u64, f: &Facts) -> Vec<Param> {
        let Some(told) = self.told(addr) else { return f.params.clone() };
        let mut params = told.params;
        for p in &mut params {
            p.extent = f.params.iter().find(|q| q.place == p.place).and_then(|q| q.extent);
        }
        let outer = result_address(self.program.image.abi).map(Place::Register);
        for p in &f.params {
            if Some(p.place) == outer {
                params.insert(0, p.clone());
            } else if self.program.image.abi.own().is_none() && params.iter().all(|q| q.place != p.place) {
                params.push(p.clone());
            }
        }
        params
    }

    fn library(&self, name: &str) -> Option<Signature> {
        library(self.program, name)
    }

    /// Largest alignment of a number inside a structure.
    fn most_aligned(&self) -> u64 {
        let old = self.program.image.abi == Abi::X86 && self.program.image.format == Format::Elf;
        if old { 4 } else { 8 }
    }

    fn symbols(&self) -> bool {
        !self.program.symbols.is_empty()
    }

    /// Declaration of a function of the program, when it is known.
    fn declaration(&self, addr: u64) -> Option<Prototype> {
        let own = self.signatures.get(&addr).and_then(|s| s.prototype.clone());
        own.or_else(|| self.program.pack.role(&self.program.functions[&addr].name, &self.program.image))
    }

    /// Signature from the symbols, unless the code shows that the compiler
    /// passes the parameters in another way.
    fn described(&self, addr: u64, facts: &Facts) -> Option<Signature> {
        let method = self.method(addr, facts).filter(|_| !self.program.is_declared(addr));
        method.or_else(|| self.described_by_symbols(addr, facts))
    }

    /// Signature of a function that belongs to an object.
    fn method(&self, addr: u64, facts: &Facts) -> Option<Signature> {
        let (objects, d) = (self.objects()?, self.described_method(addr)?);
        let class = d.class?;
        let mut params = vec![objects.reference(class)];
        params.extend(d.params.iter().map(|p| p.1.clone()));
        let p = Prototype { name: String::new(), result: CType::Void, params, variadic: false };
        let mut s = Signature::from_prototype(p, self.program.image.abi);
        if !d.complete {
            let own = |seen: &&Param| s.params.iter().all(|p| p.place != seen.place);
            let more: Vec<Param> = facts.params.iter().filter(own).cloned().collect();
            if let Some(p) = &mut s.prototype {
                p.params.extend(more.iter().map(|q| CType::Int(q.size, true)));
            }
            s.params.extend(more);
        }
        Some(s)
    }

    fn described_by_symbols(&self, addr: u64, facts: &Facts) -> Option<Signature> {
        // The user knows better than what the code seems to read.
        let standard = self.program.is_standard(addr) || self.program.is_declared(addr);
        if !standard {
            self.program.described(addr)?;
        }
        let abi = self.program.image.abi;
        let mut s = Signature::from_prototype(self.program.declaration(addr)?, abi);
        let on_x87 = self.x87_results.get(&addr) == Some(&true);
        if abi == Abi::X86 && on_x87 != matches!(s.returns, Some(Returns::Float(_))) {
            return None;
        }
        // The x87 always returns a number of its own size.
        if on_x87 {
            s.returns = Some(Returns::Float(8));
        }
        if self.program.is_declared(addr) && abi == Abi::X86 {
            signature::use_registers(&mut s.params, &facts.params);
        }
        for seen in &facts.params {
            match s.params.iter_mut().find(|p| p.place == seen.place) {
                Some(p) => (p.extent, p.walked) = (seen.extent, seen.walked),
                None if s.variadic || standard => {}
                // A way through the code can leave a register of floating-point
                // numbers as it came.
                None if seen.float && abi != Abi::X86 && !self.program.is_specialised(addr) => {}
                None => return None,
            }
        }
        Some(s)
    }

    /// What the code of a function does and the user did not declare.
    fn disagreement(&self, addr: u64, facts: &Facts) -> Option<String> {
        let s = self.signatures.get(&addr).filter(|_| self.program.is_declared(addr))?;
        let name = &self.program.functions[&addr].name;
        if s.prototype.is_none() {
            let kind = if self.x87_results.get(&addr) == Some(&true) { "a" } else { "no" };
            return Some(format!("0x{addr:x}: the declaration of {name} is not used, because its code returns {kind} floating point number"));
        }
        let more = facts.params.iter().filter(|seen| s.params.iter().all(|p| p.place != seen.place)).count();
        (more > 0 && !s.variadic).then(|| format!("0x{addr:x}: {name} seems to read more parameters than its declaration has: {more} more"))
    }

    /// Whether a function reads a register as one of its parameters.
    fn receives(&self, addr: u64, register: usize) -> bool {
        self.signatures.get(&addr).is_some_and(|s| s.params.iter().any(|p| p.place == Place::Register(register)))
    }

    /// The function of the program that a call or a jump reaches.
    fn reached(&self, call: &Insn) -> Option<u64> {
        call.target().or_else(|| self.calls.functions.get(&call.addr).copied())
    }

    /// Whether a call receives a number at the top of the x87 stack.
    fn takes_float(&self, call: &Insn, target: Option<u64>) -> bool {
        let import = match target {
            Some(t) => self.program.functions.get(&t).and_then(|f| f.forwards.clone()),
            None => build::called_import(self, call),
        };
        import.is_some_and(|n| self.program.pack.takes_float(&n))
    }

    /// Whether a call leaves a result on the x87 stack, when it is known.
    fn float_result(&self, call: &Insn, target: Option<u64>) -> Option<bool> {
        let import = match target {
            Some(t) => match self.x87_results.get(&t) {
                Some(&known) => return Some(known),
                None => self.program.functions.get(&t).and_then(|f| f.forwards.clone()),
            },
            None => build::called_import(self, call),
        };
        let result = self.program.pack.prototype(&import?, &self.program.image)?.result;
        // On x64, other numbers are in the vector registers.
        Some(if self.program.image.abi == Abi::X86 { result.is_float() } else { matches!(result, CType::Named(n) if n == "long double") })
    }

    /// Bytes a called function accesses through one of its pointer arguments.
    fn argument_extent(&self, call: &Call, index: usize) -> Option<u64> {
        if let Callee::Import(name) = &call.callee {
            let place = if name.starts_with("bgh_fill") && index == 0 { Some(2) } else { self.program.pack.size_argument(name, index) };
            let size = place.and_then(|i| call.args.get(i));
            if let Some(size) = size.and_then(Expr::as_const).filter(|s| *s > 0 && *s < 1 << 24) {
                return Some(size);
            }
        }
        let param = |a: &u64| self.signatures.get(a)?.params.get(index);
        let known = |a: &u64| param(a)?.extent;
        // The code can reach more than the first element.
        let seen = |size: u64| if let Callee::Address(a) = &call.callee { known(a).unwrap_or(0).max(size) } else { size };
        match (&call.callee, call.declared(index)) {
            (Callee::Member { function: Some(a), .. }, t) if !matches!(t, Some(CType::Pointer(_))) => known(a),
            (_, Some(CType::Pointer(t))) if is_variant(t) => Some(u64::from(VARIANT_SIZE)),
            (Callee::Member { .. }, None) => Some(u64::from(self.program.image.abi.word())),
            (Callee::Address(a), Some(CType::Pointer(_))) if param(a).is_some_and(|p| p.walked) => None,
            (_, Some(CType::Pointer(t))) => match **t {
                CType::Int(s, _) | CType::Float(s) if s > 1 => Some(seen(u64::from(s))),
                CType::Pointer(_) => Some(seen(u64::from(self.program.image.abi.word()))),
                _ => None,
            },
            (Callee::Address(a), _) => known(a),
            _ => None,
        }
    }
}

/// A function ready to be structured and printed.
#[derive(Clone)]
pub struct Body {
    pub addr: u64,
    /// Why only a part of the function is here.
    part: Option<String>,
    func: Func,
    params: Vec<Param>,
    /// Accepts more arguments than `params`.
    variadic: bool,
    returns: Returns,
    /// Variable of each parameter that is used.
    param_vars: Vec<Option<VarId>>,
    objects: Vec<StackObject>,
    /// Local variables that the symbols describe.
    locals: Vec<NamedSlot>,
}

impl Body {
    /// The described variable that starts at a place of the stack.
    fn local_at(&self, k: i64) -> Option<&NamedSlot> {
        self.locals.iter().find(|l| l.start == k)
    }

    /// The described variable that a stack object holds, if it holds just one. A
    /// structure can be the start of a larger one that nothing describes.
    fn local_object(&self, i: usize) -> Option<&NamedSlot> {
        let o = &self.objects[i];
        // Several structures in a row are an array.
        let more = |l: &&NamedSlot| l.end < o.end && o.end - o.start < 2 * (l.end - l.start) && matches!(l.t, CType::Record(_)) && !self.locals.iter().any(|m| m.start >= l.end && m.start < o.end && !matches!(m.t, CType::Record(_)));
        self.local_at(o.start).filter(|l| l.end == o.end || more(l))
    }
}

/// What one function reveals about itself and about the functions it calls.
struct Facts {
    params: Vec<Param>,
    variadic: bool,
    int_result: Leaves,
    float_result: Leaves,
    /// The upper half of a 64-bit result is computed as well.
    wide_result: bool,
    ends_with_nop: bool,
    /// For conventions with several results: what is in each register at the
    /// end, and which results of other functions are used.
    prepared: Vec<several::Prepared>,
    read: Vec<several::Read>,
    /// Calls whose result is used, with its kind.
    used_results: Vec<(u64, Returns)>,
    /// The same for calls through a table of functions.
    used_in_tables: Vec<(u64, Returns)>,
    flow: unread::Flow,
}

/// Where the value in a result register comes from when a function returns.
#[derive(Default)]
struct Leaves {
    /// The function can end with what another one, that returns nothing, left in
    /// the register.
    left: bool,
    /// Set when the value was computed only to be returned.
    size: Option<u8>,
    /// The value is the result of a computation with floating point numbers.
    computed: bool,
    /// Every way to the end sets the register, and for nothing else.
    sure: bool,
    /// One way to the end leaves what the register held for something else.
    lost: bool,
    /// One way to the end gives a constant that serves for nothing else.
    constant: bool,
    /// A value that also serves for something else takes the whole register.
    wide: bool,
    calls: Vec<u64>,
}

pub fn decompile(program: &Program, only: Option<&BTreeSet<u64>>) -> Output {
    Decompiler::new(program, only).write()
}

/// Everything known about the functions of a program, ready to be written.
pub struct Decompiler<'a> {
    cx: Context<'a>,
    facts: BTreeMap<u64, Facts>,
    failed: BTreeSet<u64>,
    bodies: Vec<Body>,
    /// Texts that the program decrypts or builds.
    pub hidden: Vec<Hidden>,
    /// Addresses of the network that it writes as numbers.
    pub contacts: Vec<Contact>,
}

/// What a `Decompiler` found, without the program: it can be used again when
/// only names change.
pub struct Known {
    signatures: BTreeMap<u64, Signature>,
    changes: BTreeMap<u64, u128>,
    x87_results: BTreeMap<u64, bool>,
    calls: imports::Calls,
    instances: BTreeMap<u64, usize>,
    asked: BTreeMap<u64, BTreeSet<usize>>,
    received: BTreeMap<u64, BTreeSet<usize>>,
    facts: BTreeMap<u64, Facts>,
    failed: BTreeSet<u64>,
    bodies: Vec<Body>,
    hidden: Vec<Hidden>,
    contacts: Vec<Contact>,
}

impl<'a> Decompiler<'a> {
    /// Uses what was found in the same program with other names: see
    /// `changes::only_names`.
    pub fn again(program: &'a Program, known: Known) -> Decompiler<'a> {
        let Known { signatures, changes, x87_results, calls, instances, asked, received, facts, failed, bodies, hidden, contacts } = known;
        let cx = Context { program, signatures, changes, x87_results, calls, instances, asked, received };
        Decompiler { cx, facts, failed, bodies, hidden, contacts }
    }

    pub fn into_known(self) -> Known {
        let Decompiler { cx, facts, failed, bodies, hidden, contacts } = self;
        let Context { program: _, signatures, changes, x87_results, calls, instances, asked, received } = cx;
        Known { signatures, changes, x87_results, calls, instances, asked, received, facts, failed, bodies, hidden, contacts }
    }

    pub fn new(program: &'a Program, only: Option<&BTreeSet<u64>>) -> Decompiler<'a> {
        let mut order = callees_first(program, only, &BTreeMap::new());
        let changes = build::changed_registers(program, &order);
        let mut cx = Context { program, signatures: BTreeMap::new(), changes, x87_results: BTreeMap::new(), calls: imports::Calls::default(), instances: BTreeMap::new(), asked: BTreeMap::new(), received: BTreeMap::new() };
        cx.instances = objects::instances(&cx, order.iter().map(|a| &program.functions[a]));
        let mut followed: BTreeSet<u64> = BTreeSet::new();
        loop {
            for addr in order.iter().filter(|a| followed.insert(**a)) {
                let mut found = imports::through_pointers(&cx, &program.functions[addr]);
                cx.calls.imports.append(&mut found.imports);
                cx.calls.members.append(&mut found.members);
                cx.calls.functions.append(&mut found.functions);
            }
            // Those reached only through a pointer are read as well.
            let all = callees_first(program, only, &cx.calls.functions);
            if all.len() == order.len() {
                break;
            }
            order = all;
            cx.changes = build::changed_registers(program, &order);
        }
        cx.received = several::received(&cx);
        cx.asked = several::asked(&cx);
        if !program.image.abi.is_arm64() {
            for addr in &order {
                let returns = x87::depths(&program.functions[addr], &cx).returns;
                cx.x87_results.insert(*addr, returns);
            }
        }
        let mut facts: BTreeMap<u64, Facts> = BTreeMap::new();
        let mut failed: BTreeSet<u64> = BTreeSet::new();
        progress::SIGNATURES.start();
        for group in groups(&cx, &order) {
            let read = |addr| {
                progress::SIGNATURES.step(order.len());
                let (_, f) = analyse(&program.functions[&addr], &cx, None, None, &[]);
                let signature = cx.described(addr, &f).unwrap_or_else(|| {
                    Signature { params: cx.received_with(addr, &f), returns: Some(if in_doubt(&f) { Returns::Unknown } else { own_result(&f) }), variadic: f.variadic, more: None, prototype: None }
                });
                (signature, f)
            };
            let size: usize = group.iter().map(|a| program.functions[a].code.len()).sum();
            let found = if size < SMALL { one_by_one(&group, read) } else { in_parallel(&group, read) };
            for (&addr, found) in group.iter().zip(found) {
                let Some((signature, f)) = found else {
                    failed.insert(addr);
                    continue;
                };
                cx.signatures.insert(addr, signature);
                facts.insert(addr, f);
            }
        }
        let mut leftovers: BTreeSet<u64> = BTreeSet::new();
        // Once a result is taken for a floating point number, its callers no
        // longer show that they read an integer.
        let as_integers = read_as_integers(&facts);
        for round in 0..2 {
            let mut returns = decide_returns(program, &facts);
            for addr in &leftovers {
                let size = facts[addr].int_result.size.or(as_integers.get(addr).copied());
                returns.insert(*addr, size.map_or(Returns::Nothing, Returns::Int));
            }
            for (addr, s) in cx.signatures.iter().filter(|s| s.1.prototype.is_some()) {
                returns.insert(*addr, s.returns.unwrap_or(Returns::Nothing));
            }
            for (addr, more) in several::decide(&cx, &facts, &mut returns) {
                if let Some(s) = cx.signatures.get_mut(&addr) {
                    // The C library only gives one.
                    s.more = Some(if program.image.told.standard.contains(&addr) { Vec::new() } else { more });
                }
            }
            for (addr, r) in &returns {
                if let Some(s) = cx.signatures.get_mut(addr) {
                    s.returns = Some(*r);
                }
            }
            for (addr, s) in &mut cx.signatures {
                s.set_stacked(&program.image, *addr);
                returns.extend(s.returns.map(|r| (*addr, r)));
            }
            if round == 0 {
                progress::RESULTS.start();
                let again = spread(program, &order, |addr| {
                    progress::RESULTS.step(order.len());
                    analyse(&program.functions[&addr], &cx, None, returns.get(&addr).copied(), &[]).1
                });
                for (addr, f) in order.iter().zip(again) {
                    let Some(f) = f else {
                        failed.insert(*addr);
                        continue;
                    };
                    let params = cx.received_with(*addr, &f);
                    if let Some(s) = cx.signatures.get_mut(addr).filter(|s| s.prototype.is_none()) {
                        s.params = params;
                    }
                    facts.insert(*addr, f);
                }
                leftovers = unread::drop_unread(&mut cx, &facts, &decide_returns(program, &facts));
            }
        }
        let own: Vec<u64> = order.iter().copied().filter(|a| !program.functions[a].library).collect();
        progress::BODIES.start();
        let bodies = spread(program, &own, |addr| {
            progress::BODIES.step(own.len());
            body(&cx, addr, &[])
        });
        for (addr, _) in own.iter().zip(&bodies).filter(|b| b.1.is_none()) {
            failed.insert(*addr);
        }
        cx.signatures.retain(|addr, _| !failed.contains(addr));
        let bodies: Vec<Body> = bodies.into_iter().flatten().filter(|b| !failed.contains(&b.addr)).collect();
        let (hidden, contacts) = (hidden::find(program, &bodies), hidden::contacts(&bodies));
        Decompiler { cx, facts, failed, bodies, hidden, contacts }
    }

    /// Writes all the functions.
    pub fn write(&self) -> Output {
        let mut output = emit::write(&self.cx, &self.bodies, &self.failed, &self.hidden, None);
        output.refused.extend(self.facts.iter().filter_map(|(addr, f)| self.cx.disagreement(*addr, f)));
        output
    }

    /// Writes some functions with all that they need, and nothing else.
    pub fn write_alone(&self, wanted: &Alone) -> Output {
        self.alone(wanted).1
    }

    fn alone(&self, wanted: &Alone) -> (Vec<Body>, Output) {
        let mut partial = wanted.partial.clone();
        loop {
            let addresses: Vec<u64> = partial.iter().map(|p| p.function).collect();
            let cut = spread(self.cx.program, &addresses, |addr| {
                let known = partial.iter().find(|p| p.function == addr)?;
                let mut b = body(&self.cx, addr, &known.values);
                b.part = Some(known.reason.clone());
                Some(b)
            });
            let cut: BTreeMap<u64, Body> = addresses.iter().copied().zip(cut).filter_map(|(a, b)| Some((a, b??))).collect();
            let bodies: Vec<Body> = self.bodies.iter().map(|b| cut.get(&b.addr).unwrap_or(b).clone()).collect();
            let output = emit::write(&self.cx, &bodies, &self.failed, &self.hidden, Some(wanted));
            // What a function does for one command is not enough when others
            // call it for something else.
            let used = |f: u64| output.calls.iter().any(|c| c.to == Some(f) && !cut.contains_key(&c.from));
            let before = partial.len();
            partial.retain(|p| !used(p.function));
            if partial.len() == before {
                return (bodies, output);
            }
        }
    }

    /// Everything, or some functions with their needs, to be written in
    /// several pieces.
    pub fn pieces(&self, wanted: Option<&Alone>) -> Pieces<'_> {
        let (bodies, selected) = match wanted {
            Some(wanted) => {
                let (bodies, selected) = self.alone(wanted);
                (Cow::Owned(bodies), selected)
            }
            None => (Cow::Borrowed(self.bodies.as_slice()), self.write()),
        };
        let prepared = emit::prepare(&self.cx, &bodies);
        Pieces { decompiler: self, bodies, prepared, selected }
    }
}

/// Functions that are written in several pieces.
pub struct Pieces<'a> {
    decompiler: &'a Decompiler<'a>,
    bodies: Cow<'a, [Body]>,
    prepared: emit::Prepared,
    selected: Output,
}

impl Pieces<'_> {
    /// All of them in one piece.
    pub fn selected(&self) -> &Output {
        &self.selected
    }

    /// One output for each set of functions. It declares all that they use,
    /// and defines nothing else.
    pub fn write(&self, sets: &[BTreeSet<u64>]) -> Vec<Output> {
        let order: Vec<u64> = (0..sets.len() as u64).collect();
        let d = self.decompiler;
        let outputs = in_parallel(&order, |i| {
            let alone = Alone { functions: sets[i as usize].clone(), depth: Some(0), ..Alone::default() };
            emit::write_with(&d.cx, &self.bodies, &self.prepared, &d.failed, &d.hidden, Some(&alone), true)
        });
        outputs.into_iter().map(Option::unwrap_or_default).collect()
    }
}

/// What to write alone.
#[derive(Debug, Clone, Default)]
pub struct Alone {
    /// The functions of interest. Those that they need come with them.
    pub functions: BTreeSet<u64>,
    /// Functions of which only a part matters.
    pub partial: Vec<Partial>,
    /// Calls to follow at most. What is further away is only declared.
    pub depth: Option<usize>,
}

/// What a function does when some of its parameters have a known value.
#[derive(Debug, Clone, PartialEq)]
pub struct Partial {
    pub function: u64,
    /// Positions of parameters, from 0, and their values.
    pub values: Vec<(usize, u64)>,
    /// Told to the reader.
    pub reason: String,
}

/// The final form of a function. `values` are those that some of its
/// parameters are known to have.
fn body(cx: &Context, addr: u64, values: &[(usize, u64)]) -> Body {
    let program = cx.program;
    let signature = cx.signatures.get(&addr).cloned().unwrap_or_default();
    let analysed = |whole: &[StackObject]| analyse_with(&program.functions[&addr], cx, Some(&signature), signature.returns, values, whole).0;
    let mut body = analysed(&[]);
    let wholes = grown::find(cx, &body.objects, &mut body.func);
    if !wholes.is_empty() {
        body = analysed(&wholes);
        grown::find(cx, &body.objects, &mut body.func);
    }
    copied::find(cx, &mut body.objects, &mut body.func);
    shared::find(cx, &mut body.objects, &mut body.locals, &mut body.func);
    kinds::find(cx, &body.objects, &mut body.locals, &body.func);
    zeroed::find(cx, &body.locals, &mut body.func);
    lists::find(cx, &body.locals, &body.params, &body.param_vars, &mut body.func);
    ssa::split_critical_edges(&mut body.func);
    if program.image.abi == Abi::X86 {
        optimize::restore_table_starts(&mut body.func, &|from, to| {
            let section = |a| program.image.section_at(a).map(|s| s.addr);
            section(from) != section(to) || !program.objects.contains_key(&from)
        });
    }
    optimize::sink_updates(&mut body.func);
    tries::separate_throws(cx, &mut body.func);
    ssa::destruct(&mut body.func);
    optimize::simplify_switches(&mut body.func);
    tries::find(cx, &mut body.func);
    optimize::merge_blocks(&mut body.func);
    tries::throws(cx, &mut body.func);
    creation::find(cx, &mut body.func);
    later::find(cx, &mut body.func);
    optimize::thread_conditions(&mut body.func);
    optimize::merge_blocks(&mut body.func);
    optimize::advance_before_test(&mut body.func);
    optimize::merge_blocks(&mut body.func);
    optimize::duplicate_returns(&mut body.func);
    optimize::merge_blocks(&mut body.func);
    split::avoid_gotos(&mut body.func);
    name_ends(&mut body);
    name_global_ends(&mut body.func, program);
    count_from_starts(&mut body.func, program);
    let numbers = body.func.pack(&body.param_vars);
    for v in body.param_vars.iter_mut().flatten() {
        *v = numbers[*v].expect("parameters are kept");
    }
    body
}

/// A loop stops at the end of the array it started in, even when another object
/// starts at the same address.
fn name_ends(body: &mut Body) {
    let mut pointers: BTreeMap<VarId, i64> = BTreeMap::new();
    for s in body.func.blocks.iter().flat_map(|b| &b.stmts) {
        if let Stmt::Assign(v, Expr::Stack(k), _) = s {
            pointers.insert(*v, *k);
        }
    }
    let objects = &body.objects;
    let word = body.func.word;
    body.func.for_each_expr_mut(&mut |e| {
        e.visit_mut(&mut |e| {
            let Expr::Bin(op, _, a, b) = e else { return };
            if !op.is_compare() {
                return;
            }
            for (v, end) in [(0, 1), (1, 0)] {
                let sides = [&**a, &**b];
                let (Expr::Var(v), Expr::Stack(k)) = (sides[v], sides[end]) else { continue };
                let from = pointers.get(v).and_then(|p| objects.iter().find(|o| (o.start..o.end).contains(p) && o.end == *k));
                if let Some(o) = from.filter(|o| objects.iter().any(|x| x.start == o.end)) {
                    let place = Expr::bin(Bin::Add, word, Expr::Stack(o.start), Expr::int((o.end - o.start) as u64, word));
                    *(if end == 0 { &mut *a } else { &mut *b }) = Box::new(place);
                    return;
                }
            }
        })
    });
}

/// The same for global data.
fn name_global_ends(func: &mut Func, program: &Program) {
    // Where each pointer starts; `None` when there are several places.
    let mut starts: BTreeMap<VarId, Option<u64>> = BTreeMap::new();
    for s in func.blocks.iter().flat_map(|b| &b.stmts) {
        if let Stmt::Assign(v, Expr::Addr(a), _) = s {
            starts.entry(*v).and_modify(|x| *x = x.filter(|x| x == a)).or_insert(Some(*a));
        }
    }
    let word = func.word;
    func.for_each_expr_mut(&mut |e| {
        e.visit_mut(&mut |e| {
            let Expr::Bin(op, _, a, b) = e else { return };
            if !op.is_compare() {
                return;
            }
            let (v, other) = if matches!(**a, Expr::Var(_)) { (&**a, b) } else { (&**b, a) };
            let (Expr::Var(v), Expr::Addr(end)) = (v, &**other) else { return };
            let Some(from) = starts.get(v).copied().flatten().filter(|from| from < end) else { return };
            let start = program.object_containing(from).unwrap_or(from);
            let size = program.objects.get(&start).map_or(0, |o| o.1);
            let section = |a| program.image.section_at(a).map(|s| s.addr);
            if section(start) == section(end - 1) && (size == 0 || start + size == *end) {
                **other = Expr::bin(Bin::Add, word, Expr::Addr(start), Expr::int(end - start, word));
            }
        })
    });
}

/// Compilers can count from `-n` to zero from the end of an array, or from three
/// with a place before it. Writes such an access from its start, because
/// something else is at that place.
fn count_from_starts(func: &mut Func, program: &Program) {
    let mut firsts: BTreeMap<VarId, Option<i64>> = BTreeMap::new();
    for s in func.blocks.iter().flat_map(|b| &b.stmts) {
        let Stmt::Assign(v, e, _) = s else { continue };
        let first = match e {
            Expr::Const(c, size) => Some(sign_extend(*c, *size)),
            Expr::Bin(Bin::Add, _, x, c) if **x == Expr::Var(*v) && c.as_const().is_some() => continue,
            _ => None,
        };
        firsts.entry(*v).and_modify(|x| *x = x.filter(|x| first == Some(*x))).or_insert(first);
    }
    firsts.retain(|_, first| first.is_some_and(|c| c != 0));
    if firsts.is_empty() {
        return;
    }
    let word = func.word;
    func.for_each_expr_mut(&mut |e| {
        e.visit_mut(&mut |e| {
            let Expr::Bin(Bin::Add, _, a, b) = e else { return };
            let (place, index) = if matches!(**a, Expr::Addr(_)) { (a, &**b) } else { (b, &**a) };
            let Expr::Addr(at) = **place else { return };
            let (x, scale) = match index {
                Expr::Bin(Bin::Mul, _, x, s) => (&**x, s.as_const()),
                Expr::Bin(Bin::Shl, _, x, n) => (&**x, n.as_const().filter(|n| *n < 8).map(|n| 1 << n)),
                x => (x, Some(1)),
            };
            let (Expr::Var(v), Some(scale)) = (x, scale) else { return };
            let Some(first) = firsts.get(v).copied().flatten() else { return };
            let begin = at.wrapping_add((first as u64).wrapping_mul(scale));
            let section = |a| program.image.section_at(a).map(|s| s.addr);
            // Without a symbol, only the first element tells where the array is.
            let start = program.object_containing(begin).or(Some(begin).filter(|b| section(*b).is_some() && section(*b) == section(at.wrapping_sub(1))));
            let Some(start) = start else { return };
            if program.object_containing(at) != Some(start) {
                **place = Expr::bin(Bin::Add, word, Expr::Addr(start), Expr::int(at.wrapping_sub(start), word));
            }
        })
    });
}

/// Runs the work on one function. An error in this program while it handles an
/// unusual function must not lose the others.
pub(crate) fn guarded<T>(work: impl FnOnce() -> T) -> Option<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).ok()
}

/// Results in the same order as `order`; `None` where the work failed.
pub(crate) fn in_parallel<T: Send>(order: &[u64], work: impl Fn(u64) -> T + Sync) -> Vec<Option<T>> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(16).min(order.len());
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results = std::sync::Mutex::new(Vec::with_capacity(order.len()));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            let run = || loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(&addr) = order.get(i) else { break };
                let value = guarded(|| work(addr));
                results.lock().unwrap_or_else(|e| e.into_inner()).push((i, value));
            };
            // Deeply nested code needs a large stack.
            let started = std::thread::Builder::new().stack_size(64 << 20).spawn_scoped(scope, run);
            if started.is_err() {
                run();
            }
        }
    });
    let mut results = results.into_inner().unwrap_or_else(|e| e.into_inner());
    results.sort_by_key(|r| r.0);
    results.into_iter().map(|r| r.1).collect()
}

/// The same for functions of the program. Little code is read on one processor:
/// each wait for the other threads would take longer, when the computer is busy.
pub(crate) fn spread<T: Send>(program: &Program, order: &[u64], work: impl Fn(u64) -> T + Sync) -> Vec<Option<T>> {
    const LITTLE: usize = 4_000;
    let size: usize = order.iter().map(|a| program.functions.get(a).map_or(0, |f| f.code.len())).sum();
    if size < LITTLE { one_by_one(order, work) } else { in_parallel(order, work) }
}

/// The same on one processor. Threads must wait for each other at the end, which
/// takes longer than a little work itself when the computer is busy.
pub(crate) fn one_by_one<T>(order: &[u64], work: impl Fn(u64) -> T) -> Vec<Option<T>> {
    order.iter().map(|a| guarded(|| work(*a))).collect()
}

/// The functions that the code of another one reaches directly.
fn callees<'a>(cx: &'a Context, f: &'a Function) -> impl Iterator<Item = u64> + 'a {
    let calls = f.instructions().filter(|i| matches!(i.name, "call" | "jmp"));
    calls.flat_map(|i| match cx.reached(i) {
        Some(t) => vec![t],
        None => methods_called(cx.program, i.addr),
    })
}

/// The methods that a call through the table of an object can reach.
fn methods_called(program: &Program, call: u64) -> Vec<u64> {
    program.classes.flow.calls.get(&call).map_or(Vec::new(), |c| program.classes.reached(*c).to_vec())
}

/// Groups with fewer instructions are read on one processor.
const SMALL: usize = 10_000;

/// Splits functions that are in the order of `callees_first` into groups: what
/// a function calls is in a group before its own, so that those of a group can
/// be read at the same time. When functions call each other in a circle, the
/// first one in the order does not wait for the others.
fn groups(cx: &Context, order: &[u64]) -> Vec<Vec<u64>> {
    let mut groups: Vec<Vec<u64>> = Vec::new();
    let mut group_of: HashMap<u64, usize> = HashMap::new();
    for &addr in order {
        let before = callees(cx, &cx.program.functions[&addr]).filter_map(|t| group_of.get(&t).map(|g| g + 1));
        let group = before.max().unwrap_or(0);
        group_of.insert(addr, group);
        if groups.len() <= group {
            groups.push(Vec::new());
        }
        groups[group].push(addr);
    }
    groups
}

/// Functions to decompile, called functions before their callers.
/// `pointers` has the functions that some calls reach through a pointer.
fn callees_first(program: &Program, only: Option<&BTreeSet<u64>>, pointers: &BTreeMap<u64, u64>) -> Vec<u64> {
    let own: Vec<&Function> = program.own_functions().collect();
    let read = program.image.told.silent_library;
    let library = program.functions.values().filter(|f| read && f.library && f.forwards.is_none() && program.behind(f.addr).is_none());
    let read_set: BTreeSet<u64> = own.iter().copied().chain(library).map(|f| f.addr).collect();
    let roots: Vec<u64> =
        own.iter().map(|f| f.addr).filter(|a| only.is_none_or(|o| o.contains(a))).collect();
    let mut seen: BTreeSet<u64> = BTreeSet::new();
    let mut order = Vec::new();
    for root in roots {
        if !seen.insert(root) {
            continue;
        }
        let callees = |a: u64| -> Vec<u64> {
            let f = &program.functions[&a];
            let calls = f.instructions().filter(|i| matches!(i.name, "call" | "jmp"));
            let targets = calls.flat_map(|i| match i.target() {
                Some(t) => vec![t],
                None => pointers.get(&i.addr).copied().into_iter().chain(methods_called(program, i.addr)).collect(),
            });
            targets.filter(|t| read_set.contains(t)).collect()
        };
        let mut stack = vec![(root, callees(root))];
        while let Some((a, left)) = stack.last_mut() {
            match left.pop() {
                Some(c) => {
                    if seen.insert(c) {
                        stack.push((c, callees(c)));
                    }
                }
                None => {
                    order.push(*a);
                    stack.pop();
                }
            }
        }
    }
    order
}

/// Runs the analysis. With a signature, the result is the final body.
/// `values` are those that some parameters of a known signature have.
fn analyse(source: &Function, cx: &Context, known: Option<&Signature>, returns: Option<Returns>, values: &[(usize, u64)]) -> (Body, Facts) {
    analyse_with(source, cx, known, returns, values, &[])
}

/// The same, with places of the stack that are known to be one object each.
fn analyse_with(source: &Function, cx: &Context, known: Option<&Signature>, returns: Option<Returns>, values: &[(usize, u64)], whole: &[StackObject]) -> (Body, Facts) {
    let abi = cx.program.image.abi;
    let built = build::build(source, cx, whole);
    let mut func = built.func;
    let entries = ssa::construct(&mut func, &built.sources);
    ssa::split_flags(&mut func);
    let mut int_result = result_leaves(cx, &func, 0, cx.program.image.got);
    let mut float_result = result_leaves(cx, &func, 1, None);
    if abi.is_arm64() && returns_copy(&func) {
        float_result.size = None;
    }
    if cx.x87_results.get(&source.addr) == Some(&true) {
        float_result = Leaves { size: Some(8), sure: true, calls: float_result.calls, ..Leaves::default() };
        int_result.sure = false;
    }
    let prepared = several::prepared(cx, &func, &entries);
    let more = cx.signatures.get(&source.addr).and_then(|s| s.more.clone()).unwrap_or_default();
    let wide_result = abi == Abi::X86 && result_leaves(cx, &func, 2, cx.program.image.got).size.is_some();

    // Mark received values, so that later steps can recognise them.
    let mut received: BTreeMap<usize, VarId> = BTreeMap::new();
    for (&location, &var) in &entries {
        let parameter = int_registers(abi).contains(&location) || float_registers(abi).contains(&location);
        if parameter || result_address(abi) == Some(location) {
            received.insert(location, var);
        }
    }
    let first_stack = if abi == Abi::Win64 { 4 } else { 0 };
    let mut on_stack: BTreeMap<usize, VarId> = BTreeMap::new();
    for (&slot, location) in &built.stack_params {
        if let Some(&var) = entries.get(location).filter(|_| slot >= first_stack) {
            on_stack.insert(slot, var);
        }
    }
    // Before the result is known, keep what the function seems to compute.
    let provisional = if float_result.size.is_some() { Returns::Float(8) } else { Returns::Int(abi.word()) };
    // The first parameter and the result share a register.
    // Once callers show that there is a result, it may be that parameter.
    let decided = matches!(returns, Some(Returns::Int(_))) && abi != Abi::X86;
    let shared = abi == Abi::X86 || int_registers(abi).first() == Some(&0);
    if shared && !decided {
        if let Some(&eax) = received.get(&0) {
            forget_returned(&mut func, 0, eax);
        }
    }
    // So can a parameter and the second result. A function that has nothing to
    // give there leaves the register alone.
    if let Some(&second) = cx.program.image.second_result().and_then(|r| received.get(&r)) {
        forget_returned(&mut func, several::SECOND, second);
    }
    // Those on the stack are already what the function returns.
    if cx.program.image.told.returned.is_empty() {
        set_return_values(&mut func, returns.unwrap_or(provisional), &more, &cx.program.image);
    }
    for (i, &v) in received.values().chain(on_stack.values()).enumerate() {
        func.vars[v].param = Some(i);
    }
    // Parameters keep the size that the symbols declare.
    if let Some(s) = known.filter(|s| s.prototype.is_some() && cx.symbols()) {
        for p in s.params.iter().filter(|p| !p.float) {
            let v = match p.place {
                Place::Register(r) => received.get(&r),
                Place::Stack(n) => on_stack.get(&n),
                Place::Result(_) => None,
            };
            func.widths.extend(v.map(|v| (*v, p.size)));
        }
    }
    // Code of x86 can move a floating point parameter as whole numbers.
    let declared = known.filter(|s| s.prototype.is_some() && cx.symbols()).map_or(&[][..], |s| &s.params);
    for p in declared.iter().filter(|p| p.float) {
        let Place::Stack(n) = p.place else { continue };
        let Some(&v) = on_stack.get(&n).filter(|v| !func.vars[**v].float && func.vars[**v].size == p.size) else { continue };
        func.for_each_expr_mut(&mut |e| {
            e.visit_mut(&mut |e| {
                if *e == Expr::Var(v) {
                    *e = Expr::cast(Cast::FloatToBits, p.size, p.size, Expr::Var(v));
                }
            })
        });
        func.vars[v].float = true;
    }
    if !values.is_empty() {
        // Copies of the parameters become the parameters themselves.
        optimize::optimize(&mut func, &cx.program.image);
    }
    for (i, value) in values {
        let v = match known.and_then(|s| s.params.get(*i)).map(|p| p.place) {
            Some(Place::Register(r)) => received.get(&r),
            Some(Place::Stack(n)) => on_stack.get(&n),
            Some(Place::Result(_)) | None => None,
        };
        if let Some(&v) = v {
            if *value == reactions::COMMAND {
                reactions::ignore_registered(&mut func, v);
            }
            func.set(v, *value);
        }
    }
    optimize::optimize(&mut func, &cx.program.image);
    let passed_on: Vec<Option<VarId>> = int_registers(abi).iter().map(|r| received.get(r).copied()).collect();
    let exact = abi.own().is_some() || !cx.program.image.told.returned.is_empty();
    let in_place = cx.program.image.told.pairs && !cx.program.image.told.rare_pairs;
    drop_guessed_arguments(&mut func, &passed_on, exact, in_place);
    reals::settle(&mut func, matches!(returns, Some(Returns::Float(_))));
    tries::known_methods(cx, &mut func);
    optimize::optimize(&mut func, &cx.program.image);
    // Loops hide some of them until the values around them are gone.
    if drop_guessed_arguments(&mut func, &passed_on, exact, in_place) {
        optimize::optimize(&mut func, &cx.program.image);
    }

    let used = func.use_counts();
    let live = |v: &VarId| used[*v] > 0;
    received.retain(|_, v| live(v));
    on_stack.retain(|_, v| live(v));
    let named = build::variadic_parameters(source, abi);
    let mut params = Vec::new();
    let mut param_vars = Vec::new();
    match known {
        Some(s) => {
            for p in &s.params {
                param_vars.push(match p.place {
                    Place::Register(r) => received.get(&r).copied(),
                    Place::Stack(n) => on_stack.get(&n).copied(),
                    Place::Result(_) => None,
                });
            }
            params = s.params.clone();
        }
        None => {
            let mut places = parameter_places(&func, abi, &received, &on_stack, &built.save_order);
            if let Some(named) = named {
                let ints = &int_registers(abi)[..named.min(int_registers(abi).len())];
                places.retain(|p| matches!(p, Place::Register(r) if ints.contains(r)));
            }
            for place in places {
                let var = match place {
                    Place::Register(r) => received.get(&r).copied(),
                    Place::Stack(n) => on_stack.get(&n).copied(),
                    Place::Result(_) => None,
                };
                let float = matches!(place, Place::Register(r) if r >= VECTOR) || var.is_some_and(|v| func.vars[v].float);
                let saved = built.save_order.iter().find(|s| Place::Register(s.0) == place).map(|s| s.1);
                let size = var.map(|v| func.vars[v].size).or(saved).unwrap_or(abi.word());
                params.push(Param { place, size, float, extent: var.and_then(|v| if func.loose { value_extent(cx, &func, v) } else { pointer_extent(&func, v) }), walked: var.is_some_and(|v| walks_along(&func, v)) });
                param_vars.push(var);
            }
        }
    }
    for v in &mut func.vars {
        v.param = None;
    }
    for (i, v) in param_vars.iter().enumerate() {
        if let Some(v) = v {
            func.vars[*v].param = Some(i);
        }
    }
    let used_in_tables = if known.is_none() { listed::used(cx, &func) } else { Vec::new() };
    let used_results = if known.is_none() { used_results(cx, &func) } else { Vec::new() };
    let facts = Facts {
        params: params.clone(),
        variadic: named.is_some() && !params.is_empty(),
        int_result,
        float_result,
        wide_result,
        ends_with_nop: ends_with_nop(source),
        prepared,
        read: if known.is_none() { several::read(cx, &func) } else { Vec::new() },
        used_results,
        used_in_tables,
        flow: if known.is_none() { unread::follow(cx, &func, &params, &param_vars, returns) } else { unread::Flow::default() },
    };
    let mut body = Body {
        addr: source.addr,
        part: None,
        func,
        variadic: known.filter(|s| s.prototype.is_some()).map_or(named.is_some() && !params.is_empty(), |s| s.variadic),
        params,
        returns: returns.unwrap_or(Returns::Unknown),
        param_vars,
        objects: built.objects,
        locals: built.locals,
    };
    if known.is_some() {
        several::describe(&mut body.func, &cx.program.image.told);
        several::settle(&mut body.func);
        formats::fill(&mut body.func, &cx.program.image.told);
        several::write(&mut body, &more, &cx.program.image);
    }
    (body, facts)
}

/// Whether an instruction only restores registers and the stack pointer.
fn leaves_frame(i: &Insn) -> bool {
    match (i.word, crate::arm64::decode(i.word, i.addr)) {
        (0, _) => matches!(i.name, "leave" | "pop" | "add"),
        (_, Op::Access(a)) => a.load && a.t >= 19,
        (_, Op::AddSub { d: LAST, flags: false, .. }) => true,
        _ => false,
    }
}

/// Unoptimised functions without a result end with a `nop` after a last call.
fn ends_with_nop(source: &Function) -> bool {
    let code: Vec<_> = source.instructions().collect();
    code.iter().enumerate().any(|(i, insn)| {
        insn.name == "ret"
            && code[..i].iter().rev().find(|p| !leaves_frame(p)).is_some_and(|p| p.name == "nop")
    })
}

/// Whether the integer result is a copy of what the register for floating point
/// results holds. Some integers are computed there.
fn returns_copy(func: &Func) -> bool {
    let copies = |b: &Block| {
        let Term::Return(values) = &b.term else { return None };
        let (Some(Expr::Var(int)), Some(float)) = (values.first(), values.get(1)) else { return Some(false) };
        let value = func.blocks.iter().flat_map(|b| &b.stmts).find_map(|s| match s {
            Stmt::Assign(v, e, _) if v == int => Some(e),
            _ => None,
        });
        Some(value.is_some_and(|e| matches!(e, Expr::Cast(..) | Expr::Var(_)) && e.any(&mut |e| e == float)))
    };
    let mut all = func.blocks.iter().filter_map(copies).peekable();
    all.peek().is_some() && all.all(|c| c)
}

fn result_leaves(cx: &Context, func: &Func, which: usize, got: Option<u64>) -> Leaves {
    let mut definition: BTreeMap<VarId, &Stmt> = BTreeMap::new();
    let mut phi: BTreeMap<VarId, &Phi> = BTreeMap::new();
    let mut other_use: BTreeSet<VarId> = BTreeSet::new();
    let mut call_of: BTreeMap<VarId, u64> = BTreeMap::new();
    // With whether something else uses a variable that the value went through.
    let mut queue: Vec<(&Expr, bool)> = Vec::new();
    for b in &func.blocks {
        for p in &b.phis {
            phi.insert(p.var, p);
        }
        for s in &b.stmts {
            if let Stmt::Assign(v, e, _) = s {
                definition.insert(*v, s);
                if let Expr::Call(c) = e {
                    call_of.insert(*v, cx.targets(c).first().copied().unwrap_or(0));
                }
            }
            for e in s.exprs() {
                e.visit(&mut |e| {
                    if let Expr::Var(v) = e {
                        other_use.insert(*v);
                    }
                });
            }
        }
        match &b.term {
            Term::Return(values) => queue.extend(values.get(which).map(|e| (e, false))),
            t => {
                for e in t.exprs() {
                    e.visit(&mut |e| {
                        if let Expr::Var(v) = e {
                            other_use.insert(*v);
                        }
                    });
                }
            }
        }
    }
    let mut out = Leaves::default();
    let mut constant = false;
    let (mut certain, mut sure) = (true, true);
    let mut seen: BTreeSet<(VarId, bool)> = BTreeSet::new();
    let guarded = |e: &Expr| e.any(&mut |e| matches!(e, Expr::Unknown(..)));
    let is_left = |e: &Expr| matches!(e, Expr::Unknown(_, tag) if tag & NO_RESULT != 0 && tag & HIGH_HALF == 0);
    while let Some((e, used)) = queue.pop() {
        let Expr::Var(v) = e else {
            out.left |= is_left(e);
            sure &= e.as_const().is_some();
            out.lost |= matches!(e, Expr::Unknown(..));
            continue;
        };
        if !seen.insert((*v, used)) {
            continue;
        }
        if let Some(p) = phi.get(v) {
            let used = used || other_use.contains(v);
            queue.extend(p.args.iter().map(|a| (&a.1, used)));
            continue;
        }
        let Some(Stmt::Assign(_, value, _)) = definition.get(v) else {
            certain = false;
            // The first parameter of some functions is in the same register.
            out.lost |= which == 0;
            // What the function received there, and does nothing with.
            out.lost |= !used && !other_use.contains(v);
            continue;
        };
        out.lost |= matches!(value, Expr::Unknown(..));
        out.left |= is_left(value);
        sure &= !guarded(value);
        let mut inner = value;
        while let Expr::Cast(_, _, _, x) = inner {
            inner = x;
        }
        if let Expr::Var(x) = inner {
            if let Some(&callee) = call_of.get(x) {
                out.calls.push(callee);
                continue;
            }
        }
        // A copy is worth what it copies.
        let mut copied = value;
        while let Expr::Cast(_, _, _, x) = copied {
            copied = x;
        }
        if let Some(Stmt::Assign(_, first, _)) = Some(copied).and_then(|c| if let Expr::Var(x) = c { definition.get(x) } else { None }) {
            sure = false;
            if guarded(first) {
                certain = false;
                continue;
            }
        }
        let position = matches!(value, Expr::Addr(a) if Some(*a) == got);
        if other_use.contains(v) || used && which == 1 || matches!(value, Expr::Unknown(..)) || position {
            certain = false;
            out.wide |= !matches!(value, Expr::Unknown(..) | Expr::Cast(Cast::Zext, ..)) && !position;
            continue;
        }
        if which == 2 && !is_upper_half(value, &definition) {
            continue;
        }
        let size = match value {
            Expr::Cast(Cast::Zext, from, ..) if which == 1 => *from,
            Expr::Cast(Cast::Zext, from, ..) => (*from).max(4),
            Expr::Const(c, _) if which == 0 && *c <= u64::from(u32::MAX) => {
                constant = true;
                continue;
            }
            // Zero is loaded in the same way for every type.
            Expr::Const(0, _) => continue,
            _ if which == 0 => func.word,
            _ => 8,
        };
        out.size = out.size.max(Some(size));
        out.computed |= value.any(&mut |e| matches!(e, Expr::Cast(Cast::FloatToBits, ..)));
    }
    // `edx` often holds something unrelated: every path must set it.
    if which == 2 && !certain {
        out.size = None;
    }
    if constant && out.size.is_none() {
        out.size = Some(4);
    }
    out.constant = constant;
    out.sure = sure && certain && out.size.is_some() && out.calls.is_empty();
    out
}

/// Whether a value left in `edx` can be the upper half of a result, and not
/// what a division or a multiplication always leaves there.
fn is_upper_half(value: &Expr, definition: &BTreeMap<VarId, &Stmt>) -> bool {
    let mut value = value;
    loop {
        value = match value {
            Expr::Cast(Cast::Trunc, 8, 4, x) => x,
            Expr::Bin(Bin::Shr, 8, x, _) => x,
            Expr::Var(v) => match definition.get(v) {
                Some(Stmt::Assign(_, e, _)) => e,
                _ => return true,
            },
            Expr::Bin(Bin::Mul, 8, x, _) => return !matches!(**x, Expr::Cast(_, 4, 8, _)),
            Expr::Bin(op, size, ..) => return *size == 8 || !matches!(op, Bin::SRem | Bin::URem),
            _ => return true,
        }
    }
}

/// Whether both registers of results hold something at the end. What the callers
/// read says which one is the result.
fn in_doubt(f: &Facts) -> bool {
    let certain = f.float_result.sure && !f.int_result.sure;
    !certain && f.float_result.size.is_some() && (f.int_result.size.is_some() || f.float_result.lost)
}

fn own_result(f: &Facts) -> Returns {
    match (f.float_result.size, f.int_result.size) {
        // What a number computed for something else leaves is no result.
        (Some(_), Some(s)) if f.float_result.lost || f.int_result.sure && !f.float_result.sure => Returns::Int(s),
        (Some(_), None) if f.float_result.lost => Returns::Unknown,
        (Some(s), _) => Returns::Float(s),
        (None, _) if f.wide_result => Returns::Int(8),
        (None, Some(s)) => Returns::Int(s),
        _ => Returns::Unknown,
    }
}

/// The functions whose result others read as an integer, with its size.
fn read_as_integers(facts: &BTreeMap<u64, Facts>) -> BTreeMap<u64, u8> {
    let mut widest: BTreeMap<u64, u8> = BTreeMap::new();
    for (callee, kind) in facts.values().flat_map(|f| &f.used_results) {
        if let Returns::Int(s) = kind {
            let w = widest.entry(*callee).or_default();
            *w = (*w).max(*s);
        }
    }
    widest
}

fn decide_returns(program: &Program, facts: &BTreeMap<u64, Facts>) -> BTreeMap<u64, Returns> {
    let mut out: BTreeMap<u64, Returns> = facts.iter().map(|(a, f)| (*a, own_result(f))).collect();
    // Callers that only read the low bits show the real size of a result.
    let widest = read_as_integers(facts);
    for (callee, w) in &widest {
        if let Some(Returns::Int(s)) = out.get_mut(callee) {
            *s = (*s).min(*w);
        }
    }
    // Number of times that each result is read as an integer, and as a floating
    // point number. A few wrong ones are possible, so it takes many to decide.
    let mut read: BTreeMap<u64, (usize, usize)> = BTreeMap::new();
    for (callee, kind) in facts.values().flat_map(|f| &f.used_results) {
        let count = read.entry(*callee).or_default();
        *if matches!(kind, Returns::Float(_)) { &mut count.1 } else { &mut count.0 } += 1;
    }
    for (callee, f) in facts.iter().filter(|f| in_doubt(f.1)) {
        let (int, float) = read.get(callee).copied().unwrap_or_default();
        let own = if int > float { f.int_result.size.map(Returns::Int) } else { f.float_result.size.map(Returns::Float) };
        if let Some(own) = own.filter(|_| int != float) {
            out.insert(*callee, own);
        }
    }
    let integer = |callee: &u64| read[callee].0 >= 4 && read[callee].0 > 4 * read[callee].1;
    let surely = |callee: &u64| facts[callee].int_result.sure && read[callee].0 >= read[callee].1;
    for f in facts.values() {
        for (callee, kind) in &f.used_results {
            if let Some(r) = out.get_mut(callee) {
                match (*r, *kind) {
                    (Returns::Unknown, k) => *r = k,
                    (Returns::Int(a), Returns::Int(b)) => *r = Returns::Int(a.max(b.min(widest[callee]))),
                    // Copies of memory leave something in the register for
                    // floating point results. Callers know better.
                    (Returns::Float(_), Returns::Int(_)) if integer(callee) => {
                        *r = Returns::Int(facts[callee].int_result.size.unwrap_or(0).max(widest[callee]));
                    }
                    (Returns::Float(_), _) => {}
                    (_, k @ Returns::Float(_)) if !integer(callee) && !surely(callee) => *r = k,
                    _ => {}
                }
            }
        }
    }
    for (callee, kind) in facts.values().flat_map(|f| &f.used_in_tables) {
        out.entry(*callee).and_modify(|r| if *r == Returns::Unknown { *r = *kind });
    }
    // Results that are passed on from another function.
    for _ in 0..4 {
        let mut changed = false;
        for (addr, f) in facts {
            if matches!(out[addr], Returns::Int(_)) {
                for c in &f.int_result.calls {
                    if out.get(c) == Some(&Returns::Unknown) {
                        out.insert(*c, out[addr]);
                        changed = true;
                    }
                }
            }
            if out[addr] == Returns::Unknown && !f.ends_with_nop {
                let result = f.int_result.calls.iter().find_map(|c| out.get(c).copied());
                if let Some(r @ (Returns::Int(_) | Returns::Float(_))) = result {
                    out.insert(*addr, r);
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    for (addr, r) in &mut out {
        // A way to the end without a result says the same, unless others show one.
        let int = &facts[addr].int_result;
        let left = (int.left || int.lost && !int.constant) && matches!(r, Returns::Int(_)) && !widest.contains_key(addr);
        if *r == Returns::Unknown || left {
            *r = Returns::Nothing;
        }
        // Some functions have a fixed role, and their result is always used.
        if let Some(p) = program.pack.role(&program.functions[addr].name, &program.image) {
            *r = Returns::Int(p.result.size(program.image.abi.word()));
        }
    }
    // What a function without a result leaves is no result either.
    for _ in 0..4 {
        let empty = |(addr, f): &(&u64, &Facts)| {
            let lost = f.int_result.calls.iter().any(|c| out.get(c) == Some(&Returns::Nothing));
            lost && matches!(out[*addr], Returns::Int(_)) && !widest.contains_key(*addr) && program.pack.role(&program.functions[*addr].name, &program.image).is_none()
        };
        let found: Vec<u64> = facts.iter().filter(empty).map(|(a, _)| *a).collect();
        if found.is_empty() {
            break;
        }
        out.extend(found.into_iter().map(|a| (a, Returns::Nothing)));
    }
    out
}

fn used_results(cx: &Context, func: &Func) -> Vec<(u64, Returns)> {
    let mut callee_at: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    let mut result: BTreeMap<VarId, Vec<u64>> = BTreeMap::new();
    func.for_each_expr(&mut |e| {
        e.visit(&mut |e| {
            if let Expr::Call(c) = e {
                callee_at.insert(c.site, cx.targets(c));
            }
        })
    });
    let mut out = Vec::new();
    // Values that only reach a `return` say nothing: the register is always there.
    let mut look = |e: &Expr, result: &BTreeMap<VarId, Vec<u64>>, top: bool| {
        e.visit(&mut |x| match x {
            Expr::Var(v) => {
                let called = result.get(v);
                let v = &func.vars[*v];
                let kind = if v.float { Returns::Float(v.size) } else { Returns::Int(v.size) };
                out.extend(called.into_iter().flatten().map(|a| (*a, kind)));
            }
            Expr::Call(c) if !(top && std::ptr::eq(x, e)) => {
                let kind = if c.float { Returns::Float(c.size) } else { Returns::Int(c.size) };
                out.extend(cx.targets(c).into_iter().map(|a| (a, kind)));
            }
            Expr::Unknown(size, site) if site & HIGH_HALF != 0 => {
                let callees = callee_at.get(&(site & !HIGH_HALF)).filter(|_| *size >= 4);
                out.extend(callees.into_iter().flatten().map(|a| (*a, Returns::Int(8))));
            }
            Expr::Unknown(size, site) if *site != 0 => {
                out.extend(callee_at.get(site).into_iter().flatten().map(|a| (*a, Returns::Float((*size).max(4)))));
            }
            _ => {}
        })
    };
    for b in &func.blocks {
        for s in &b.stmts {
            if let Stmt::Assign(v, Expr::Call(c), _) = s {
                result.insert(*v, cx.targets(c));
            }
        }
    }
    for b in &func.blocks {
        for s in &b.stmts {
            let top = matches!(s, Stmt::Assign(..) | Stmt::Eval(_, _));
            s.exprs().into_iter().for_each(|e| look(e, &result, top));
        }
        if !matches!(b.term, Term::Return(_)) {
            b.term.exprs().into_iter().for_each(|e| look(e, &result, false));
        } else {
            b.term.exprs().into_iter().flat_map(Expr::arguments).for_each(|e| look(e, &result, false));
        }
    }
    out
}

/// A function that leaves the register of a result alone does not return what it
/// held before. `place` is the one of the result in what the function returns.
fn forget_returned(func: &mut Func, place: usize, first: VarId) {
    let word = func.word;
    let uses = func.use_counts();
    let mut returned: BTreeMap<VarId, usize> = BTreeMap::new();
    let clear = |e: &mut Expr, returned: &mut BTreeMap<VarId, usize>| match e {
        Expr::Var(v) if *v == first => *e = Expr::Unknown(word, 0),
        Expr::Var(v) => *returned.entry(*v).or_default() += 1,
        _ => {}
    };
    for b in &mut func.blocks {
        // Functions with results on the stack can have none.
        let Term::Return(values) = &mut b.term else { continue };
        if let Some(value) = values.get_mut(place) {
            clear(value, &mut returned);
        }
    }
    let mut done: BTreeSet<VarId> = BTreeSet::new();
    loop {
        // Merged values that the function uses for something else stay whole.
        let next: Vec<VarId> = returned.iter().filter(|r| uses[*r.0] == *r.1 && !done.contains(r.0)).map(|r| *r.0).collect();
        if next.is_empty() {
            return;
        }
        for p in func.blocks.iter_mut().flat_map(|b| &mut b.phis).filter(|p| next.contains(&p.var)) {
            p.args.iter_mut().for_each(|a| clear(&mut a.1, &mut returned));
        }
        done.extend(next);
    }
}

/// Keeps the one value the function really returns.
fn set_return_values(func: &mut Func, returns: Returns, more: &[Extra], image: &Image) {
    let word = func.word;
    for b in &mut func.blocks {
        if let Term::Return(values) = &mut b.term {
            let (rax, xmm0) = (values[0].clone(), values[1].clone());
            let others = several::returned(values, more, image);
            *values = match returns {
                Returns::Nothing | Returns::Unknown => Vec::new(),
                Returns::Int(8) if word == 4 => {
                    vec![stackargs::join(rax, values.get(2).cloned().unwrap_or(Expr::Unknown(4, 0)))]
                }
                Returns::Int(s) => vec![Expr::cast(Cast::Trunc, word, s, rax)],
                Returns::Float(s) => {
                    vec![Expr::cast(Cast::BitsToFloat, s, s, Expr::cast(Cast::Trunc, 8, s, xmm0))]
                }
            };
            values.extend(others);
        }
    }
}

/// Removes guessed arguments that turn out to have no known value, or that are
/// only what the registers held when the function started. `in_place` tells that a
/// function can leave its own parameters there for the ones that it calls.
fn drop_guessed_arguments(func: &mut Func, passed_on: &[Option<VarId>], exact: bool, in_place: bool) -> bool {
    let near = if in_place { 1 } else { 4 };
    // Around a loop, a register can hold either of those.
    let phis: Vec<&Phi> = func.blocks.iter().flat_map(|b| &b.phis).collect();
    let mut leftovers: BTreeSet<VarId> = phis.iter().map(|p| p.var).collect();
    loop {
        let before = leftovers.len();
        for p in &phis {
            let leftover = |e: &Expr| match e {
                Expr::Unknown(..) => true,
                Expr::Var(v) => leftovers.contains(v) || passed_on.contains(&Some(*v)),
                _ => false,
            };
            if !p.args.iter().all(|a| leftover(&a.1)) {
                leftovers.remove(&p.var);
            }
        }
        if leftovers.len() == before {
            break;
        }
    }
    let mut changed = false;
    func.for_each_expr_mut(&mut |e| {
        e.visit_mut(&mut |e| {
            if let Expr::Call(c) = e {
                let known = |a: &Expr| {
                    let leftover = matches!(a, Expr::Var(v) if leftovers.contains(v));
                    !leftover && !a.any(&mut |a| matches!(a, Expr::Unknown(..)))
                };
                let stays = |i: usize, a: &Expr| matches!(a, Expr::Var(v) if passed_on.iter().skip(i).take(near).any(|p| *p == Some(*v)));
                let pointer = matches!(c.callee, Callee::Pointer(_));
                let first = if in_place {
                    // Those that did not move come first, or the call takes one
                    // after the others, and probably no more.
                    let given: Vec<bool> = c.args.iter().enumerate().skip(c.guessed_from).take_while(|a| known(a.1)).map(|(i, a)| !stays(i, a)).collect();
                    let first = given.iter().position(|g| *g).unwrap_or(0);
                    let count = first + given[first..].iter().take_while(|g| **g).count() + 1;
                    Some(count.min(given.len())).filter(|n| c.guessed_from + n < c.args.len())
                } else {
                    // Hardened functions lost up to three arguments, so positions may differ.
                    // Exact conventions only count what the code just put there.
                    c.args.iter().enumerate().skip(c.guessed_from).position(|(i, a)| !exact && !pointer && stays(i, a) || !known(a))
                };
                if let Some(n) = first {
                    c.args.truncate(c.guessed_from + n);
                    changed = true;
                }
            }
        })
    });
    changed
}

fn parameter_places(
    func: &Func,
    abi: Abi,
    received: &BTreeMap<usize, VarId>,
    on_stack: &BTreeMap<usize, VarId>,
    save_order: &[(usize, u8)],
) -> Vec<Place> {
    let ints = int_registers(abi);
    let floats: Vec<usize> = float_registers(abi).collect();
    // A function with variable arguments saves every register at its start.
    let variadic = save_order.len() >= ints.len() + floats.len() - 1;
    let used = |r: &usize| received.contains_key(r) || (!variadic && save_order.iter().any(|s| s.0 == *r));
    let mut out = Vec::new();
    if abi == Abi::Win64 {
        let count = (0..4).rev().find(|&i| used(&ints[i]) || used(&floats[i])).map_or(0, |i| i + 1);
        let count = on_stack.keys().max().map_or(count, |m| m + 1);
        for i in 0..count {
            out.push(match i {
                0..=3 if used(&floats[i]) && !used(&ints[i]) => Place::Register(floats[i]),
                0..=3 => Place::Register(ints[i]),
                _ => Place::Stack(i),
            });
        }
        return out;
    }
    if abi == Abi::X86 {
        let mut registers: Vec<usize> = ints.iter().chain(&floats).copied().filter(|r| received.contains_key(r)).collect();
        // `fastcall` starts with ecx.
        if !received.contains_key(&0) {
            registers.sort_by_key(|&r| (r >= VECTOR, r));
        }
        out.extend(registers.into_iter().map(Place::Register));
        let end = on_stack.keys().max().map_or(0, |m| m + 1);
        let mut slot = 0;
        while slot < end {
            out.push(Place::Stack(slot));
            slot += on_stack.get(&slot).map_or(1, |v| usize::from(func.vars[*v].size.div_ceil(4)));
        }
        return out;
    }
    let stack = on_stack.keys().max().map_or(0, |m| m + 1);
    let int_count = ints.iter().rposition(used).map_or(0, |i| i + 1);
    let float_count = floats.iter().rposition(used).map_or(0, |i| i + 1);
    let mut registers: Vec<usize> = ints[..int_count].iter().chain(&floats[..float_count]).copied().collect();
    // The save order tells how integers and floats alternate, when the compiler
    // did not change it.
    let position = |r: &usize| save_order.iter().position(|s| s.0 == *r);
    let in_order = |some: &[usize]| some.iter().all(|r| position(r).is_some()) && some.is_sorted_by_key(position);
    if in_order(&ints[..int_count]) && in_order(&floats[..float_count]) {
        registers.sort_by_key(position);
    }
    // Large results are written at an address that the caller gives.
    out.extend(result_address(abi).filter(|r| received.contains_key(r)).map(Place::Register));
    out.extend(registers.into_iter().map(Place::Register));
    out.extend((0..stack).map(Place::Stack));
    out
}

/// Size of the value behind an address, in a program where functions only use
/// it during the call: the furthest part that something uses.
fn value_extent(cx: &Context, func: &Func, v: VarId) -> Option<u64> {
    if func.vars[v].size != func.word || func.vars[v].float {
        return None;
    }
    let mut extent = u64::from(func.word);
    let mut fixed = true;
    let offset = |e: &Expr| match e {
        Expr::Var(x) if *x == v => Some(0),
        Expr::Bin(Bin::Add, _, x, c) if **x == Expr::Var(v) => c.as_const(),
        _ => None,
    };
    let mut note = |addr: &Expr, size: u64| match offset(addr) {
        Some(at) => extent = extent.max(at.saturating_add(size)),
        None => fixed &= !matches!(addr, Expr::Bin(Bin::Add, _, x, _) if x.any(&mut |e| *e == Expr::Var(v))),
    };
    func.for_each_expr(&mut |e| {
        e.visit(&mut |e| match e {
            Expr::Load { addr, size, .. } => note(addr, (*size).into()),
            Expr::Call(c) => c.args.iter().enumerate().for_each(|(i, a)| note(a, cx.argument_extent(c, i).unwrap_or(0))),
            _ => {}
        })
    });
    for s in func.blocks.iter().flat_map(|b| &b.stmts) {
        if let Stmt::Store { addr, size, .. } = s {
            note(addr, (*size).into());
        }
    }
    (fixed && extent < 1 << 20).then_some(extent)
}

/// Whether a function reaches memory at a distance from a pointer that changes:
/// `list[i]`, or `*list++` in a loop.
fn walks_along(func: &Func, v: VarId) -> bool {
    if func.vars[v].size != func.word || func.vars[v].float {
        return false;
    }
    let moved = |e: &Expr| matches!(e, Expr::Bin(Bin::Add, _, a, b) if (**a == Expr::Var(v) && b.as_const().is_none()) || (**b == Expr::Var(v) && a.as_const().is_none()));
    let mut found = func.blocks.iter().flat_map(|b| &b.phis).any(|p| p.args.iter().any(|a| a.1 == Expr::Var(v)));
    func.for_each_expr(&mut |e| found |= e.any(&mut |e| moved(e)));
    found
}

/// Size of the memory behind a pointer, when it is only read and written at
/// fixed positions.
fn pointer_extent(func: &Func, v: VarId) -> Option<u64> {
    if func.vars[v].size != func.word || func.vars[v].float {
        return None;
    }
    let mut extent = 0;
    let mut exact = true;
    let mut access = |addr: &Expr, size: u8| -> bool {
        let offset = match addr {
            Expr::Var(x) if *x == v => 0,
            Expr::Bin(Bin::Add, _, x, c) if **x == Expr::Var(v) => match c.as_const() {
                Some(c) => c,
                None => return false,
            },
            _ => return false,
        };
        extent = extent.max(offset + u64::from(size));
        true
    };
    fn walk(e: &Expr, v: VarId, exact: &mut bool, access: &mut dyn FnMut(&Expr, u8) -> bool) {
        match e {
            Expr::Load { addr, size, .. } if access(addr, *size) => {}
            Expr::Var(x) if *x == v => *exact = false,
            // Comparing a pointer with null does not access it.
            Expr::Bin(Bin::Eq | Bin::Ne, _, x, c) if **x == Expr::Var(v) && c.is_const(0) => {}
            _ => e.children().into_iter().for_each(|c| walk(c, v, exact, access)),
        }
    }
    for b in &func.blocks {
        for p in &b.phis {
            p.args.iter().for_each(|a| walk(&a.1, v, &mut exact, &mut access));
        }
        for s in &b.stmts {
            match s {
                Stmt::Store { addr, size, value, .. } => {
                    if !access(addr, *size) {
                        walk(addr, v, &mut exact, &mut access);
                    }
                    walk(value, v, &mut exact, &mut access);
                }
                _ => s.exprs().into_iter().for_each(|e| walk(e, v, &mut exact, &mut access)),
            }
        }
        // A function that makes a structure also returns its address.
        let made = |e: &Expr| matches!(b.term, Term::Return(_)) && *e == Expr::Var(v) && fills(func, v);
        b.term.exprs().into_iter().filter(|e| !made(e)).for_each(|e| walk(e, v, &mut exact, &mut access));
    }
    (exact && extent > 0 && extent < 1 << 20).then_some(extent)
}

/// Whether a function writes everything behind a pointer, and more than one
/// value.
fn fills(func: &Func, v: VarId) -> bool {
    let mut written: Vec<(u64, u64)> = Vec::new();
    for s in func.blocks.iter().flat_map(|b| &b.stmts) {
        let Stmt::Store { addr, size, .. } = s else { continue };
        let at = match addr {
            Expr::Var(x) if *x == v => Some(0),
            Expr::Bin(Bin::Add, _, x, c) if **x == Expr::Var(v) => c.as_const(),
            _ => None,
        };
        written.extend(at.map(|at| (at, at.saturating_add(u64::from(*size)))));
    }
    written.sort_unstable();
    written.dedup();
    let mut end = 0;
    for (from, to) in &written {
        // Fields can have room between them, for their alignment.
        if *from > end && (*from - end >= 8 || from % 4 != 0) {
            return false;
        }
        end = end.max(*to);
    }
    written.len() > 1 && written[0].0 == 0
}
