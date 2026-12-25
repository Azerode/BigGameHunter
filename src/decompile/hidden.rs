//! Texts that a program keeps out of sight: encrypted in its data, or built
//! piece by piece.

use super::compute::Computer;
use super::ir::*;
use super::{guarded, Body};
use crate::model::Program;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Shortest text worth showing.
const SHORTEST: usize = 4;
/// Longest one: more is probably the data of something else.
const LONGEST: usize = 1000;
/// Expressions to compute for one call, and for the whole program.
const ONE: u32 = 300_000;
const ALL: u64 = 60_000_000;

/// A text that is not in the file as it is.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Hidden {
    /// The instruction after which the text exists, and its function.
    pub at: u64,
    pub function: u64,
    pub text: String,
    /// The function that decrypts it. `None` when it is done on the spot.
    pub by: Option<u64>,
}

/// Finds the hidden texts of some functions.
pub fn find(program: &Program, bodies: &[Body]) -> Vec<Hidden> {
    let known: BTreeMap<u64, &Body> = bodies.iter().map(|b| (b.addr, b)).collect();
    let changing: BTreeSet<u64> = bodies.iter().filter(|b| transforms(&b.func)).map(|b| b.addr).collect();
    let plain: Vec<String> = crate::features::texts(&program.image).into_iter().map(|t| t.2).collect();
    let mut search = Search { program, known: &known, plain: plain.join("\n"), left: ALL, seen: BTreeMap::new(), out: BTreeSet::new() };
    for body in bodies {
        search.built(body);
        search.calls(body, &changing);
        if changing.contains(&body.addr) {
            search.loops(body);
        }
    }
    let mut out: Vec<Hidden> = Vec::new();
    for h in search.out {
        // The end of a text that is already there says nothing more.
        if !out.iter().any(|o| o.function == h.function && o.text.contains(&h.text)) {
            out.retain(|o| o.function != h.function || !h.text.contains(&o.text));
            out.push(h);
        }
    }
    out
}

/// An IP address or a port given to the system as numbers.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Contact {
    pub at: u64,
    pub function: u64,
    /// `192.0.2.7:80`, or `port 80`.
    pub address: String,
}

/// Reads the structures that `connect` and others receive. They hold a family,
/// 2 for IP, then the port and the address with their first byte first.
pub fn contacts(bodies: &[Body]) -> Vec<Contact> {
    let mut out = BTreeSet::new();
    for body in bodies {
        let func = &body.func;
        let mut bytes: BTreeMap<i64, u8> = BTreeMap::new();
        for s in func.blocks.iter().flat_map(|b| &b.stmts) {
            if let Stmt::Store { addr: Expr::Stack(k), size, value: Expr::Const(v, _), .. } = s {
                bytes.extend((0..i64::from((*size).min(8))).map(|i| (k + i, (v >> (8 * i)) as u8)));
            }
        }
        func.for_each_expr(&mut |e| {
            e.visit(&mut |e| {
                let Expr::Call(c) = e else { return };
                let Callee::Import(name) = &c.callee else { return };
                let place = match name.as_str() {
                    "connect" | "bind" | "WSAConnect" => 1,
                    "sendto" => 4,
                    _ => return,
                };
                let Some(Expr::Stack(k)) = c.args.get(place) else { return };
                let byte = |i: i64| bytes.get(&(k + i)).copied();
                let (Some(2), Some(0), Some(high), Some(low)) = (byte(0), byte(1), byte(2), byte(3)) else { return };
                let port = u16::from_be_bytes([high, low]);
                let address = match (byte(4), byte(5), byte(6), byte(7)) {
                    (Some(a), Some(b), Some(c), Some(d)) if [a, b, c, d] != [0; 4] => format!("{a}.{b}.{c}.{d}:{port}"),
                    _ => format!("port {port}"),
                };
                if port != 0 {
                    out.insert(Contact { at: c.site, function: body.addr, address });
                }
            });
        });
    }
    out.into_iter().collect()
}

