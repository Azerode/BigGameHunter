//! Functions called through a pointer the compiler loaded earlier.
//!
//! Windows programs call the libraries through a table of pointers. Code that
//! calls the same function several times keeps its pointer in a register, or in
//! the stack when registers run out. Some compilers do the same with the
//! functions of the program. This follows those copies.
//!
//! Some languages call the members of an object through its table, so this also
//! follows the objects whose class is known.

use super::objects::Site;
use super::Context;
use super::ir::{Expr, VECTOR};
use super::optimize::is_fixed;
use super::signature::clobbered;
use super::stackargs;
use crate::arm64::{self, Address, Addresses, Op};
use crate::image::Arch;
use crate::model::Function;
use crate::objects::Meaning;
use crate::x64::*;
use std::collections::BTreeMap;

/// Distance that keeps the addresses of a realigned stack apart from the others.
const REALIGNED: i64 = 1 << 32;

/// What a register or a place of the stack holds.
#[derive(Clone, Copy, PartialEq)]
enum Held<'a> {
    Import(&'a str),
    /// A function of the program.
    Function(u64),
    /// An object, by its class.
    Object(usize),
    /// The table of the members of a class.
    Table(usize),
    /// The member at a place in the table of a class.
    Member(usize, u32),
    /// A position in the stack.
    Place(i64),
    Constant(u64),
}

/// What is known about the calls of a function, by their address.
#[derive(Default)]
pub struct Calls {
    /// Imports reached through a copy of their pointer.
    pub imports: BTreeMap<u64, String>,
    /// The same for functions of the program.
    pub functions: BTreeMap<u64, u64>,
    /// Members of objects.
    pub members: BTreeMap<u64, Site>,
}

/// What is known at one point of the code. Stack positions are relative to the
/// stack pointer at entry.
#[derive(Clone, PartialEq)]
struct State<'a> {
    held: [Option<Held<'a>>; 32],
    stack: [Option<i64>; 32],
    slots: BTreeMap<i64, Held<'a>>,
    /// Variables that always have an object of the same class: each use makes it
    /// when it is not there.
    created: BTreeMap<i64, usize>,
    /// Addresses in the registers of ARM64 code.
    addresses: Addresses,
    /// Size of an address.
    word: i64,
    /// The language tells what its objects are.
    objects: bool,
    /// Where the stack pointer stays, outside of calls.
    level: Option<i64>,
    /// Registers that no longer have the value of the caller.
    changed: u32,
    /// The function keeps the room of its arguments all along.
    keeps_room: bool,
}

/// Registers of 32-bit programs that a function has to restore.
const RESTORED: [u8; 3] = [3, 6, 7];

impl<'a> State<'a> {
    fn position(&self, m: &Mem) -> Option<i64> {
        let base = m.base.filter(|_| m.index.is_none() && m.segment.is_none())?;
        Some(self.stack[usize::from(base) & 31]? + m.disp)
    }

