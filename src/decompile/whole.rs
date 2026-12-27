//! Comparisons of 16 bytes at once, which compilers write byte by byte: a mask
//! for each byte, then one bit of each mask.

use super::ir::*;
use std::collections::BTreeMap;

const BYTES: usize = 16;

/// What is known about the variables.
struct Known {
    /// The values that do not depend on the memory.
    values: BTreeMap<VarId, Expr>,
    sizes: Vec<u8>,
    /// The bytes that can have something: the others are zero.
    filled: Vec<u8>,
}

/// Turns them into comparisons of whole values. Returns whether there was one.
pub fn compare(func: &mut Func) -> bool {
    let all_bits = |e: &Expr| matches!(e, Expr::Bin(Bin::Eq | Bin::Ne, _, _, c) if c.is_const((1 << BYTES) - 1));
    let mut some = false;
    func.for_each_expr(&mut |e| some |= e.any(&mut |e| all_bits(e)));
    if !some {
        return false;
    }
    let sizes: Vec<u8> = func.vars.iter().map(|v| v.size).collect();
    let mut known = Known { values: BTreeMap::new(), filled: sizes.clone(), sizes };
    for s in func.blocks.iter().flat_map(|b| &b.stmts) {
        let Stmt::Assign(v, e, _) = s else { continue };
        if let Expr::Cast(Cast::Zext, from, ..) = e {
            known.filled[*v] = *from;
        }
        if !e.reads_memory() && !e.has_call() {
            known.values.insert(*v, e.clone());
        }
    }
    let mut changed = false;
    func.for_each_expr_mut(&mut |e| {
        e.visit_mut(&mut |e| {
            if !all_bits(e) {
                return;
            }
            let Expr::Bin(op, _, bits, _) = e else { return };
            let Some(whole) = all_bytes(bits, &known) else { return };
            *e = if *op == Bin::Eq { whole } else { super::simplify::not(&whole) };
            changed = true;
        })
    });
    changed
}

fn value<'a>(mut e: &'a Expr, known: &'a Known) -> &'a Expr {
    while let Expr::Var(v) = e {
        let Some(inner) = known.values.get(v) else { break };
        e = inner;
    }
    e
}

/// The comparisons that must all hold, when the expression has one bit for each
/// byte.
fn all_bytes(bits: &Expr, known: &Known) -> Option<Expr> {
    let mut found: [Option<&Expr>; BYTES] = [None; BYTES];
    let mut queue = vec![(bits, 0)];
    while let Some((e, shift)) = queue.pop() {
        match value(e, known) {
            Expr::Bin(Bin::Or, _, a, b) => queue.extend([(&**a, shift), (&**b, shift)]),
            Expr::Bin(Bin::Shl, _, x, by) => queue.push((x, shift + by.as_const().filter(|n| *n < BYTES as u64)? as usize)),
            // A small shift can be written this way.
            Expr::Bin(Bin::Mul, _, x, by) => {
                let by = by.as_const().filter(|n| n.is_power_of_two() && *n < 1 << BYTES)?;
                queue.push((x, shift + by.trailing_zeros() as usize));
            }
            Expr::Cast(Cast::Zext, 1, _, c) => _ = found.get_mut(shift)?.replace(c),
            _ => return None,
        }
    }
    let mut pairs = Vec::new();
    for c in found {
        pairs.extend(truth(c?, known, DEEPEST)?);
    }
    join(pairs, &known.sizes)
}

/// How deep to look into a mask.
const DEEPEST: usize = 24;

/// A byte: a constant, or one of the bytes of a value.
#[derive(Clone, PartialEq)]
enum Byte {
    Constant(u8),
    Of(Expr, usize),
}

/// The bytes that must be equal for a condition to hold.
fn truth(c: &Expr, known: &Known, depth: usize) -> Option<Vec<[Byte; 2]>> {
    match value(c, known) {
        Expr::Bin(Bin::Eq, 1, a, b) => Some(vec![[byte(a, 0, known), byte(b, 0, known)]]),
        Expr::Bin(Bin::SLt, 1, mask, zero) if zero.is_const(0) => match mask_byte(mask, 0, known, depth)? {
            Mask::Set(pairs) => Some(pairs),
            Mask::Clear => None,
        },
        _ => None,
    }
}