/// Whether a function changes bits and writes results. There may be no loop: a
/// short text is often handled eight bytes at a time.
fn transforms(func: &Func) -> bool {
    let mut mixes = false;
    func.for_each_expr(&mut |e| {
        e.visit(&mut |e| {
            mixes |= matches!(e, Expr::Bin(Bin::Xor | Bin::Rol | Bin::Ror | Bin::Shl | Bin::Shr | Bin::Sub, ..) | Expr::Un(Un::Not, ..));
            // A constant is subtracted by adding its opposite.
            mixes |= matches!(e, Expr::Bin(Bin::Add, 1, _, c) if c.as_const().is_some());
        });
    });
    let stores = func.blocks.iter().flat_map(|b| &b.stmts).any(|s| matches!(s, Stmt::Store { .. }));
    mixes && stores
}

/// Blocks from which a loop starts.
fn loops(func: &Func) -> BTreeSet<BlockId> {
    let order = super::graph::reverse_postorder(func);
    let place: BTreeMap<BlockId, usize> = order.iter().enumerate().map(|(i, b)| (*b, i)).collect();
    let later = |from: &BlockId, to: &BlockId| place.get(from) >= place.get(to);
    let starts: BTreeSet<BlockId> = order.iter().flat_map(|b| func.blocks[*b].term.targets().into_iter().filter(|t| later(b, t))).collect();
    let mut out = BTreeSet::new();
    for b in &order {
        let into = func.blocks[*b].term.targets().into_iter().any(|t| starts.contains(&t) && !later(b, &t));
        if into || starts.contains(b) && *b == 0 {
            out.insert(*b);
        }
    }
    out
}

struct Search<'a> {
    program: &'a Program,
    known: &'a BTreeMap<u64, &'a Body>,
    /// Everything that can be read in the file.
    plain: String,
    left: u64,
    /// Texts that each call gives, by function and arguments.
    seen: BTreeMap<(u64, Vec<Option<u64>>), Vec<String>>,
    out: BTreeSet<Hidden>,
}

impl Search<'_> {
    fn computer(&self) -> Option<Computer<'_>> {
        let left = u32::try_from(self.left).unwrap_or(u32::MAX).min(ONE);
        (left > 0).then(|| Computer::new(&self.program.image, self.known, left))
    }

    /// Texts written as numbers, such as `0x6c6c6568` for `hell`.
    fn built(&mut self, body: &Body) {
        for b in &body.func.blocks {
            let mut bytes: BTreeMap<i64, u8> = BTreeMap::new();
            let mut last = 0;
            for s in &b.stmts {
                let Stmt::Store { addr: Expr::Stack(k), size, value: Expr::Const(v, _), from, .. } = s else { continue };
                bytes.extend((0..i64::from((*size).min(8))).map(|i| (k + i, (v >> (8 * i)) as u8)));
                last = from.addresses().last().copied().unwrap_or(last);
            }
            for text in texts(&bytes) {
                self.add(body.addr, last, text, None);
            }
        }
    }

    /// Calls of functions that transform data, with what they are given.
    fn calls(&mut self, body: &Body, changing: &BTreeSet<u64>) {
        for b in &body.func.blocks {
            let mut calls: Vec<Call> = Vec::new();
            let mut before: Vec<(i64, u8, u64)> = Vec::new();
            for s in &b.stmts {
                if let Stmt::Store { addr: Expr::Stack(k), size, value: Expr::Const(v, _), .. } = s {
                    before.push((*k, *size, *v));
                }
                for e in s.exprs() {
                    e.visit(&mut |e| if let Expr::Call(c) = e { calls.push((**c).clone()) });
                }
                for c in calls.drain(..) {
                    self.call(body, &c, &before, changing);
                }
            }
            for e in b.term.exprs() {
                e.visit(&mut |e| if let Expr::Call(c) = e { calls.push((**c).clone()) });
            }
            for c in calls {
                self.call(body, &c, &before, changing);
            }
        }
    }

    fn call(&mut self, body: &Body, call: &Call, before: &[(i64, u8, u64)], changing: &BTreeSet<u64>) {
        let Callee::Address(to) = call.callee else { return };
        let to = self.program.behind(to).unwrap_or(to);
        if !changing.contains(&to) {
            return;
        }
        let Some(mut computer) = self.computer() else { return };
        let frame = computer.frame();
        let mut local = false;
        let arguments: Vec<Option<u64>> = call.args.iter().map(|a| match a {
            Expr::Const(v, _) | Expr::Addr(v) => Some(*v),
            Expr::Stack(k) => {
                local = true;
                Some(frame.wrapping_add(*k as u64))
            }
            _ => None,
        }).collect();
        let key = (to, arguments);
        let texts = match self.seen.get(&key).filter(|_| !local) {
            Some(texts) => texts.clone(),
            None => {
                for (k, size, v) in before.iter().filter(|_| local) {
                    computer.write(frame.wrapping_add(*k as u64), *size, Some(*v));
                }
                let _ = guarded(|| computer.call(to, &key.1).is_ok());
                let used = ONE.saturating_sub(computer.left());
                let found = written(&computer);
                self.left = self.left.saturating_sub(used.into());
                self.seen.insert(key, found.clone());
                found
            }
        };
        for t in texts {
            self.add(body.addr, call.site, t, Some(to));
        }
    }

    /// Loops that decrypt data on the spot.
    fn loops(&mut self, body: &Body) {
        let mut starts = loops(&body.func);
        starts.insert(0);
        for start in starts {
            let Some(mut computer) = self.computer() else { return };
            let _ = guarded(|| computer.run(&body.func, start, HashMap::new()).is_ok());
            let used = ONE.saturating_sub(computer.left());
            let found = written(&computer);
            self.left = self.left.saturating_sub(used.into());
            for t in found {
                self.add(body.addr, body.func.blocks[start].addr, t, None);
            }
        }
    }

    fn add(&mut self, function: u64, at: u64, text: String, by: Option<u64>) {
        if !self.plain.contains(&text) {
            self.out.insert(Hidden { at, function, text, by });
        }
    }
}