    fn held(&self, cx: &'a Context, o: &Operand, word: u8) -> Option<Held<'a>> {
        match o {
            Operand::Mem(m) if m.rip => {
                let import = cx.program.import_at(m.disp as u64).map(Held::Import);
                let object = || cx.instances.get(&(m.disp as u64)).map(|class| Held::Object(*class));
                import.or_else(object).or_else(|| kept_function(cx, m.disp as u64).map(Held::Function))
            }
            Operand::Mem(m) => match self.position(m) {
                Some(at) => self.slots.get(&at).copied().or_else(|| self.created.get(&at).map(|class| Held::Object(*class))),
                None => match self.held[usize::from(m.base.filter(|_| m.index.is_none())?) & 31]? {
                    Held::Object(class) if m.disp == 0 => Some(Held::Table(class)),
                    Held::Table(class) => Some(Held::Member(class, m.disp as u32)),
                    // The address of a variable.
                    Held::Constant(a) if m.disp == 0 => cx.instances.get(&a).map(|class| Held::Object(*class)),
                    _ => None,
                },
            },
            Operand::Reg(r) if r.class == RegClass::Gp && r.size == word => {
                let r = usize::from(r.num) & 31;
                self.held[r].or_else(|| self.stack[r].map(Held::Place))
            }
            Operand::Imm(v) if cx.program.functions.contains_key(&(*v as u64)) => Some(Held::Function(*v as u64)),
            Operand::Imm(v) if self.objects => Some(Held::Constant(*v as u64 & u64::from(u32::MAX))),
            _ => None,
        }
    }

    fn import(&self, cx: &'a Context, o: &Operand, word: u8) -> Option<&'a str> {
        match self.held(cx, o, word)? {
            Held::Import(name) => Some(name),
            _ => None,
        }
    }

    fn function(&self, cx: &'a Context, o: &Operand, word: u8) -> Option<u64> {
        match (self.held(cx, o, word), o) {
            (Some(Held::Function(f)), _) => Some(f),
            (None, Operand::Reg(r)) if cx.program.image.arch == Arch::Arm64 => {
                self.addresses.get(arm64::location(r.num)).filter(|a| cx.program.functions.contains_key(a))
            }
            _ => None,
        }
    }

    fn set(&mut self, r: u8, held: Option<Held<'a>>, stack: Option<i64>) {
        self.changed |= 1 << (r & 31);
        let place = match held {
            Some(Held::Place(at)) => Some(at),
            _ => None,
        };
        self.held[usize::from(r) & 31] = held.filter(|_| place.is_none());
        self.stack[usize::from(r) & 31] = stack.or(place);
    }

    fn store(&mut self, at: i64, size: u8, held: Option<Held<'a>>) {
        let touched: Vec<i64> = self.slots.range(at + 1 - self.word..at + i64::from(size.max(1))).map(|s| *s.0).collect();
        touched.iter().for_each(|k| {
            self.slots.remove(k);
        });
        if let Some(held) = held.filter(|h| self.objects || matches!(h, Held::Import(_) | Held::Function(_))) {
            self.slots.insert(at, held);
        }
    }

    fn move_stack(&mut self, by: i64) {
        self.stack[usize::from(RSP)] = self.stack[usize::from(RSP)].map(|p| p + by);
    }

    /// Keeps what both states agree on. Returns whether something was lost.
    fn meet(&mut self, other: &State<'a>) -> bool {
        let before = self.clone();
        for r in 0..32 {
            self.held[r] = self.held[r].filter(|_| self.held[r] == other.held[r]);
            self.stack[r] = self.stack[r].filter(|_| self.stack[r] == other.stack[r]);
        }
        self.slots.retain(|k, v| other.slots.get(k) == Some(v));
        self.created.extend(other.created.iter().filter(|c| !before.created.contains_key(c.0)));
        self.level = self.level.filter(|_| self.level == other.level);
        self.changed |= other.changed;
        for r in 0..arm64::LAST {
            self.addresses.set(r, self.addresses.get(r).filter(|_| self.addresses.get(r) == other.addresses.get(r)));
        }
        *self != before
    }

    /// Same as `step` for ARM64, where `call` is the only common instruction.
    fn step_arm64(&mut self, cx: &'a Context, i: &Insn) {
        let op = arm64::decode(i.word, i.addr);
        let position = |s: &Self, address: Address| match address {
            Address::Offset { n, by } | Address::Before { n, by } => Some(s.stack[usize::from(arm64::location(n))]? + by),
            Address::After { n, .. } => s.stack[usize::from(arm64::location(n))],
            _ => None,
        };
        let mut import = None;
        let mut stack = None;
        let mut target = None;
        match op {
            Op::Access(a) => {
                let at = position(self, a.address);
                if a.load && !a.vector && a.size == 8 {
                    let from_table = self.addresses.place(a.address).and_then(|p| cx.program.import_at(p)).map(Held::Import);
                    import = from_table.or_else(|| self.slots.get(&at?).copied());
                    target = Some(a.t);
                    if let Some(second) = a.second {
                        self.set(arm64::location(second), at.and_then(|at| self.slots.get(&(at + 8)).copied()), None);
                    }
                } else if a.load && !a.vector {
                    target = Some(a.t);
                } else if let Some(at) = at.filter(|_| !a.load) {
                    for (t, by) in [Some(a.t), a.second].into_iter().flatten().zip([0, i64::from(a.size)]) {
                        let kept = if a.vector { None } else { self.held[usize::from(arm64::location(t))] };
                        self.store(at + by, a.size, kept.filter(|_| t != arm64::LAST && a.size == 8));
                    }
                }
                if let Address::Before { n, by } | Address::After { n, by } = a.address {
                    let base = arm64::location(n);
                    self.set(base, None, self.stack[usize::from(base)].map(|p| p + by));
                }
            }
            Op::AddSub { sub, flags: false, size: 8, d, n, b: arm64::Source::Imm(v) } => {
                let by = if sub { -(v as i64) } else { v as i64 };
                let to = self.stack[usize::from(arm64::location(n))].map(|p| p + by);
                self.set(arm64::location(d), None, to);
            }
            Op::Logic { op: arm64::Logic::Or, not: false, size: 8, d, n: arm64::LAST, b: arm64::Source::Shifted { m, by: 0, .. }, .. }
                if m != arm64::LAST =>
            {
                let from = usize::from(arm64::location(m));
                (import, stack, target) = (self.held[from], self.stack[from], Some(d));
            }
            _ => arm64::written(&op).into_iter().for_each(|r| self.set(arm64::location(r), None, None)),
        }
        if let Some(t) = target.filter(|t| *t != arm64::LAST) {
            self.set(arm64::location(t), import, stack);
        }
        self.addresses.step(&op, &|_| None);
    }

    fn step(&mut self, cx: &'a Context, source: &Function, i: &Insn, word: u8) {
        if i.word != 0 && i.name != "call" {
            return self.step_arm64(cx, i);
        }
        let bytes = i64::from(word);
        match (i.name, &i.operands[..]) {
            ("cmp" | "test" | "nop" | "endbr32" | "endbr64" | "j" | "jmp" | "ret", _) => {}
            ("call", operands) => {
                let import = operands.first().and_then(|o| self.import(cx, o, word));
                let import = import.or_else(|| cx.program.functions.get(&i.target()?)?.forwards.as_deref());
                if import.is_some_and(|n| cx.program.pack.reserves_stack(n)) {
                    if let Some(Held::Constant(size)) = self.held[usize::from(RAX)] {
                        self.move_stack(-(size as i64));
                    }
                    return;
                }
                let site = self.site(cx, source, i, word);
                let result = match (&site, import) {
                    (Some(site), _) => {
                        if site.member.is_none() {
                            self.forget_passed();
                        }
                        self.result_of_member(cx, site)
                    }
                    (None, Some(name)) if self.objects => self.result_of_library(cx, name),
                    _ => None,
                };
                let removed = match site.and_then(|s| s.slots(word)) {
                    Some(slots) => bytes * slots as i64,
                    None => stackargs::cleanup(cx, source, self.keeps_room, i, i.target(), import).removed,
                };
                self.move_stack(removed);
                for r in clobbered(cx.program.image.abi).into_iter().filter(|&r| r < VECTOR) {
                    self.set(r as u8, None, None);
                    self.addresses.set(arm64::location(r as u8), None);
                }
                if result.is_some() {
                    self.set(RAX, result, None);
                }
            }
            ("push", [o]) => {
                let held = self.held(cx, o, word);
                self.move_stack(-bytes);
                if let Some(at) = self.stack[usize::from(RSP)] {
                    self.store(at, word, held);
                }
                if let Operand::Reg(r) = o {
                    if RESTORED.contains(&r.num) && self.changed & 1 << r.num == 0 {
                        self.changed |= 1 << r.num;
                        self.level = self.stack[usize::from(RSP)];
                    }
                }
            }
            ("pop", [o]) => {
                let import = self.stack[usize::from(RSP)].and_then(|at| self.slots.get(&at).copied());
                self.move_stack(bytes);
                if let Operand::Reg(r) = o {
                    self.set(r.num, import, None);
                }
            }
            ("leave", _) => {
                let frame = self.stack[usize::from(RBP)].map(|p| p + bytes);
                self.set(RSP, None, frame);
                self.set(RBP, None, None);
            }
            ("mov", [Operand::Reg(to), from]) if to.class == RegClass::Gp && to.size == word => {
                self.set(to.num, self.held(cx, from, word), None);
            }
            // The lowest bit of an object can hold a mark of the language.
            ("and", [Operand::Reg(to), Operand::Imm(n)]) if self.objects && to.class == RegClass::Gp && (to.size == word || to.size == 1) && *n as u8 == 0xfe => {}
            // Padding.
            ("lea", [Operand::Reg(to), Operand::Mem(m)]) if m.base == Some(to.num) && m.index.is_none() && m.disp == 0 => {}
            ("lea", [Operand::Reg(to), Operand::Mem(m)]) if m.rip && to.size == word => {
                self.set(to.num, Some(m.disp as u64).filter(|a| cx.program.functions.contains_key(a)).map(Held::Function), None);
            }
            ("lea", [Operand::Reg(to), Operand::Mem(m)]) if to.size == word => self.set(to.num, None, self.position(m)),
            ("add", [Operand::Reg(to), Operand::Imm(n)]) if to.class == RegClass::Gp && to.size == word => {
                self.set(to.num, None, self.stack[usize::from(to.num) & 31].map(|p| p + n));
            }
            ("sub", [Operand::Reg(to), Operand::Imm(n)]) if to.class == RegClass::Gp && to.size == word => {
                self.set(to.num, None, self.stack[usize::from(to.num) & 31].map(|p| p - n));
                // Later, this makes room for a parameter.
                if to.num == RSP && self.level.is_none() {
                    self.level = self.stack[usize::from(RSP)];
                }
            }
            ("and", [Operand::Reg(to), Operand::Imm(_)]) if to.num == RSP && to.class == RegClass::Gp => {
                self.set(RSP, None, Some(-REALIGNED));
            }
            (name, operands) => {
                let held = operands.get(1).filter(|_| name == "mov").and_then(|o| self.held(cx, o, word));
                for (n, o) in operands.iter().enumerate() {
                    match o {
                        Operand::Mem(m) if n == 0 => {
                            if let Some(at) = self.position(m) {
                                self.store(at, m.size, held);
                            }
                        }
                        Operand::Reg(r) if r.class != RegClass::Gp => {}
                        Operand::Reg(r) if n == 0 || matches!(name, "xchg" | "xadd") => self.set(r.num, None, None),
                        _ => {}
                    }
                }
                // Instructions that write registers they do not name.
                let implicit: &[u8] = match name {
                    // Only a repetition counts.
                    "movs" | "cmps" if i.repeat == Repeat::None => &[RSI, RDI],
                    "stos" | "scas" | "ins" if i.repeat == Repeat::None => &[RDI],
                    "lods" | "outs" if i.repeat == Repeat::None => &[RAX, RSI],
                    "mul" | "imul" | "div" | "idiv" | "cdq" | "cwd" | "cqo" | "cdqe" | "cwde" | "cbw" | "cmpxchg" => &[RAX, RDX],
                    "cpuid" | "rdtsc" | "rdtscp" | "xgetbv" | "cmpxchg8b" | "cmpxchg16b" => &[RAX, RCX, RDX, 3],
                    "stos" | "scas" | "ins" => &[RCX, RDI],
                    "lods" | "outs" => &[RAX, RCX, RSI],
                    "movs" | "cmps" => &[RCX, RSI, RDI],
                    _ => &[],
                };
                implicit.iter().for_each(|&r| self.set(r, None, None));
            }
        }
    }

    /// The member of an object that a call reaches.
    fn site(&self, cx: &Context, source: &Function, call: &Insn, word: u8) -> Option<Site> {
        let objects = cx.objects()?;
        let known = match self.held(cx, call.operands.first()?, word) {
            Some(Held::Member(class, place)) => Some((class, place)),
            Some(_) => return None,
            None => None,
        };
        let named = known.and_then(|(class, place)| Some((class, place, objects.member(class, place)?)));
        if let Some((class, place, member)) = named {
            return Some(Site { class: Some(class), place, member: Some(member), taken: None });
        }
        // The check of the result tells the interface and the place.
        let checked = checked_place(cx, source, call);
        let (class, place) = match (checked, known) {
            (Some((class, place)), _) => (class.or(known.map(|k| k.0)), place),
            (None, Some((class, place))) => (Some(class), place),
            (None, None) => (None, called_place(source, call)?),
        };
        let member = class.and_then(|c| objects.member(c, place));
        let taken = if member.is_none() { self.taken(cx, source, call, word) } else { None };
        Some(Site { class, place, member, taken })
    }

    /// Words given to a call that nothing describes: those on the stack that no
    /// call after it needs.
    fn taken(&self, cx: &Context, source: &Function, call: &Insn, word: u8) -> Option<usize> {
        /// Instructions to look at.
        const NEAR: usize = 80;
        const GREATER_OR_EQUAL: u8 = 13;
        let pushed = (self.level? - self.stack[usize::from(RSP)]?) / self.word;
        let (mut depth, mut lowest) = (0, 0);
        let mut at = call.end();
        for _ in 0..NEAR {
            let Some(i) = source.code.get(&at) else { break };
            at = i.end();
            match (i.name, i.operands.first()) {
                ("push", _) => depth += 1,
                ("call", target) => {
                    let import = target.and_then(|o| self.import(cx, o, word));
                    let import = import.or_else(|| cx.program.functions.get(&i.target()?)?.forwards.as_deref());
                    if import.is_none() && i.target().is_none() {
                        break;
                    }
                    depth -= stackargs::cleanup(cx, source, self.keeps_room, i, i.target(), import).removed / self.word;
                }
                // Nothing is wrong with the result.
                ("j", _) if i.cond == Some(GREATER_OR_EQUAL) => at = i.target()?,
                ("jmp", _) => at = i.target().filter(|t| *t > i.addr)?,
                ("j" | "pop" | "leave", _) => break,
                _ if i.stops() => break,
                _ => depth -= stackargs::stack_change(i).unwrap_or(0) / self.word,
            }
            lowest = lowest.min(depth);
        }
        // The object itself is one of them.
        (pushed > 0).then_some((pushed + lowest).max(1) as usize)
    }

    /// What the caller put for a parameter on the stack.
    fn passed(&self, slot: usize) -> Option<Held<'a>> {
        self.slots.get(&(self.stack[usize::from(RSP)]? + self.word * slot as i64)).copied()
    }

    /// A member that nothing describes can put any object where it receives an
    /// address.
    fn forget_passed(&mut self) {
        /// Members have few parameters.
        const MOST: usize = 12;
        let places: Vec<i64> = (0..MOST).filter_map(|i| if let Some(Held::Place(at)) = self.passed(i) { Some(at) } else { None }).collect();
        for at in places {
            if matches!(self.slots.get(&at), Some(Held::Object(_))) {
                self.slots.remove(&at);
            }
        }
    }

    fn result_of_member(&mut self, cx: &Context, site: &Site) -> Option<Held<'a>> {
        let member = site.member.as_ref()?;
        let class = cx.objects()?.of_type(member.result.as_ref()?).map(Held::Object)?;
        if member.direct {
            return Some(class);
        }
        if let Some(Held::Place(at)) = self.passed(member.slots(self.word as u8) - 1) {
            self.store(at, self.word as u8, Some(class));
        }
        None
    }