/// A byte of a mask, which has all its bits when the comparisons hold, and none
/// otherwise.
enum Mask {
    Clear,
    Set(Vec<[Byte; 2]>),
}

/// The byte number `n` of a mask.
fn mask_byte(e: &Expr, n: usize, known: &Known, depth: usize) -> Option<Mask> {
    let depth = depth.checked_sub(1)?;
    let inside = |e: &Expr, n: usize| mask_byte(e, n, known, depth);
    match value(e, known) {
        Expr::Const(c, _) => match (c >> (8 * n.min(7)) & 0xff, n) {
            (0, 0..8) => Some(Mask::Clear),
            (0xff, 0..8) => Some(Mask::Set(Vec::new())),
            _ => None,
        },
        Expr::Un(Un::Neg, 1, bit) => match value(bit, known) {
            Expr::Cast(Cast::Zext, 1, _, c) => truth(c, known, depth),
            c => truth(c, known, depth),
        }
        .map(Mask::Set),
        Expr::Cast(Cast::Trunc, ..) if n > 0 => None,
        Expr::Cast(Cast::Trunc, _, _, x) => inside(x, n),
        Expr::Cast(Cast::Zext, from, _, x) => if n < usize::from(*from) { inside(x, n) } else { Some(Mask::Clear) },
        Expr::Bin(Bin::Shr, _, x, by) => inside(x, n + bytes(by)?),
        Expr::Bin(Bin::Shl, _, x, by) => n.checked_sub(bytes(by)?).map_or(Some(Mask::Clear), |n| inside(x, n)),
        Expr::Bin(op @ (Bin::And | Bin::Or), _, a, b) => match (op, inside(a, n)?, inside(b, n)?) {
            (Bin::Or, Mask::Clear, m) | (Bin::Or, m, Mask::Clear) => Some(m),
            (Bin::And, Mask::Set(mut a), Mask::Set(b)) => {
                a.extend(b);
                Some(Mask::Set(a))
            }
            (Bin::And, ..) => Some(Mask::Clear),
            _ => None,
        },
        _ => None,
    }
}

/// How many bytes a shift moves a value.
fn bytes(by: &Expr) -> Option<usize> {
    by.as_const().filter(|n| n % 8 == 0 && *n < 64).map(|n| n as usize / 8)
}

/// The byte number `n` of a value.
fn byte(e: &Expr, n: usize, known: &Known) -> Byte {
    match value(e, known) {
        Expr::Const(c, _) if n < 8 => Byte::Constant((c >> (8 * n)) as u8),
        Expr::Cast(Cast::Trunc, _, 1, x) if n == 0 => byte(x, 0, known),
        Expr::Cast(Cast::Zext, from, _, x) => if n < usize::from(*from) { byte(x, n, known) } else { Byte::Constant(0) },
        Expr::Bin(Bin::Shr, _, x, by) if bytes(by).is_some() => byte(x, n + bytes(by).unwrap_or(0), known),
        Expr::Var(v) if n >= usize::from(known.filled[*v]) => Byte::Constant(0),
        _ => Byte::Of(e.clone(), n),
    }
}