/// Texts in what was written.
fn written(computer: &Computer) -> Vec<String> {
    let bytes: BTreeMap<i64, u8> = computer.memory.iter().filter_map(|(a, b)| Some((*a as i64, (*b)?))).collect();
    texts(&bytes)
}

/// Texts in one byte or two for each letter, among bytes at known places.
fn texts(bytes: &BTreeMap<i64, u8>) -> Vec<String> {
    let mut out = Vec::new();
    let mut run: Vec<u8> = Vec::new();
    let mut next = None;
    for (at, b) in bytes {
        if next != Some(*at) {
            pieces(&std::mem::take(&mut run), &mut out);
        }
        run.push(*b);
        next = at.checked_add(1);
    }
    pieces(&run, &mut out);
    out
}

fn pieces(run: &[u8], out: &mut Vec<String>) {
    let plain = |b: u8| matches!(b, b' '..=b'~' | b'\t' | b'\n' | b'\r');
    let mut keep = |text: String| {
        if (SHORTEST..=LONGEST).contains(&text.len()) && readable(&text) && !out.contains(&text) {
            out.push(text);
        }
    };
    for part in run.split(|b| *b == 0) {
        if part.iter().all(|b| plain(*b)) {
            keep(part.iter().map(|b| char::from(*b)).collect());
        }
    }
    for start in 0..2.min(run.len()) {
        let units: Vec<[u8; 2]> = run[start..].chunks_exact(2).map(|c| [c[0], c[1]]).collect();
        for part in units.split(|u| *u == [0, 0]) {
            if part.len() >= SHORTEST && part.iter().all(|u| u[1] == 0 && plain(u[0])) {
                keep(part.iter().map(|u| char::from(u[0])).collect());
            }
        }
    }
}

/// Mostly letters, unlike tables of numbers that happen to be printable.
fn readable(text: &str) -> bool {
    let letters = text.chars().filter(|c| c.is_ascii_alphanumeric()).count();
    let different: BTreeSet<char> = text.chars().collect();
    5 * letters >= 3 * text.len() && different.len() >= 3 && text.chars().any(|c| c.is_ascii_alphabetic() || c == '.')
}
