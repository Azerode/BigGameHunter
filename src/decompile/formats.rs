//! Texts with places for values, such as `"{} costs {}"`. The function that
//! writes them receives a table on the stack: the address of each value, then
//! the function that writes it. In C, the values follow the text.

use super::ir::*;
use crate::image::Told;
use std::collections::{BTreeMap, BTreeSet};

/// Blocks to look at before the one of the call.
const MOST_BLOCKS: usize = 8;

/// Where the code sets a part of a table, and what it puts there.
type Part = ((BlockId, usize), Expr);

/// Gives the values themselves to the calls that receive such a text.
pub fn fill(func: &mut Func, told: &Told) {
    if told.written.is_empty() {
        return;
    }
    let preds = func.predecessors();
    let mut gone: BTreeSet<(BlockId, usize)> = BTreeSet::new();
    let mut filled: BTreeMap<u64, (usize, Vec<Expr>)> = BTreeMap::new();
    for (b, block) in func.blocks.iter().enumerate() {
        let after = block.stmts.len();
        let inside = block.stmts.iter().enumerate().flat_map(|(i, s)| s.exprs().into_iter().map(move |e| (i, e)));
        for (i, e) in inside.chain(block.term.exprs().into_iter().map(|e| (after, e))) {
            e.visit(&mut |e| {
                let Expr::Call(c) = e else { return };
                let Some((text, rest)) = values(c, told) else { return };
                let found = match rest {
                    Rest::Nothing => Some(Vec::new()),
                    Rest::Table(at, count) => table(func, &preds, (b, i), at, count),
                };
                let Some(found) = found else { return };
                gone.extend(found.iter().map(|p| p.0));
                // Of each pair, the function only says how to write the value.
                filled.insert(c.site, (text, found.into_iter().step_by(2).map(|p| p.1).collect()));
            });
        }
    }
    for (b, block) in func.blocks.iter_mut().enumerate() {
        let mut i = 0;
        block.stmts.retain(|_| {
            i += 1;
            !gone.contains(&(b, i - 1))
        });
    }
    func.for_each_expr_mut(&mut |e| {
        e.visit_mut(&mut |e| {
            let Expr::Call(c) = e else { return };
            let Some((text, values)) = filled.remove(&c.site) else { return };
            c.args.splice(text + 1..text + 2, values);
            c.types.truncate(text + 1);
            c.guessed_from = c.args.len();
        })
    });
}

enum Rest {
    Nothing,
    /// The place of the table on the stack, and the number of values.
    Table(i64, i64),
}

/// The argument of a call that is such a text, and what comes with it.
fn values(c: &Call, told: &Told) -> Option<(usize, Rest)> {
    c.args.iter().zip(c.args.get(1..)?).enumerate().find_map(|(i, (text, next))| {
        let (Expr::Addr(a) | Expr::Const(a, _)) = text else { return None };
        if let Some(format) = told.written.get(a) {
            let Expr::Stack(at) = next else { return None };
            return Some((i, Rest::Table(*at, places(format)?)));
        }
        // A text without any place comes with twice its length, and one more.
        let length = told.lengths.get(a).filter(|_| !told.written.is_empty())?;
        next.is_const(2 * length + 1).then_some((i, Rest::Nothing))
    })
}

/// How many values a text has places for. A place can have the number of its
/// value.
fn places(format: &str) -> Option<i64> {
    let plain = format.replace("{{", "").replace("}}", "");
    let mut next = 0;
    let mut most = 0;
    for part in plain.split('{').skip(1) {
        let (inside, _) = part.split_once('}')?;
        // A width or a precision can also be a value.
        if inside.contains('$') {
            return None;
        }
        let number = inside.split(':').next()?;
        let n = if number.is_empty() { next } else { number.parse().ok()? };
        next = n + 1;
        most = most.max(next);
    }
    Some(most)
}

/// What the table at a place of the stack has when the code reaches a statement.
fn table(func: &Func, preds: &[Vec<BlockId>], (mut b, mut i): (BlockId, usize), at: i64, count: i64) -> Option<Vec<Part>> {
    let word = i64::from(func.word);
    let end = at + 2 * word * count;
    let inside = |e: &Expr| e.any(&mut |e| matches!(e, Expr::Stack(k) if (at..end).contains(k)));
    let mut found: BTreeMap<i64, Part> = BTreeMap::new();
    for _ in 0..MOST_BLOCKS {
        for (n, s) in func.blocks[b].stmts[..i].iter().enumerate().rev() {
            match s {
                Stmt::Store { addr: Expr::Stack(k), size, value, .. } if *k < end && k + i64::from(*size) > at => {
                    if *size != func.word || (k - at) % word != 0 || value.reads_memory() || value.has_call() {
                        return None;
                    }
                    found.entry(*k).or_insert(((b, n), value.clone()));
                }
                s if s.exprs().into_iter().any(inside) => return None,
                _ => {}
            }
            if found.len() as i64 == 2 * count {
                return Some(found.into_values().collect());
            }
        }
        // Only when there is one way to come here.
        let [before] = preds[b][..] else { return None };
        (b, i) = (before, func.blocks[before].stmts.len());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::places;

    #[test]
    fn values_of_a_text() {
        assert_eq!(places("{} costs {:.2}, {{no}}"), Some(2));
        assert_eq!(places("{}{}{0:#}"), Some(2));
        assert_eq!(places("{1}"), Some(2));
        assert_eq!(places("{:1$}"), None);
    }
}
