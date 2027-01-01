//! Copies small pieces of code that several places jump to, when this avoids
//! a `goto`. Runs after SSA form is gone, so a copy needs no other change.

use super::graph::{remove_unreachable, Dominators};
use super::ir::*;
use super::structure::{choose_exits, gotos_with, outline};
use std::collections::{BTreeMap, BTreeSet};

/// Largest piece worth copying, in statements and branches.
const LARGEST_PIECE: usize = 10;
/// Functions above this size keep their jumps: each attempt takes time.
const LARGEST_FUNCTION: usize = 700;

/// The block and everything only reached through it, when that is small.
fn piece(func: &Func, dom: &Dominators, start: BlockId) -> Option<(Vec<BlockId>, usize)> {
    let mut blocks = vec![start];
    let mut size = 0;
    let mut i = 0;
    while i < blocks.len() {
        let block = &func.blocks[blocks[i]];
        size += block.stmts.len();
        size += match &block.term {
            Term::Branch(..) | Term::Return(_) => 1,
            Term::Switch(..) => return None,
            _ => 0,
        };
        // Lines that show machine code must appear once.
        if size > LARGEST_PIECE || block.stmts.iter().any(|s| matches!(s, Stmt::Asm(..))) {
            return None;
        }
        blocks.extend(&dom.children[blocks[i]]);
        i += 1;
    }
    Some((blocks, size))
}

/// Gives each predecessor of the piece its own copy.
fn copy_piece(func: &mut Func, blocks: &[BlockId], preds: &[BlockId]) {
    let start = blocks[0];
    for &p in &preds[1..] {
        let first = func.blocks.len();
        let new: BTreeMap<BlockId, BlockId> = blocks.iter().enumerate().map(|(i, &b)| (b, first + i)).collect();
        for b in blocks {
            let mut copy = func.blocks[*b].clone();
            for t in copy.term.targets_mut() {
                if let Some(&n) = new.get(t) {
                    *t = n;
                }
            }
            func.blocks.push(copy);
        }
        for t in func.blocks[p].term.targets_mut() {
            if *t == start {
                *t = new[&start];
            }
        }
    }
}

pub fn avoid_gotos(func: &mut Func) {
    remove_unreachable(func);
    if func.blocks.len() > LARGEST_FUNCTION {
        return;
    }
    // Attempts are made without the content of the statements.
    let mut plain = outline(func);
    let (exits, mut best) = choose_exits(&plain);
    let length = |f: &Func| f.blocks.iter().map(|b| b.stmts.len() + 1).sum::<usize>();
    let mut room = length(func) / 2 + 12;
    let mut attempts = 60_000 / (func.blocks.len() + 20);
    let mut refused: BTreeSet<(u64, usize)> = BTreeSet::new();
    'again: while best > 0 {
        let dom = Dominators::new(func);
        let preds = func.predecessors();
        let mut candidates: Vec<(usize, Vec<BlockId>, Vec<BlockId>)> = Vec::new();
        for b in 1..func.blocks.len() {
            let mut from = preds[b].clone();
            from.dedup();
            // A jump back to the start of a loop is not a shared piece.
            if from.len() < 2 || from.iter().any(|&p| dom.dominates(b, p)) {
                continue;
            }
            let Some((blocks, size)) = piece(func, &dom, b) else { continue };
            let cost = size * (from.len() - 1);
            if cost <= room && !refused.contains(&(func.blocks[b].addr, from.len())) {
                candidates.push((cost, blocks, from));
            }
        }
        candidates.sort_by_key(|c| (c.0, c.1[0]));
        for (cost, blocks, from) in candidates {
            if attempts == 0 {
                return;
            }
            attempts -= 1;
            let mut new = plain.clone();
            copy_piece(&mut new, &blocks, &from);
            remove_unreachable(&mut new);
            let gotos = gotos_with(&new, &exits);
            if gotos < best {
                best = gotos;
                room -= cost;
                plain = new;
                copy_piece(func, &blocks, &from);
                remove_unreachable(func);
                continue 'again;
            }
            refused.insert((func.blocks[blocks[0]].addr, from.len()));
        }
        return;
    }
}