    fn result_of_library(&mut self, cx: &Context, name: &str) -> Option<Held<'a>> {
        let objects = cx.objects()?;
        let pack = cx.program.pack;
        let first = pack.in_registers(name, &cx.program.image);
        let argument = |s: &Self, i: usize| match i.checked_sub(first) {
            Some(slot) => s.passed(slot),
            None => {
                let r = usize::from([RCX, RDX][i.min(1)]);
                s.held[r].or_else(|| s.stack[r].map(Held::Place))
            }
        };
        let created = |s: &Self| match argument(s, 0) {
            Some(Held::Constant(description)) => objects.described(&cx.program.image, description).map(Held::Object),
            _ => None,
        };
        match pack.meaning(name) {
            Some(Meaning::Store { to, value, variant: false }) => {
                let object = argument(self, value).filter(|h| matches!(h, Held::Object(_)));
                if let Some(Held::Place(at)) = argument(self, to) {
                    self.store(at, self.word as u8, object);
                }
                object
            }
            Some(Meaning::Convert) => match argument(self, 1) {
                Some(Held::Constant(id)) => objects.identified(&cx.program.image, id).map(Held::Object),
                _ => None,
            },
            Some(Meaning::Create) => {
                let (object, place) = (created(self), argument(self, 1));
                if let Some(Held::Place(at)) = place {
                    self.store(at, self.word as u8, object);
                    if let Some(Held::Object(class)) = object {
                        self.created.insert(at, class);
                    }
                }
                None
            }
            Some(Meaning::New) => created(self),
            _ => objects.of_type(&pack.prototype(name, &cx.program.image)?.result).map(Held::Object),
        }
    }
}

