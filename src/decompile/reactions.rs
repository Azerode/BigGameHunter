//! What a window does when it receives a message.
//!
//! A procedure receives all the messages of a window, and tells them apart by
//! number. Its code can do that in many ways, so nothing looks for a test here:
//! the function is computed with the values of one message, and what is left is
//! what the message does.

use super::ir::*;
use super::links::arguments;
use super::{analyse, guarded, in_parallel, spread, Body, Decompiler, Partial};
use std::collections::{BTreeMap, BTreeSet};

/// Message that menus, buttons and shortcuts send. Its number comes in the
/// second parameter, and that of the command in the third.
pub const COMMAND: u64 = 0x111;
/// A message and a command that no program uses.
const NO_MESSAGE: u64 = 0xbe51;
const NO_COMMAND: u64 = 0xeb1d;
/// Functions that can hand a command to one another.
const DEEPEST: usize = 6;

/// Some messages get their number while the program runs, always above 0xc000.
/// The program keeps it in memory, and it is never that of commands.
pub fn ignore_registered(func: &mut Func, message: VarId) {
    func.for_each_expr_mut(&mut |e| {
        e.visit_mut(&mut |e| {
            let Expr::Bin(op @ (Bin::Eq | Bin::Ne), _, a, b) = e else { return };
            let message = Expr::Var(message);
            let stored = if **a == message { &**b } else { &**a };
            if (**a == message || **b == message) && stored.any(&mut |e| matches!(e, Expr::Load { .. })) {
                *e = Expr::int(u64::from(*op == Bin::Ne), 1);
            }
        })
    });
}

/// The code that answers a command.
#[derive(Debug, Clone, PartialEq)]
pub struct Reaction {
    pub command: u32,
    /// The procedure, then the functions that receive the command from it.
    pub path: Vec<Partial>,
    /// First instruction that only runs for this command.
    pub at: u64,
    /// Functions of the program that it calls.
    pub calls: BTreeSet<u64>,
}

/// What a function does with known parameters.
#[derive(Default)]
struct Effects {
    /// Instructions that change memory or call something.
    places: BTreeSet<u64>,
    calls: BTreeMap<u64, (Option<u64>, Vec<Option<u64>>)>,
}

impl Decompiler<'_> {
    /// Functions of the program that nothing seems to call and that answer
    /// commands.
    pub fn procedures(&self, candidates: &[u64]) -> BTreeSet<u64> {
        let answers = spread(self.cx.program, candidates, |addr| {
            let body = self.bodies.iter().find(|b| b.addr == addr).filter(|b| (3..=4).contains(&b.params.len()))?;
            let doing = |message| Some(self.effects(&self.with(body.addr, &[(1, message)])?).places);
            (doing(COMMAND)? != doing(NO_MESSAGE)?).then_some(addr)
        });
        answers.into_iter().flatten().flatten().collect()
    }

    /// What a procedure does for each of these commands.
    pub fn reactions(&self, procedure: u64, commands: &BTreeSet<u32>) -> Vec<Reaction> {
        let Some(start) = self.with(procedure, &[(1, COMMAND)]) else { return Vec::new() };
        let Some(none) = self.given(&start, 2, NO_COMMAND).map(|b| self.effects(&b)) else { return Vec::new() };
        let commands: Vec<u64> = commands.iter().map(|c| u64::from(*c)).collect();
        let found = in_parallel(&commands, |command| {
            let first = Partial { function: procedure, values: vec![(1, COMMAND), (2, command)], reason: String::new() };
            let does = self.effects(&self.given(&start, 2, command)?);
            self.reaction(command, vec![first], &none, &does)
        });
        found.into_iter().flatten().flatten().collect()
    }

    /// Compares what the last function of a path does for a command and for
    /// one that does not exist.
    fn reaction(&self, command: u64, path: Vec<Partial>, none: &Effects, does: &Effects) -> Option<Reaction> {
        let own: BTreeSet<u64> = does.places.difference(&none.places).copied().collect();
        if let Some(at) = own.first() {
            let calls = does.calls.iter().filter(|c| own.contains(c.0)).filter_map(|c| c.1 .0);
            return Some(Reaction { command: command as u32, at: *at, calls: calls.collect(), path });
        }
        if path.len() >= DEEPEST {
            return None;
        }
        // The same calls happen, but one of them can receive the command.
        does.calls.iter().find_map(|(site, (to, values))| {
            let function = (*to)?;
            let others = &none.calls.get(site).filter(|c| c.0 == Some(function))?.1;
            if values == others || path.iter().any(|p| p.function == function) {
                return None;
            }
            let known = |values: &[Option<u64>]| -> Vec<(usize, u64)> {
                values.iter().enumerate().filter_map(|(i, v)| Some((i, (*v)?))).filter(|v| [COMMAND, command, NO_COMMAND].contains(&v.1)).collect()
            };
            let (values, others) = (known(values), known(others));
            let none = self.effects(&self.with(function, &others)?);
            let does = self.effects(&self.with(function, &values)?);
            let next = Partial { function, values, reason: String::new() };
            self.reaction(command, path.iter().cloned().chain([next]).collect(), &none, &does)
        })
    }

    /// A function when some of its parameters are known.
    fn with(&self, addr: u64, values: &[(usize, u64)]) -> Option<Body> {
        let signature = self.cx.signatures.get(&addr)?;
        guarded(|| analyse(&self.cx.program.functions[&addr], &self.cx, Some(signature), signature.returns, values).0)
    }

    /// The same function when one more parameter is known.
    fn given(&self, body: &Body, index: usize, value: u64) -> Option<Body> {
        let v = (*body.param_vars.get(index)?)?;
        let mut body = body.clone();
        guarded(move || {
            body.func.set(v, value);
            super::optimize::optimize(&mut body.func, &self.cx.program.image);
            body
        })
    }

    fn effects(&self, body: &Body) -> Effects {
        let mut out = Effects::default();
        let program = self.cx.program;
        for s in body.func.blocks.iter().flat_map(|b| &b.stmts) {
            if let Stmt::Store { .. } = s {
                out.places.extend(s.origins().addresses());
            }
        }
        body.func.for_each_expr(&mut |e| {
            e.visit(&mut |e| {
                let Expr::Call(c) = e else { return };
                let to = match c.callee {
                    Callee::Address(a) => Some(program.behind(a).unwrap_or(a)).filter(|a| self.cx.signatures.contains_key(a)),
                    _ => None,
                };
                out.places.insert(c.site);
                out.calls.insert(c.site, (to, arguments(c)));
            })
        });
        out
    }
}