/// Compares the values that have these bytes. `sizes` are those of the variables.
fn join(pairs: Vec<[Byte; 2]>, sizes: &[u8]) -> Option<Expr> {
    /// A value with the one it is compared with, or the bytes of a constant.
    struct Whole {
        value: Expr,
        other: Option<Expr>,
        bytes: [Option<u8>; 8],
    }
    let mut found: Vec<Whole> = Vec::new();
    for pair in pairs {
        let (value, n, other, constant) = match pair {
            [Byte::Of(a, n), Byte::Constant(c)] | [Byte::Constant(c), Byte::Of(a, n)] => (a, n, None, c),
            [Byte::Constant(a), Byte::Constant(b)] if a == b => continue,
            [Byte::Of(a, n), Byte::Of(b, m)] if n == m => (a, n, Some(b), 0),
            _ => return None,
        };
        let same = |w: &&mut Whole| w.value == value && w.other == other || w.other.as_ref() == Some(&value) && other.as_ref() == Some(&w.value);
        let place = match found.iter_mut().find(same) {
            Some(w) => &mut w.bytes,
            None => {
                found.push(Whole { value, other, bytes: [None; 8] });
                &mut found.last_mut()?.bytes
            }
        };
        if place.get_mut(n)?.replace(constant).is_some_and(|old| old != constant) {
            return None;
        }
    }
    let each = found.into_iter().map(|w| {
        let count = w.bytes.iter().take_while(|b| b.is_some()).count();
        let whole = matches!(count, 1 | 2 | 4 | 8) && w.bytes[count..].iter().all(Option::is_none);
        let size = count as u8;
        let part = |e: Expr| {
            let own = match &e {
                Expr::Var(v) => sizes[*v],
                Expr::Load { size, .. } => *size,
                _ => 8,
            };
            Expr::cast(Cast::Trunc, own, size, e)
        };
        let constant = w.bytes.iter().rev().fold(0, |c, b| c << 8 | u64::from(b.unwrap_or(0)));
        let other = w.other.map_or(Expr::int(constant, size), part);
        whole.then(|| Expr::bin(Bin::Eq, size, part(w.value), other))
    });
    each.collect::<Option<Vec<Expr>>>()?.into_iter().reduce(|a, b| Expr::bin(Bin::LogAnd, 1, a, b))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A comparison of 16 bytes in two variables of 8, as a compiler writes it.
    fn written(func: &mut Func, values: [VarId; 2], text: &[u8; BYTES]) -> Expr {
        let mut bits: Option<Expr> = None;
        for (n, c) in text.iter().enumerate() {
            let moved = Expr::bin(Bin::Shr, 8, Expr::Var(values[n / 8]), Expr::int(8 * (n as u64 % 8), 1));
            let equal = Expr::bin(Bin::Eq, 1, Expr::cast(Cast::Trunc, 8, 1, moved), Expr::int((*c).into(), 1));
            let mask = func.new_var(1, Origin::Temp);
            func.blocks[0].stmts.push(Stmt::Assign(mask, Expr::un(Un::Neg, 1, Expr::cast(Cast::Zext, 1, 1, equal)), Origins::default()));
            let bit = Expr::cast(Cast::Zext, 1, 4, Expr::bin(Bin::SLt, 1, Expr::Var(mask), Expr::int(0, 1)));
            // Small shifts are also written as products.
            let bit = if n < 5 { Expr::bin(Bin::Mul, 4, bit, Expr::int(1 << n, 4)) } else { Expr::bin(Bin::Shl, 4, bit, Expr::int(n as u64, 1)) };
            bits = Some(bits.map_or(bit.clone(), |b| Expr::bin(Bin::Or, 4, b, bit)));
        }
        Expr::bin(Bin::Eq, 4, bits.unwrap(), Expr::int(0xffff, 4))
    }

    /// The condition of a function, once compared.
    fn whole(text: &[u8; BYTES], change: &dyn Fn(&mut Func)) -> Option<Expr> {
        let mut func = Func::new(0x1000, 8);
        func.blocks.push(Block { addr: 0x1000, phis: Vec::new(), stmts: Vec::new(), term: Term::Stop, from: Origins::default() });
        let values = [func.new_var(8, Origin::Temp), func.new_var(8, Origin::Temp)];
        let condition = written(&mut func, values, text);
        func.blocks[0].term = Term::Return(vec![condition]);
        change(&mut func);
        let changed = compare(&mut func);
        let Term::Return(values) = &func.blocks[0].term else { return None };
        changed.then(|| values[0].clone())
    }

    #[test]
    fn sixteen_bytes_are_two_values() {
        let text = b"black and white.";
        let part = |v: VarId, bytes: &[u8]| Expr::bin(Bin::Eq, 8, Expr::Var(v), Expr::int(u64::from_le_bytes(bytes.try_into().unwrap()), 8));
        let found = whole(text, &|_| {}).unwrap();
        let first = Func::new(0, 8).new_var(8, Origin::Temp);
        assert_eq!(found, Expr::bin(Bin::LogAnd, 1, part(first, &text[..8]), part(first + 1, &text[8..])));
    }

    #[test]
    fn other_masks_stay() {
        // One of the bytes does not count.
        let forgets = |func: &mut Func| {
            let Some(Stmt::Assign(_, e, _)) = func.blocks[0].stmts.last_mut() else { return };
            *e = Expr::int(1, 1);
        };
        assert_eq!(whole(b"black and white.", &forgets), None);
    }
}