/// The place of a member in the table of an object of any class. The object is
/// the first parameter.
fn called_place(source: &Function, call: &Insn) -> Option<u32> {
    /// Instructions that can prepare the parameters.
    const NEAR: usize = 40;
    let Some(Operand::Mem(m)) = call.operands.first() else { return None };
    let table = m.base.filter(|_| m.index.is_none() && m.segment.is_none() && (0..0x1000).contains(&m.disp) && m.disp % 4 == 0)?;
    // The table comes from the start of an object.
    let before = source.code.range(..call.addr).rev().take(NEAR).take_while(|i| i.1.name != "call");
    let load = before.map(|i| i.1).find(|i| matches!(i.operands.first(), Some(Operand::Reg(r)) if r.num == table && r.class == RegClass::Gp && i.name != "push"))?;
    let loaded = matches!((load.name, &load.operands[..]), ("mov", [_, Operand::Mem(o)]) if o.disp == 0 && o.index.is_none() && o.base.is_some() && o.segment.is_none());
    loaded.then_some(m.disp as u32)
}

/// The code can check the result of a member right after its call. The function
/// that does it receives the interface of the object, whose class can be known,
/// and the place of the member.
fn checked_place(cx: &Context, source: &Function, call: &Insn) -> Option<(Option<usize>, u32)> {
    /// The parameters come right before.
    const NEAR: usize = 16;
    let mut pushed: Vec<Option<u64>> = Vec::new();
    let mut at = call.end();
    for _ in 0..NEAR {
        let i = source.code.get(&at)?;
        match (i.name, i.operands.first()) {
            ("push", Some(Operand::Imm(v))) => pushed.push(Some(*v as u64 & u64::from(u32::MAX))),
            ("push", _) => pushed.push(None),
            ("call", _) => {
                let &[place, interface, None, None] = pushed.last_chunk()? else { return None };
                let (place, interface) = (place? as u32, interface?);
                let class = cx.objects()?.identified(&cx.program.image, interface);
                return (place < 0x1000 && place % 4 == 0 && cx.program.image.is_code(interface)).then_some((class, place));
            }
            ("j", _) => {}
            _ if i.stops() => return None,
            _ => {}
        }
        at = i.end();
    }
    None
}

