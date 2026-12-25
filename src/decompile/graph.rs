//! Control flow graph helpers.

use super::ir::*;

/// Blocks in reverse postorder from the entry.
pub fn reverse_postorder(func: &Func) -> Vec<BlockId> {
    let mut seen = vec![false; func.blocks.len()];
    let mut order = Vec::new();
    let mut stack = vec![(0, func.blocks[0].term.targets(), 0)];
    seen[0] = true;
    while let Some((b, targets, next)) = stack.last_mut() {
        // Visiting the last target first keeps the source order of branches.
        if *next < targets.len() {
            let t = targets[targets.len() - 1 - *next];
            *next += 1;
            if !seen[t] {
                seen[t] = true;
                stack.push((t, func.blocks[t].term.targets(), 0));
            }
        } else {
            order.push(*b);
            stack.pop();
        }
    }
    order.reverse();
    order
}

pub struct Dominators {
    pub order: Vec<BlockId>,
    /// Position of each block in `order`.
    pub position: Vec<usize>,
    /// Immediate dominator. The entry is its own dominator.
    pub idom: Vec<BlockId>,
    pub children: Vec<Vec<BlockId>>,
    /// Entry and exit times of a walk over the tree, for quick queries.
    times: Vec<(usize, usize)>,
}

impl Dominators {
    /// All blocks must be reachable, see `remove_unreachable`.
    pub fn new(func: &Func) -> Dominators {
        let order = reverse_postorder(func);
        let count = func.blocks.len();
        let mut position = vec![usize::MAX; count];
        order.iter().enumerate().for_each(|(i, &b)| position[b] = i);
        let preds = func.predecessors();
        let mut idom = vec![usize::MAX; count];
        idom[0] = 0;
        let mut changed = true;
        while changed {
            changed = false;
            for &b in order.iter().skip(1) {
                let mut new = usize::MAX;
                for &p in &preds[b] {
                    if idom[p] == usize::MAX {
                        continue;
                    }
                    if new == usize::MAX {
                        new = p;
                        continue;
                    }
                    let (mut x, mut y) = (p, new);
                    while x != y {
                        while position[x] > position[y] {
                            x = idom[x];
                        }
                        while position[y] > position[x] {
                            y = idom[y];
                        }
                    }
                    new = x;
                }
                if idom[b] != new {
                    idom[b] = new;
                    changed = true;
                }
            }
        }
        let mut children = vec![Vec::new(); count];
        for &b in order.iter().skip(1) {
            children[idom[b]].push(b);
        }
        let mut times = vec![(0, 0); count];
        let mut clock = 0;
        let mut stack = vec![(0, 0)];
        while let Some((b, next)) = stack.pop() {
            if next == 0 {
                times[b].0 = clock;
                clock += 1;
            }
            match children[b].get(next) {
                Some(&c) => {
                    stack.push((b, next + 1));
                    stack.push((c, 0));
                }
                None => times[b].1 = clock,
            }
        }
        Dominators { order, position, idom, children, times }
    }

    pub fn dominates(&self, a: BlockId, b: BlockId) -> bool {
        self.times[a].0 <= self.times[b].0 && self.times[b].1 <= self.times[a].1
    }
}

/// Removes blocks that cannot be reached, and renumbers the others.
pub fn remove_unreachable(func: &mut Func) {
    let mut order = reverse_postorder(func);
    order.sort_unstable();
    if order.len() == func.blocks.len() {
        return;
    }
    let mut number = vec![usize::MAX; func.blocks.len()];
    order.iter().enumerate().for_each(|(i, &b)| number[b] = i);
    let mut index = 0;
    func.blocks.retain(|_| {
        index += 1;
        number[index - 1] != usize::MAX
    });
    for b in &mut func.blocks {
        for t in b.term.targets_mut() {
            *t = number[*t];
        }
        for p in &mut b.phis {
            p.args.retain(|a| number[a.0] != usize::MAX);
            p.args.iter_mut().for_each(|a| a.0 = number[a.0]);
        }
    }
}

/// Live variables at the start of each block. Phi arguments count as read at
/// the end of the predecessor, and phi results as defined before the block.
pub fn live_in(func: &Func) -> Vec<Bits> {
    let count = func.vars.len();
    let mut live: Vec<Bits> = vec![Bits::new(count); func.blocks.len()];
    let mut order = reverse_postorder(func);
    order.reverse();
    let mut changed = true;
    while changed {
        changed = false;
        for &b in &order {
            let mut now = live_out(func, b, &live);
            for s in func.blocks[b].stmts.iter().rev() {
                step_back(s, &mut now);
            }
            if now != live[b] {
                live[b] = now;
                changed = true;
            }
        }
    }
    live
}

/// Live variables after the last statement of a block, before its end.
pub fn live_out(func: &Func, b: BlockId, live_in: &[Bits]) -> Bits {
    let mut now = Bits::new(func.vars.len());
    for t in func.blocks[b].term.targets() {
        now.add_all(&live_in[t]);
        for p in &func.blocks[t].phis {
            now.set(p.var, false);
        }
    }
    for t in func.blocks[b].term.targets() {
        for p in &func.blocks[t].phis {
            for (from, e) in &p.args {
                if *from == b {
                    read(e, &mut now);
                }
            }
        }
    }
    func.blocks[b].term.exprs().into_iter().for_each(|e| read(e, &mut now));
    now
}

pub fn step_back(s: &Stmt, live: &mut Bits) {
    if let Stmt::Assign(v, _, _) = s {
        live.set(*v, false);
    }
    s.exprs().into_iter().for_each(|e| read(e, live));
}

fn read(e: &Expr, live: &mut Bits) {
    e.visit(&mut |e| {
        if let Expr::Var(v) = e {
            live.set(*v, true);
        }
    });
}

#[derive(Clone, PartialEq)]
pub struct Bits(Vec<u64>);

impl Bits {
    pub fn new(count: usize) -> Bits {
        Bits(vec![0; count.div_ceil(64)])
    }

    pub fn get(&self, i: usize) -> bool {
        self.0[i / 64] >> (i % 64) & 1 == 1
    }

    pub fn set(&mut self, i: usize, on: bool) {
        let bit = 1 << (i % 64);
        if on {
            self.0[i / 64] |= bit;
        } else {
            self.0[i / 64] &= !bit;
        }
    }

    pub fn add_all(&mut self, other: &Bits) {
        self.0.iter_mut().zip(&other.0).for_each(|(a, b)| *a |= b);
    }

    pub fn ones(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().enumerate().flat_map(|(i, &w)| {
            let mut w = w;
            std::iter::from_fn(move || {
                if w == 0 {
                    return None;
                }
                let bit = w.trailing_zeros() as usize;
                w &= w - 1;
                Some(i * 64 + bit)
            })
        })
    }
}
