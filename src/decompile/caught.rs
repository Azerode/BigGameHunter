//! Follows the code between something thrown and the start of a `catch`. It
//! destroys objects, then compares a number with those of the types.

use super::ir::*;
use super::lift::{Flow, Lifter};
use super::simplify::simplify;
use crate::exceptions::Step;
use crate::image::Abi;
use crate::model::Program;
use crate::x64::{RAX, RDX};
use std::collections::{HashMap, HashSet};

/// Instructions to look at before giving up.
const MOST_STEPS: usize = 2000;
/// Instructions that compare the number again, at the start of a `catch`.
const MOST_TESTS: usize = 100;
/// Values larger than this are not followed.
const LARGEST_VALUE: usize = 12;

/// The way to a `catch`.
pub struct Way {
    /// What follows the call that gives the object.
    pub start: u64,
    /// The instructions before it, in order.
    pub path: Vec<u64>,
}

/// What is known, counted from the values at the start.
#[derive(Clone, Default)]
struct Known {
    vars: HashMap<VarId, Expr>,
    memory: Vec<(Expr, Expr)>,
}

impl Known {
    fn value(&self, e: &Expr, func: &Func) -> Expr {
        let mut out = e.clone();
        out.visit_mut(&mut |e| match e {
            Expr::Var(v) => {
                if let Some(known) = self.vars.get(v) {
                    *e = known.clone();
                }
            }
            Expr::Load { addr, size, .. } => {
                simplify(addr, func);
                let found = self.memory.iter().rev().find(|(a, _)| a == &**addr).map(|(_, v)| v.clone());
                *e = match found {
                    Some(v) => {
                        let from = func.size_of(&v);
                        if from >= *size { Expr::cast(Cast::Trunc, from, *size, v) } else { Expr::Unknown(*size, 0) }
                    }
                    None => Expr::Unknown(*size, 0),
                };
            }
            _ => {}
        });
        simplify(&mut out, func);
        if out.nodes() > LARGEST_VALUE { Expr::Unknown(func.size_of(e), 0) } else { out }
    }

    fn apply(&mut self, s: &Stmt, func: &Func) {
        match s {
            Stmt::Assign(v, e, _) => {
                let value = self.value(e, func);
                self.vars.insert(*v, value);
            }
            Stmt::Store { addr, value, .. } => {
                let (addr, value) = (self.value(addr, func), self.value(value, func));
                self.memory.retain(|(a, _)| *a != addr);
                self.memory.push((addr, value));
            }
            _ => {}
        }
    }
}

/// Every register, without a value yet.
pub fn registers(word: u8) -> Func {
    let mut func = Func { addr: 0, word, blocks: Vec::new(), vars: Vec::new(), bottom: 0, starts: Default::default(), named: Default::default(), widths: Default::default(), inputs: Default::default(), maps: Vec::new(), loose: false, methods: Default::default(), caught: Vec::new(), passed: Default::default() };
    for n in 0..LOCATIONS {
        func.new_var(if n < VECTOR { word } else if n == FLAGS { 1 } else { 8 }, Origin::Register(n as u8));
    }
    func
}

/// The registers that have the object and the number of its type, when the
/// program comes to the place that a table gives.
pub fn received(abi: Abi) -> (VarId, VarId) {
    if abi.is_arm64() { (0, 1) } else { (RAX.into(), RDX.into()) }
}

/// Two `catch` can start with the same call and look at the number again after
/// it: goes to what each one does.
fn decided(program: &Program, start: u64, mut known: Known, func: &mut Func) -> u64 {
    known.vars.insert(received(program.image.abi).0, Expr::Unknown(func.word, 0));
    let (mut start, mut at) = (start, start);
    // Damaged code can lead back to itself.
    for _ in 0..MOST_TESTS {
        let Some(insn) = program.decode(at) else { break };
        let mut lifter = Lifter::new(func).with_image(&program.image);
        let flow = lifter.insn(&insn);
        let stmts = std::mem::take(&mut lifter.stmts);
        stmts.iter().for_each(|s| known.apply(s, func));
        let branches = matches!(flow, Flow::Branch(..));
        at = match flow {
            Flow::Next if matches!(insn.name, "cmp" | "test") => insn.end(),
            Flow::Branch(c, target) => match known.value(&c, func).as_const() {
                Some(0) => insn.end(),
                Some(_) => target,
                None => break,
            },
            _ => break,
        };
        if branches {
            start = at;
        }
    }
    start
}

/// Finds the `catch` that starts for a number. `called` gives the name of the
/// function that a call leads to.
pub fn follow(program: &Program, address: u64, number: u64, called: &dyn Fn(u64) -> Option<String>) -> Option<Way> {
    let word = program.image.abi.word();
    let mut func = registers(word);
    let mut first = Known::default();
    first.vars.insert(received(program.image.abi).1, Expr::int(number, word));
    let mut queue = vec![(address, first, Vec::new())];
    let mut seen = HashSet::new();
    while let Some((mut at, mut known, mut path)) = queue.pop() {
        while seen.insert(at) && seen.len() < MOST_STEPS {
            let insn = program.decode(at)?;
            let mut lifter = Lifter::new(&mut func).with_image(&program.image);
            let flow = lifter.insn(&insn);
            let stmts = std::mem::take(&mut lifter.stmts);
            stmts.iter().for_each(|s| known.apply(s, &func));
            let mut next = insn.end();
            match flow {
                Flow::Next => path.push(at),
                Flow::Call(target, _) => {
                    let name = target.and_then(called);
                    let step = name.as_ref().and_then(|n| program.pack.step(n));
                    if step == Some(Step::Begin) {
                        return Some(Way { start: decided(program, next, known, &mut func), path });
                    }
                    if step == Some(Step::Resume) || name.is_some_and(|n| program.pack.never_returns(&n)) {
                        break;
                    }
                    for r in super::signature::clobbered(program.image.abi) {
                        known.vars.insert(r, Expr::Unknown(func.vars[r].size, 0));
                    }
                }
                Flow::Jump(Some(target), _) => next = target,
                Flow::Branch(c, target) => match known.value(&c, &func).as_const() {
                    Some(0) => {}
                    Some(_) => next = target,
                    None => queue.push((target, known.clone(), path.clone())),
                },
                Flow::Jump(None, _) | Flow::Return | Flow::Stop => break,
            }
            at = next;
        }
    }
    None
}