/// The function whose address is at a place that never changes.
fn kept_function(cx: &Context, place: u64) -> Option<u64> {
    let image = &cx.program.image;
    let value = image.read_uint(place, image.abi.word().into()).filter(|_| is_fixed(&Expr::Addr(place), image))?;
    cx.program.functions.contains_key(&value).then_some(value)
}

/// What calls and jumps through a pointer reach.
pub fn through_pointers(cx: &Context, source: &Function) -> Calls {
    let word = cx.program.image.abi.word();
    let mut out = Calls::default();
    let objects = cx.objects();
    let indirect = |i: &Insn| match (i.name, i.operands.first()) {
        ("call" | "jmp", Some(Operand::Reg(_))) => true,
        ("call" | "jmp", Some(Operand::Mem(m))) => !m.rip,
        _ => false,
    };
    let program = cx.program;
    let loads = |i: &Insn| match (i.name, &i.operands[..]) {
        ("mov", [Operand::Reg(_), Operand::Mem(m)]) if m.rip => program.import_at(m.disp as u64).is_some() || kept_function(cx, m.disp as u64).is_some(),
        ("lea", [Operand::Reg(_), Operand::Mem(m)]) => m.rip && program.functions.contains_key(&(m.disp as u64)),
        ("mov", [_, Operand::Imm(v)]) => program.functions.contains_key(&(*v as u64)),
        _ => false,
    };
    if !source.instructions().any(indirect) || objects.is_none() && !source.instructions().any(|i| i.word != 0 || loads(i)) {
        return out;
    }
    let mut entry = State { held: [None; 32], stack: [None; 32], slots: BTreeMap::new(), created: BTreeMap::new(), addresses: Addresses::default(), word: i64::from(word), objects: objects.is_some(), level: None, changed: 0, keeps_room: stackargs::keeps_room(cx, source) };
    entry.stack[usize::from(RSP)] = Some(0);
    if let Some((objects, f)) = objects.and_then(|o| Some((o, o.functions.get(&source.addr)?))) {
        let given = f.class.into_iter().chain(f.params.iter().map_while(|p| objects.of_type(&p.1)));
        for (i, class) in given.enumerate() {
            entry.slots.insert(entry.word * (i as i64 + 1), Held::Object(class));
        }
    }
    let mut before: BTreeMap<u64, State> = BTreeMap::new();
    let mut queue = vec![(source.addr, entry)];
    // States only lose facts, so this ends. The limit is for damaged programs.
    let mut budget = 64 * source.code.len() + 1000;
    while let Some((start, state)) = queue.pop() {
        let mut state = match before.get_mut(&start) {
            None => {
                before.insert(start, state.clone());
                state
            }
            Some(known) => {
                if !known.meet(&state) {
                    continue;
                }
                known.clone()
            }
        };
        let mut at = start;
        while let Some(i) = source.code.get(&at) {
            budget = budget.saturating_sub(1);
            if budget == 0 {
                return Calls::default();
            }
            if indirect(i) {
                match i.operands.first().and_then(|o| state.import(cx, o, word)) {
                    Some(name) => drop(out.imports.insert(at, name.to_string())),
                    None => drop(out.imports.remove(&at)),
                }
                match i.operands.first().and_then(|o| state.function(cx, o, word)) {
                    Some(f) => drop(out.functions.insert(at, f)),
                    None => drop(out.functions.remove(&at)),
                }
                match state.site(cx, source, i, word) {
                    Some(site) => drop(out.members.insert(at, site)),
                    None => drop(out.members.remove(&at)),
                }
            }
            state.step(cx, source, i, word);
            if let Some(table) = source.switches.get(&at) {
                queue.extend(table.targets.iter().map(|&t| (t, state.clone())));
            }
            let elsewhere = source.detours.get(&at).or_else(|| source.handlers.get(&at));
            queue.extend(elsewhere.map(|&t| (t, state.clone())));
            queue.extend(source.ways.get(&at).into_iter().flatten().map(|w| (w.start, state.clone())));
            if matches!(i.name, "j" | "jmp") {
                queue.extend(i.target().map(|t| (t, state.clone())));
            }
            if i.stops() {
                break;
            }
            at = i.end();
            if source.leaders.contains(&at) {
                queue.push((at, state));
                break;
            }
        }
    }
    out
}
