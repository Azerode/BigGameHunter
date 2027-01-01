//! Arguments of the calls whose function is not known. A compiler does not write
//! a register for nothing: when a value is put in the register of an argument and
//! no instruction reads it, the next call receives it.

use super::ir::*;
use std::collections::{BTreeMap, BTreeSet};

/// What happens to the registers of arguments, in order.
#[derive(Debug, Clone, Copy)]
pub enum Event {
    Read(usize),
    Write(usize),
    /// A call leaves something unknown there.
    Lose(usize),
    /// A call through a pointer, by its number.
    Call(usize),
}

/// What a register holds. Where two ways meet, the last of both in this order
/// counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Holds {
    /// A value that some instruction reads.
    Used,
    /// What it had when the function started.
    Start,
    /// A value that no instruction reads.
    Waiting,
    Lost,
}

/// What one instruction does to the registers, from its statements.
pub fn events(stmts: &[Stmt], registers: &[usize], out: &mut Vec<Event>) {
    let writes = |r: usize| stmts.iter().any(|s| matches!(s, Stmt::Assign(v, ..) if *v == r));
    let reads = |r: usize| stmts.iter().any(|s| s.exprs().into_iter().any(|e| e.any(&mut |e| *e == Expr::Var(r))));
    for &r in registers {
        // The flags come from the value that the instruction has just written.
        if writes(r) {
            out.push(Event::Write(r));
        } else if reads(r) {
            out.push(Event::Read(r));
        }
    }
}

/// What the registers hold at each call through a pointer.
pub fn at_calls(blocks: &[Block], events: &[Vec<Event>], registers: &[usize]) -> BTreeMap<usize, Vec<Holds>> {
    let mut calls = BTreeMap::new();
    if !events.iter().flatten().any(|e| matches!(e, Event::Call(_))) {
        return calls;
    }
    let read = read_later(blocks, events);
    let mut starts: Vec<Option<Vec<Holds>>> = vec![None; blocks.len()];
    starts[0] = Some(vec![Holds::Start; registers.len()]);
    let mut queue = vec![0];
    while let Some(b) = queue.pop() {
        let Some(mut now) = starts[b].clone() else { continue };
        for (i, e) in events.get(b).into_iter().flatten().enumerate() {
            let (r, holds) = match e {
                Event::Read(_) => continue,
                Event::Write(r) => (r, if read.contains(&(b, i)) { Holds::Used } else { Holds::Waiting }),
                Event::Lose(r) => (r, Holds::Lost),
                Event::Call(call) => {
                    calls.insert(*call, now.clone());
                    continue;
                }
            };
            registers.iter().position(|x| x == r).into_iter().for_each(|i| now[i] = holds);
        }
        for t in blocks[b].term.targets().into_iter().filter(|t| *t < blocks.len()) {
            let merged = match &starts[t] {
                Some(old) => old.iter().zip(&now).map(|(a, b)| *a.max(b)).collect(),
                None => now.clone(),
            };
            if starts[t].as_ref() != Some(&merged) {
                starts[t] = Some(merged);
                queue.push(t);
            }
        }
    }
    calls
}

/// The writes, by block and number, whose value an instruction reads later.
fn read_later(blocks: &[Block], events: &[Vec<Event>]) -> BTreeSet<(usize, usize)> {
    let mut before: Vec<Vec<usize>> = vec![Vec::new(); blocks.len()];
    for (b, block) in blocks.iter().enumerate() {
        block.term.targets().into_iter().filter(|t| *t < blocks.len()).for_each(|t| before[t].push(b));
    }
    let mut out = BTreeSet::new();
    // One bit for each register that is read from the start of a block.
    let mut wanted = vec![0_u128; blocks.len()];
    let mut queue: Vec<usize> = (0..blocks.len()).collect();
    while let Some(b) = queue.pop() {
        let mut now = blocks[b].term.targets().into_iter().filter(|t| *t < blocks.len()).fold(0, |all, t| all | wanted[t]);
        for (i, e) in events.get(b).map_or(&[][..], |e| e).iter().enumerate().rev() {
            match e {
                Event::Read(r) => now |= 1 << r,
                Event::Write(r) | Event::Lose(r) => {
                    if matches!(e, Event::Write(_)) && now & 1 << r != 0 {
                        out.insert((b, i));
                    }
                    now &= !(1 << r);
                }
                Event::Call(_) => {}
            }
        }
        if now != wanted[b] {
            wanted[b] = now;
            queue.extend(&before[b]);
        }
    }
    out
}
