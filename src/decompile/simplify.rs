//! Algebraic simplification of expressions. Every rule keeps the exact value.

use super::ir::*;
use super::recent::known_value;
use super::stackargs::{after, join};
use super::x87::status_test;
use crate::ctype::CType;

/// Simplifies one node whose children are already simplified.
/// `size_of` gives the size of any expression.
fn step(e: &mut Expr, f: &Func) -> bool {
    let new = match e {
        Expr::Bin(op, size, ..) => {
            let (op, size) = (*op, *size);
            let on_status = if op.is_compare() && !op.is_float() { status_test(e) } else { None };
            match (on_status, &mut *e) {
                (None, Expr::Bin(_, _, a, b)) => binary(op, size, a, b, f),
                (found, _) => found,
            }
        }
        Expr::Un(op, size, a) => unary(*op, *size, a),
        Expr::Cast(kind, from, to, a) => cast(*kind, *from, *to, a, f),
        Expr::Cond(code, flags) => condition(*code, flags).or_else(|| status_test(e)),
        Expr::Select(c, a, b, size) => select(c, a, b, *size),
        Expr::Call(c) => known_value(c),
        _ => None,
    };
    match new {
        Some(n) => {
            *e = n;
            true
        }
        None => false,
    }
}

pub fn simplify(e: &mut Expr, f: &Func) -> bool {
    let mut changed = false;
    for c in e.children_mut() {
        changed |= simplify(c, f);
    }
    // A rewritten node can expose another rule on itself or its new children.
    for _ in 0..8 {
        if !step(e, f) {
            break;
        }
        changed = true;
        for c in e.children_mut() {
            simplify(c, f);
        }
    }
    changed
}

fn select(c: &Expr, a: &Expr, b: &Expr, size: u8) -> Option<Expr> {
    if a.same_value(b) {
        return Some(a.clone());
    }
    match c.as_const() {
        Some(0) => return Some(b.clone()),
        Some(_) => return Some(a.clone()),
        None => {}
    }
    // `x < 0 ? -x : x` and similar forms stay as they are: they read well.
    if a.is_const(1) && b.is_const(0) {
        return Some(Expr::cast(Cast::Zext, 1, size, c.clone()));
    }
    None
}

fn unary(op: Un, size: u8, a: &Expr) -> Option<Expr> {
    match (op, a) {
        (Un::LogNot, _) => negate(a),
        (Un::Neg, Expr::Const(v, _)) => Some(Expr::int(v.wrapping_neg(), size)),
        (Un::Not, Expr::Const(v, _)) => Some(Expr::int(!v, size)),
        (Un::Neg, Expr::Un(Un::Neg, _, x)) | (Un::Not, Expr::Un(Un::Not, _, x)) => Some((**x).clone()),
        (Un::Neg, Expr::Bin(Bin::Sub, _, x, y)) => Some(Expr::bin(Bin::Sub, size, (**y).clone(), (**x).clone())),
        (Un::FNeg, Expr::Float(v, s)) => Some(Expr::Float(-v, *s)),
        _ => None,
    }
}

/// The opposite of a condition, when it can be written without `!`.
pub fn negate(e: &Expr) -> Option<Expr> {
    let flip = |op, size: u8, a: &Expr, b: &Expr| Some(Expr::bin(op, size, a.clone(), b.clone()));
    match e {
        Expr::Const(v, _) => Some(Expr::int(u64::from(*v == 0), 1)),
        Expr::Un(Un::LogNot, _, x) if is_boolean(x) => Some((**x).clone()),
        Expr::Bin(op, size, a, b) => match op {
            Bin::Eq => flip(Bin::Ne, *size, a, b),
            Bin::Ne => flip(Bin::Eq, *size, a, b),
            Bin::ULt => flip(Bin::ULe, *size, b, a),
            Bin::ULe => flip(Bin::ULt, *size, b, a),
            Bin::SLt => flip(Bin::SLe, *size, b, a),
            Bin::SLe => flip(Bin::SLt, *size, b, a),
            Bin::FEq => flip(Bin::FNe, *size, a, b),
            Bin::FNe => flip(Bin::FEq, *size, a, b),
            Bin::LogAnd | Bin::LogOr => {
                let other = if *op == Bin::LogAnd { Bin::LogOr } else { Bin::LogAnd };
                Some(Expr::bin(other, 1, not(a), not(b)))
            }
            // Other floating point comparisons differ when a value is not a number.
            _ => None,
        },
        _ => None,
    }
}

pub fn not(e: &Expr) -> Expr {
    negate(e).unwrap_or_else(|| Expr::un(Un::LogNot, 1, e.clone()))
}

/// What a value says when it is only compared with zero, and whether all its
/// bits are set when it is true. Some languages do so for `true`.
pub fn truth(e: &Expr) -> Option<(Expr, bool)> {
    let logical = |op: Bin, a: &Expr, b: &Expr| {
        let ((a, x), (b, y)) = (truth(a)?, truth(b)?);
        (!b.has_call()).then(|| (Expr::bin(op, 1, a, b), x && y))
    };
    match e {
        e if is_boolean(e) => Some((e.clone(), false)),
        Expr::Call(c) if matches!(c.result, Some(CType::Truth(_))) => {
            Some((Expr::bin(Bin::Ne, c.size, e.clone(), Expr::int(0, c.size)), true))
        }
        Expr::Cast(kind @ (Cast::Zext | Cast::Sext | Cast::Trunc), _, _, x) => {
            let (x, all) = truth(x)?;
            Some((x, all && *kind != Cast::Zext))
        }
        Expr::Un(Un::Neg, _, x) => truth(x).map(|(x, all)| (x, !all)),
        Expr::Un(Un::Not, _, x) => truth(x).filter(|t| t.1).map(|t| (not(&t.0), true)),
        Expr::Bin(Bin::And, _, a, b) => logical(Bin::LogAnd, a, b),
        Expr::Bin(Bin::Or, _, a, b) => logical(Bin::LogOr, a, b),
        Expr::Select(c, a, b, size) => {
            let c = match &**c {
                Expr::Call(call) => Expr::bin(Bin::Ne, call.size, (**c).clone(), Expr::int(0, call.size)),
                c if is_boolean(c) => c.clone(),
                _ => return None,
            };
            let all = |v: u64| v == mask(*size);
            match (a.as_const(), b.as_const()) {
                (Some(0), Some(v)) if v == 1 || all(v) => Some((not(&c), all(v))),
                (Some(v), Some(0)) if v == 1 || all(v) => Some((c, all(v))),
                (None, Some(0)) if !a.has_call() => {
                    let (a, x) = truth(a)?;
                    Some((Expr::bin(Bin::LogAnd, 1, c, a), x))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// Comparisons with zero of something that is already true or false.
fn compare_truth(op: Bin, a: &Expr) -> Option<Expr> {
    if is_boolean(a) || matches!(a, Expr::Call(_)) {
        return None;
    }
    let (value, _) = truth(a)?;
    match op {
        Bin::Ne => Some(value),
        Bin::Eq => Some(not(&value)),
        _ => None,
    }
}

pub fn is_boolean(e: &Expr) -> bool {
    matches!(e, Expr::Bin(op, ..) if op.is_compare()) || matches!(e, Expr::Un(Un::LogNot, ..))
}

/// The result of an operation on two known values.
pub fn fold(op: Bin, size: u8, a: u64, b: u64) -> Option<u64> {
    let (sa, sb) = (sign_extend(a, size), sign_extend(b, size));
    let bits = u32::from(size) * 8;
    let shift = b as u32;
    Some(match op {
        Bin::Add => a.wrapping_add(b),
        Bin::Sub => a.wrapping_sub(b),
        Bin::Mul => a.wrapping_mul(b),
        Bin::UDiv => a.checked_div(b)?,
        Bin::URem => a.checked_rem(b)?,
        Bin::SDiv => sa.checked_div(sb)? as u64,
        Bin::SRem => sa.checked_rem(sb)? as u64,
        Bin::And => a & b,
        Bin::Or => a | b,
        Bin::Xor => a ^ b,
        Bin::Shl if shift < bits => a << shift,
        Bin::Shr if shift < bits => a >> shift,
        Bin::Sar if shift < bits => (sa >> shift) as u64,
        Bin::Eq => u64::from(a == b),
        Bin::Ne => u64::from(a != b),
        Bin::ULt => u64::from(a < b),
        Bin::ULe => u64::from(a <= b),
        Bin::SLt => u64::from(sa < sb),
        Bin::SLe => u64::from(sa <= sb),
        _ => return None,
    })
}

fn binary(op: Bin, size: u8, a: &Expr, b: &Expr, f: &Func) -> Option<Expr> {
    use Bin::*;
    if let (Expr::Const(x, _), Expr::Const(y, _)) = (a, b) {
        if let Some(v) = fold(op, size, *x, *y) {
            return Some(Expr::int(v, if op.is_compare() { 1 } else { size }));
        }
    }
    // Constants go to the right.
    if op.commutes() && a.as_const().is_some() && b.as_const().is_none() {
        return Some(Expr::bin(op, size, b.clone(), a.clone()));
    }
    let zero = b.is_const(0);
    // The upper half of joined lanes.
    if op == Shr && size == 8 && b.is_const(32) && matches!(a, Expr::Bin(Or | And | Xor | Shl, ..)) {
        if let Some(high) = lane(a, 32, 4, f) {
            return Some(Expr::cast(Cast::Zext, 4, 8, high));
        }
    }
    if op == Or && size == 8 {
        if let Some(whole) = rejoined(a, b, f).or_else(|| rejoined(b, a, f)) {
            return Some(whole);
        }
    }
    if matches!(op, And | Or) {
        if let Some(r) = masked(op, size, a, b) {
            return Some(r);
        }
    }
    match op {
        Add => {
            if zero {
                return Some(a.clone());
            }
            if let (Some(holds), Some(c)) = (as_mask(a), b.as_const()) {
                let less = Expr::int(c.wrapping_sub(1), size);
                return Some(Expr::Select(Box::new(holds.clone()), Box::new(less), Box::new(b.clone()), size));
            }
            if let Some(c) = b.as_const() {
                match a {
                    Expr::Stack(k) => return Some(Expr::Stack(k.wrapping_add(sign_extend(c, size)))),
                    Expr::Addr(k) if size == f.word => return Some(Expr::Addr(k.wrapping_add(c) & mask(size))),
                    // Stack arrays are addressed from the end of the frame.
                    Expr::Bin(Add, _, x, y) if matches!(**x, Expr::Stack(_)) => {
                        let base = Expr::bin(Add, size, (**x).clone(), b.clone());
                        return Some(Expr::bin(Add, size, base, (**y).clone()));
                    }
                    Expr::Bin(Add, _, x, y) if y.as_const().is_some() => {
                        let sum = Expr::int(y.as_const()?.wrapping_add(c), size);
                        return Some(Expr::bin(Add, size, (**x).clone(), sum));
                    }
                    Expr::Bin(Sub, _, x, y) if y.as_const().is_some() => {
                        let sum = Expr::int(c.wrapping_sub(y.as_const()?), size);
                        return Some(Expr::bin(Add, size, (**x).clone(), sum));
                    }
                    _ => {}
                }
                // Show `x - 4` instead of adding a huge number.
                let signed = sign_extend(c, size);
                if signed < 0 && signed != i64::MIN {
                    return Some(Expr::bin(Sub, size, a.clone(), Expr::int(signed.unsigned_abs(), size)));
                }
            }
            if let (Some(c), Some(moved)) = (b.as_const(), moved_base(a, f)) {
                return Some(moved(c));
            }
            // Position independent code adds the distance to the address of its table.
            if let (Expr::Addr(x), Expr::Addr(y), true) = (a, b, size == f.word) {
                return Some(Expr::Addr(x.wrapping_add(*y) & mask(size)));
            }
            // Keep base addresses on the left: `base + index`.
            if matches!(b, Expr::Stack(_) | Expr::Addr(_)) && !matches!(a, Expr::Stack(_) | Expr::Addr(_)) {
                return Some(Expr::bin(Add, size, b.clone(), a.clone()));
            }
            // Move constants outwards: (x + 4) + y is (x + y) + 4.
            for (x, y) in [(a, b), (b, a)] {
                if let Expr::Bin(inner @ (Add | Sub), _, p, q) = x {
                    if q.as_const().is_some() {
                        // Stack + (x + 4) is (Stack + 4) + x.
                        if matches!(y, Expr::Stack(_)) || f.word == 4 && matches!(y, Expr::Addr(_)) {
                            let base = Expr::bin(*inner, size, y.clone(), (**q).clone());
                            return Some(Expr::bin(Add, size, base, (**p).clone()));
                        }
                        let sum = Expr::bin(Add, size, (**p).clone(), y.clone());
                        return Some(Expr::bin(*inner, size, sum, (**q).clone()));
                    }
                }
            }
            // x + x*n is x*(n+1), which compilers write with `lea`.
            let (x, m) = as_product(a, size);
            let (y, n) = as_product(b, size);
            if x == y && !matches!(x, Expr::Const(..) | Expr::Stack(_)) {
                let factor = Expr::int(m.wrapping_add(n), size);
                return Some(Expr::bin(Mul, size, x.clone(), factor));
            }
        }
        Sub => {
            if zero {
                return Some(a.clone());
            }
            if a.same_value(b) {
                return Some(Expr::int(0, size));
            }
            if a.is_const(0) {
                return Some(Expr::un(Un::Neg, size, b.clone()));
            }
            if let (Expr::Stack(x), Expr::Stack(y)) = (a, b) {
                return Some(Expr::int(x.wrapping_sub(*y) as u64, size));
            }
            if let (Some(c), Some(moved)) = (b.as_const(), moved_base(a, f)) {
                return Some(moved(c.wrapping_neg()));
            }
            if let Some(c) = b.as_const() {
                match a {
                    Expr::Stack(k) => return Some(Expr::Stack(k.wrapping_sub(c as i64))),
                    Expr::Bin(Add, _, x, y) if matches!(**x, Expr::Stack(_)) => {
                        let base = Expr::bin(Sub, size, (**x).clone(), b.clone());
                        return Some(Expr::bin(Add, size, base, (**y).clone()));
                    }
                    Expr::Bin(Add | Sub, ..) => {
                        if let Expr::Bin(inner, _, x, y) = a {
                            if let Some(k) = y.as_const() {
                                let k = if *inner == Add { k } else { k.wrapping_neg() };
                                let sum = Expr::int(k.wrapping_sub(c), size);
                                return Some(Expr::bin(Add, size, (**x).clone(), sum));
                            }
                        }
                    }
                    _ => {}
                }
                let signed = sign_extend(c, size);
                if signed < 0 && signed != i64::MIN {
                    return Some(Expr::bin(Add, size, a.clone(), Expr::int(signed.unsigned_abs(), size)));
                }
            }
            // x*n - x is x*(n-1). The factor must stay above one.
            let (x, m) = as_product(a, size);
            let (y, n) = as_product(b, size);
            if x == y && m > n && !matches!(x, Expr::Const(..)) {
                return Some(Expr::bin(Mul, size, x.clone(), Expr::int(m - n, size)));
            }
            if let Some(r) = remainder(a, b, size).or_else(|| power_remainder(a, b, size)) {
                return Some(r);
            }
            if let Some(q) = signed_quotient(a, b, size) {
                return Some(q);
            }
        }
        Mul => {
            if b.is_const(1) {
                return Some(a.clone());
            }
            if zero && !a.has_call() {
                return Some(Expr::int(0, size));
            }
            if let (Expr::Bin(Mul, _, x, y), Some(c)) = (a, b.as_const()) {
                if let Some(k) = y.as_const() {
                    return Some(Expr::bin(Mul, size, (**x).clone(), Expr::int(k.wrapping_mul(c), size)));
                }
            }
            // Distribute scales over index offsets: (i + 1) * 4 is i*4 + 4.
            if size == f.word {
                if let (Expr::Bin(inner @ (Add | Sub), _, x, y), Some(c)) = (a, b.as_const()) {
                    if let Some(k) = y.as_const() {
                        let product = Expr::bin(Mul, size, (**x).clone(), b.clone());
                        return Some(Expr::bin(*inner, size, product, Expr::int(k.wrapping_mul(c), size)));
                    }
                }
            }
        }
        Shl => {
            if zero {
                return Some(a.clone());
            }
            // Small left shifts of a computed value are multiplications.
            if let Some(c) = b.as_const() {
                if size == f.word && c <= 4 || matches!(a, Expr::Bin(Mul | Add | Sub, ..)) && c <= 6 {
                    return Some(Expr::bin(Mul, size, a.clone(), Expr::int(1 << c, size)));
                }
            }
        }
        Shr | Sar | Rol | Ror if zero => return Some(a.clone()),
        Shr => {
            if let (Expr::Bin(UDiv, _, x, d), Some(n)) = (a, b.as_const()) {
                let d = u128::from(d.as_const()?) << n.min(64);
                if d <= u128::from(mask(size)) {
                    return Some(Expr::bin(UDiv, size, (**x).clone(), Expr::int(d as u64, size)));
                }
            }
            let whole = Expr::bin(Shr, size, a.clone(), b.clone());
            if let Some(q) = unsigned_quotient(&whole, size) {
                return Some(q);
            }
        }
        Sar => {
            if let Some(q) = divide_by_power(a, b, size) {
                return Some(q);
            }
        }
        And => {
            if zero && !a.has_call() {
                return Some(Expr::int(0, size));
            }
            if a.same_value(b) || b.is_const(mask(size)) {
                return Some(a.clone());
            }
            if let (Expr::Bin(And, _, x, y), Some(c)) = (a, b.as_const()) {
                if let Some(k) = y.as_const() {
                    return Some(Expr::bin(And, size, (**x).clone(), Expr::int(k & c, size)));
                }
            }
            // Clearing bits that are known to be zero.
            if let (Expr::Cast(Cast::Zext, from, ..), Some(c)) = (a, b.as_const()) {
                if c & mask(*from) == mask(*from) {
                    return Some(a.clone());
                }
                if c & mask(*from) == 0 {
                    return Some(Expr::int(0, size));
                }
            }
            // A mask that removes nothing.
            if b.as_const().is_some_and(|c| known_bits(a, f) & !c & mask(size) == 0) {
                return Some(a.clone());
            }
            // (x | y) & c where one side has no bit in c.
            if let (Expr::Bin(Or, _, x, y), Some(c)) = (a, b.as_const()) {
                for (keep, other) in [(x, y), (y, x)] {
                    if known_bits(other, f) & c == 0 {
                        return Some(Expr::bin(And, size, (**keep).clone(), b.clone()));
                    }
                }
            }
        }
        Or | Xor => {
            if zero {
                return Some(a.clone());
            }
            if op == Or && (a.same_value(b) || b.is_const(mask(size))) {
                return Some(b.clone());
            }
            if op == Xor && b.is_const(mask(size)) {
                return Some(Expr::un(Un::Not, size, a.clone()));
            }
            if op == Xor && size == 1 && b.is_const(1) && is_boolean(a) {
                return Some(not(a));
            }
        }
        Eq | Ne => {
            if let Some(r) = compare_truth(op, a).filter(|_| zero) {
                return Some(r);
            }
            // A comparison result compared with 0 or 1.
            if let Some(c) = b.as_const() {
                let inner = match a {
                    Expr::Cast(Cast::Zext, 1, _, x) => x,
                    _ => a,
                };
                if is_boolean(inner) && c <= 1 {
                    let same = (c == 1) == (op == Eq);
                    return Some(if same { inner.clone() } else { not(inner) });
                }
                match a {
                    // x - y == 0 is x == y.
                    Expr::Bin(Sub | Xor, _, x, y) if c == 0 => {
                        return Some(Expr::bin(op, size, (**x).clone(), (**y).clone()));
                    }
                    Expr::Bin(inner @ (Add | Sub), _, x, y) => {
                        if let Some(k) = y.as_const() {
                            let k = if *inner == Add { c.wrapping_sub(k) } else { c.wrapping_add(k) };
                            return Some(Expr::bin(op, size, (**x).clone(), Expr::int(k, size)));
                        }
                    }
                    Expr::Cast(kind @ (Cast::Zext | Cast::Sext), from, _, x) => {
                        let small = c & mask(*from);
                        let back = if *kind == Cast::Zext { small } else { sign_extend(small, *from) as u64 & mask(size) };
                        if back == c {
                            return Some(Expr::bin(op, *from, (**x).clone(), Expr::int(small, *from)));
                        }
                    }
                    _ => {}
                }
            }
            if a.same_value(b) {
                return Some(Expr::int(u64::from(op == Eq), 1));
            }
            if let Some(r) = narrow_compare(op, a, b) {
                return Some(r);
            }
        }
        SLt | SLe | ULt | ULe => {
            // Prefer `x < 10` over `x <= 9`, and the variable on the left.
            // A mask is 0 or -1.
            if let (SLt, Some(holds), Some(c)) = (op, as_mask(a), b.as_const()) {
                return Some(match sign_extend(c, size) {
                    0 => holds.clone(),
                    c => Expr::int(u64::from(c > 0), 1),
                });
            }
            if let (SLt, Some(c), Some(holds)) = (op, a.as_const(), as_mask(b)) {
                return Some(match sign_extend(c, size) {
                    -1 => not(holds),
                    c => Expr::int(u64::from(c < -1), 1),
                });
            }
            if let Some(c) = b.as_const() {
                if op == ULe && c == 0 {
                    return Some(Expr::bin(Eq, size, a.clone(), b.clone()));
                }
                if op == ULt && c == 1 {
                    return Some(Expr::bin(Eq, size, a.clone(), Expr::int(0, size)));
                }
                if op == SLe && c == mask(size) {
                    return Some(Expr::bin(SLt, size, a.clone(), Expr::int(0, size)));
                }
                if let Some(r) = compare_extended(op, a, c, size) {
                    return Some(r);
                }
            }
            if let Some(c) = a.as_const() {
                if let Some(Expr::Bin(op, size, x, c)) = compare_extended(op, b, c, size) {
                    return Some(Expr::Bin(op, size, c, x));
                }
            }
            if op == ULt && a.is_const(0) {
                return Some(Expr::bin(Ne, size, b.clone(), a.clone()));
            }
            if let Some(r) = narrow_compare(op, a, b) {
                return Some(r);
            }
        }
        LogAnd | LogOr => {
            let absorbing = u64::from(op == LogOr);
            if let Some(c) = a.as_const() {
                return Some(if c == absorbing { a.clone() } else { b.clone() });
            }
        }
        FAdd | FSub | FMul | FDiv | FEq | FNe | FLt | FLe => {}
        _ => {}
    }
    None
}

/// Compares the values before both were extended the same way.
fn narrow_compare(op: Bin, a: &Expr, b: &Expr) -> Option<Expr> {
    if let (Expr::Cast(x, from, _, p), Expr::Cast(y, other, _, q)) = (a, b) {
        if x == y && from == other && matches!(x, Cast::Zext | Cast::Sext) {
            let op = match (x, op) {
                (_, Bin::Eq | Bin::Ne) => op,
                (Cast::Sext, Bin::SLt | Bin::SLe) => op,
                (Cast::Zext, Bin::SLt | Bin::ULt) => Bin::ULt,
                (Cast::Zext, Bin::SLe | Bin::ULe) => Bin::ULe,
                _ => return None,
            };
            return Some(Expr::bin(op, *from, (**p).clone(), (**q).clone()));
        }
    }
    None
}

fn compare_extended(op: Bin, a: &Expr, c: u64, size: u8) -> Option<Expr> {
    let Expr::Cast(kind, from, _, x) = a else { return None };
    let small = Expr::int(c, *from);
    match kind {
        Cast::Sext if matches!(op, Bin::SLt | Bin::SLe) => {
            let fits = sign_extend(c & mask(*from), *from) == sign_extend(c, size);
            fits.then(|| Expr::bin(op, *from, (**x).clone(), small))
        }
        Cast::Zext if c <= mask(*from) => {
            let op = match op {
                Bin::SLt | Bin::ULt => Bin::ULt,
                _ => Bin::ULe,
            };
            Some(Expr::bin(op, *from, (**x).clone(), small))
        }
        _ => None,
    }
}

/// Bits that may be set.
fn known_bits(e: &Expr, f: &Func) -> u64 {
    match e {
        Expr::Const(v, _) => *v,
        Expr::Cast(Cast::Zext, from, _, x) => known_bits(x, f) & mask(*from),
        Expr::Bin(Bin::And, _, a, b) => known_bits(a, f) & known_bits(b, f),
        Expr::Bin(Bin::Or, _, a, b) => known_bits(a, f) | known_bits(b, f),
        Expr::Bin(Bin::Mul, size, a, b) if b.as_const().is_some_and(|c| c.is_power_of_two()) => {
            (known_bits(a, f) << b.as_const().unwrap_or(1).trailing_zeros()) & mask(*size)
        }
        Expr::Bin(Bin::Shl, size, a, b) if b.as_const().is_some_and(|c| c < 64) => {
            (known_bits(a, f) << b.as_const().unwrap_or(0)) & mask(*size)
        }
        Expr::Select(_, a, b, _) => known_bits(a, f) | known_bits(b, f),
        e if is_boolean(e) => 1,
        e => mask(f.size_of(e)),
    }
}

/// Splits `x * n` into `(x, n)`, treating shifts as products.
fn as_product(e: &Expr, size: u8) -> (&Expr, u64) {
    match e {
        Expr::Bin(Bin::Mul, s, x, n) if *s == size => match n.as_const() {
            Some(c) => (x, c),
            None => (e, 1),
        },
        Expr::Bin(Bin::Shl, s, x, n) if *s == size => match n.as_const() {
            Some(c) if c < 63 => (x, 1 << c),
            _ => (e, 1),
        },
        _ => (e, 1),
    }
}

/// `x - (x / c) * c` is `x % c`.
fn remainder(a: &Expr, b: &Expr, size: u8) -> Option<Expr> {
    let (quotient, factor) = as_product(b, size);
    if let Expr::Bin(op @ (Bin::SDiv | Bin::UDiv), _, x, c) = quotient {
        if **x == *a && c.is_const(factor) && factor > 1 {
            let rem = if *op == Bin::SDiv { Bin::SRem } else { Bin::URem };
            return Some(Expr::bin(rem, size, a.clone(), (**c).clone()));
        }
    }
    None
}

/// A value of the form `floor(x * factor / 2^shift)`.
struct Scaled<'a> {
    x: &'a Expr,
    factor: i128,
    shift: u32,
    signed: bool,
}

/// Compilers replace divisions by constants with a multiplication and shifts.
fn scaled(e: &Expr, size: u8) -> Option<Scaled<'_>> {
    let bits = u32::from(size) * 8;
    match e {
        Expr::Bin(op @ (Bin::UMulHigh | Bin::SMulHigh), s, x, m) if *s == size => {
            let (m, signed) = (m.as_const()?, *op == Bin::SMulHigh);
            let factor = if signed { i128::from(sign_extend(m, size)) } else { i128::from(m) };
            Some(Scaled { x, factor, shift: bits, signed })
        }
        Expr::Cast(Cast::Trunc, 8, 4, shifted) if size == 4 => {
            let Expr::Bin(op @ (Bin::Shr | Bin::Sar), _, product, n) = &**shifted else { return None };
            let Expr::Bin(Bin::Mul, _, wide, m) = &**product else { return None };
            let Expr::Cast(kind @ (Cast::Sext | Cast::Zext), 4, 8, x) = &**wide else { return None };
            let (n, m, signed) = (n.as_const()?, m.as_const()?, *kind == Cast::Sext);
            // Above 32, the shift must keep the sign.
            if !(32..64).contains(&n) || (n > 32 && signed != (*op == Bin::Sar)) {
                return None;
            }
            let factor = if signed { i128::from(m as i64) } else { i128::from(m) };
            (factor.unsigned_abs() < 1 << 32).then_some(Scaled { x, factor, shift: n as u32, signed })
        }
        Expr::Bin(op @ (Bin::Sar | Bin::Shr), s, inner, n) if *s == size => {
            if let Some(half) = halved(inner, size).filter(|_| *op == Bin::Shr) {
                return Some(Scaled { shift: half.shift + n.as_const()? as u32, ..half });
            }
            let inner = scaled(inner, size)?;
            let n = n.as_const().filter(|n| *n < u64::from(bits))? as u32;
            (inner.signed == (*op == Bin::Sar)).then_some(Scaled { shift: inner.shift + n, ..inner })
        }
        // The factor did not fit, so the compiler added `x` once more.
        Expr::Bin(Bin::Add, s, a, b) if *s == size => {
            for (high, x) in [(a, b), (b, a)] {
                if let Some(h) = scaled(high, size).filter(|h| h.signed && h.shift == bits && h.x == &**x) {
                    return Some(Scaled { factor: h.factor + (1 << bits), ..h });
                }
            }
            None
        }
        _ => None,
    }
}

/// `((x - high) >> 1) + high`, which is `(x + high) / 2` without overflow.
fn halved(e: &Expr, size: u8) -> Option<Scaled<'_>> {
    let bits = u32::from(size) * 8;
    let Expr::Bin(Bin::Add, _, a, b) = e else { return None };
    for (half, high) in [(a, b), (b, a)] {
        let Expr::Bin(Bin::Shr, _, difference, one) = &**half else { continue };
        let Expr::Bin(Bin::Sub, _, x, h) = &**difference else { continue };
        if one.is_const(1) && h == high {
            let h = scaled(high, size).filter(|h| !h.signed && h.shift == bits && h.x == &**x)?;
            return Some(Scaled { factor: h.factor + (1 << bits), shift: bits + 1, ..h });
        }
    }
    None
}

/// The divisor that gives exactly the same results, for every input.
fn divisor(s: &Scaled, size: u8) -> Option<u64> {
    let bits = u32::from(size) * 8;
    if s.factor <= 0 || s.shift > 126 {
        return None;
    }
    let power = 1i128 << s.shift;
    let d = (power + s.factor - 1) / s.factor;
    let error = s.factor.checked_mul(d)? - power;
    let precision = if s.signed { bits - 1 } else { bits };
    let limit = 1i128 << (s.shift - precision);
    (d > 1 && error > 0 && error <= limit && d <= i128::from(mask(size) >> u32::from(s.signed))).then_some(d as u64)
}

fn unsigned_quotient(e: &Expr, size: u8) -> Option<Expr> {
    let s = scaled(e, size).filter(|s| !s.signed)?;
    let d = divisor(&s, size)?;
    Some(Expr::bin(Bin::UDiv, size, s.x.clone(), Expr::int(d, size)))
}

/// `high - (x >> 31)` is `x / d`, and the opposite order is `x / -d`.
fn signed_quotient(a: &Expr, b: &Expr, size: u8) -> Option<Expr> {
    let last = u64::from(size) * 8 - 1;
    for (high, sign, negative) in [(a, b, false), (b, a, true)] {
        let Expr::Bin(Bin::Sar, _, x, n) = sign else { continue };
        if !n.is_const(last) {
            continue;
        }
        if let Some(s) = scaled(high, size).filter(|s| s.signed && s.x == &**x) {
            let d = divisor(&s, size)?;
            let d = if negative { d.wrapping_neg() } else { d };
            return Some(Expr::bin(Bin::SDiv, size, (**x).clone(), Expr::int(d, size)));
        }
    }
    None
}

/// `((x + t) & 15) - t` is `x % 16` when `t` is 15 for negative numbers.
fn power_remainder(a: &Expr, t: &Expr, size: u8) -> Option<Expr> {
    let Expr::Bin(Bin::And, _, sum, m) = a else { return None };
    let Expr::Bin(Bin::Add, _, p, q) = &**sum else { return None };
    let m = m.as_const().filter(|m| (m + 1).is_power_of_two() && *m > 0)?;
    let bits = u64::from(size) * 8;
    let n = u64::from((m + 1).trailing_zeros());
    for (x, bias) in [(p, q), (q, p)] {
        let rounds = |e: &Expr| match e {
            Expr::Bin(Bin::Shr, _, s, c) if c.is_const(bits - n) => {
                n == 1 && s == x
                    || matches!(&**s, Expr::Bin(Bin::Sar, _, y, c) if y == x && c.is_const(bits - 1))
            }
            _ => false,
        };
        if **bias == *t && rounds(t) {
            return Some(Expr::bin(Bin::SRem, size, (**x).clone(), Expr::int(m + 1, size)));
        }
    }
    None
}

/// Recognises signed division by a power of two: `(x + bias) >> n`, where
/// `bias` is only added to negative numbers.
fn divide_by_power(a: &Expr, b: &Expr, size: u8) -> Option<Expr> {
    let n = b.as_const()?;
    let bits = u64::from(size) * 8;
    if let Expr::Select(c, x, y, _) = a {
        // x < 0 ? x + 7 : x
        for (biased, x, c) in [(x, y, (**c).clone()), (y, x, not(c))] {
            let negative = c == Expr::bin(Bin::SLt, size, (**x).clone(), Expr::int(0, size));
            let round = Expr::bin(Bin::Add, size, (**x).clone(), Expr::int(mask(8) >> (64 - n.clamp(1, 63)), size));
            if negative && **biased == round && n > 0 && n < bits - 1 {
                return Some(Expr::bin(Bin::SDiv, size, (**x).clone(), Expr::int(1 << n, size)));
            }
        }
    }
    let Expr::Bin(Bin::Add, _, p, q) = a else { return None };
    let is_bias = |e: &Expr, x: &Expr| match e {
        Expr::Bin(Bin::Shr, _, s, c) if c.is_const(bits - n) => {
            **s == *x || matches!(&**s, Expr::Bin(Bin::Sar, _, y, c) if **y == *x && c.is_const(bits - 1))
        }
        Expr::Bin(Bin::And, _, s, c) if c.is_const((1 << n) - 1) => {
            matches!(&**s, Expr::Bin(Bin::Sar, _, y, c) if **y == *x && c.is_const(bits - 1))
        }
        _ => false,
    };
    for (x, bias) in [(p, q), (q, p)] {
        let plain = matches!(&**bias, Expr::Bin(Bin::Shr, _, s, _) if s == x) && n != 1;
        if n > 0 && n < bits - 1 && is_bias(bias, x) && !plain {
            return Some(Expr::bin(Bin::SDiv, size, (**x).clone(), Expr::int(1 << n, size)));
        }
    }
    None
}

/// For `address + index` in 32-bit code, how to add a constant to the address.
/// Position independent code reaches all its data from one address.
fn moved_base<'a>(e: &'a Expr, f: &Func) -> Option<Box<dyn Fn(u64) -> Expr + 'a>> {
    match e {
        _ if f.word != 4 => None,
        Expr::Addr(k) => Some(Box::new(|c| Expr::Addr(k.wrapping_add(c) & mask(4)))),
        Expr::Bin(Bin::Add, 4, x, y) => {
            let Expr::Addr(k) = **x else { return None };
            Some(Box::new(move |c| Expr::bin(Bin::Add, 4, Expr::Addr(k.wrapping_add(c) & mask(4)), (**y).clone())))
        }
        _ => None,
    }
}

/// The 32-bit value behind an operand of a 64-bit product.
fn low_factor(e: &Expr) -> Option<Expr> {
    match e {
        Expr::Cast(Cast::Zext, 4, 8, x) => Some((**x).clone()),
        Expr::Const(c, _) if *c <= mask(4) => Some(Expr::int(*c, 4)),
        _ => None,
    }
}

fn upper_part(e: &Expr, whole: &Expr) -> bool {
    matches!(e, Expr::Cast(Cast::Trunc, 8, 4, x)
        if matches!(&**x, Expr::Bin(Bin::Shr, 8, x, by) if by.is_const(32) && x.same_value(whole)))
}

/// The 64-bit value whose two halves are put back together.
fn rejoined(high: &Expr, low: &Expr, f: &Func) -> Option<Expr> {
    let Expr::Bin(Bin::Shl, 8, high, by) = high else { return None };
    let (Expr::Cast(Cast::Zext, 4, 8, high), Expr::Cast(Cast::Zext, 4, 8, low)) = (&**high, low) else { return None };
    if !by.is_const(32) {
        return None;
    }
    if let Expr::Cast(Cast::Trunc, 8, 4, h) = &**high {
        // The low half may have been computed on its own.
        if let Expr::Bin(Bin::Shr, 8, x, by) = &**h {
            if by.is_const(32) && matches!(**x, Expr::Bin(Bin::Shl | Bin::Mul | Bin::Add | Bin::Sub, ..)) {
                let mut half = Expr::cast(Cast::Trunc, 8, 4, (**x).clone());
                simplify(&mut half, f);
                if half.same_value(low) {
                    return Some((**x).clone());
                }
            }
        }
    }
    match (&**high, &**low) {
        (Expr::Cast(Cast::Trunc, 8, 4, h), Expr::Cast(Cast::Trunc, 8, 4, whole)) => match &**h {
            Expr::Bin(Bin::Shr | Bin::Sar, 8, x, by) if by.is_const(32) && x.same_value(whole) => Some((**whole).clone()),
            _ => None,
        },
        // The three products of a 64-bit multiplication.
        (Expr::Bin(Bin::Add, 4, x, y), Expr::Cast(Cast::Trunc, 8, 4, w)) => {
            let cross = match (upper_part(x, w), upper_part(y, w)) {
                (true, _) => y,
                (_, true) => x,
                _ => return None,
            };
            let Expr::Bin(Bin::Mul, 8, a, b) = &**w else { return None };
            let (a, b) = (low_factor(a)?, low_factor(b)?);
            let factor = |product: &Expr, known: &Expr| match product {
                Expr::Bin(Bin::Mul, 4, x, y) if x.same_value(known) => Some((**y).clone()),
                Expr::Bin(Bin::Mul, 4, x, y) if y.same_value(known) => Some((**x).clone()),
                _ => None,
            };
            let whole = |high_a, high_b| Some(Expr::bin(Bin::Mul, 8, join(a.clone(), high_a), join(b.clone(), high_b)));
            if let Expr::Bin(Bin::Add, 4, p, q) = &**cross {
                for (p, q) in [(p, q), (q, p)] {
                    if let (Some(high_a), Some(high_b)) = (factor(p, &b), factor(q, &a)) {
                        return whole(high_a, high_b);
                    }
                }
            }
            // One of the numbers fits in 32 bits.
            if let Some(high_a) = factor(cross, &b) {
                return whole(high_a, Expr::int(0, 4));
            }
            whole(Expr::int(0, 4), factor(cross, &a)?)
        }
        (Expr::Bin(Bin::Sar, 4, x, by), low) if by.is_const(31) && x.same_value(low) => {
            Some(Expr::cast(Cast::Sext, 4, 8, low.clone()))
        }
        (Expr::Load { addr: h, size: 4, .. }, Expr::Load { addr: l, size: 4, .. }) if after(l, h) && !crosses(l, f) => {
            Some(Expr::load((**l).clone(), 8))
        }
        _ => None,
    }
}

/// Whether the 8 bytes at an address belong to two variables of the stack.
fn crosses(addr: &Expr, f: &Func) -> bool {
    matches!(addr, Expr::Stack(k) if f.starts.range(k + 1..k + 8).next().is_some())
}

/// `size` bytes of a value, `offset` bits from its low end, when they can be
/// named without shifting.
pub fn lane(e: &Expr, offset: u32, size: u8, f: &Func) -> Option<Expr> {
    let width = u32::from(size) * 8;
    let whole = u32::from(f.size_of(e)) * 8;
    if offset >= whole {
        return Some(Expr::int(0, size));
    }
    if offset == 0 && width == whole {
        return Some(e.clone());
    }
    let wanted = mask(size).checked_shl(offset).unwrap_or(0);
    if known_bits(e, f) & wanted == 0 {
        return Some(Expr::int(0, size));
    }
    match e {
        Expr::Const(v, _) => Some(Expr::int(v >> offset, size)),
        Expr::Unknown(_, tag) => Some(Expr::Unknown(size, *tag)),
        Expr::Bin(op @ (Bin::Or | Bin::And | Bin::Xor), 4 | 8, a, b) => {
            let (a, b) = (lane(a, offset, size, f)?, lane(b, offset, size, f)?);
            Some(match op {
                Bin::Or if a.is_const(0) => b,
                Bin::Or if b.is_const(0) => a,
                _ => Expr::bin(*op, size, a, b),
            })
        }
        Expr::Un(Un::Not, 8, a) => Some(Expr::un(Un::Not, size, lane(a, offset, size, f)?)),
        Expr::Bin(Bin::Shl, _, a, c) => {
            let c = u32::try_from(c.as_const()?).ok()?;
            if c <= offset { lane(a, offset - c, size, f) } else { None }
        }
        Expr::Bin(Bin::Shr, _, a, c) => {
            let c = u32::try_from(c.as_const()?).ok()?;
            if let Some(p) = signed_product(a).filter(|_| c == 32 && offset == 0 && size == 4) {
                return Some(Expr::cast(Cast::Trunc, 8, 4, Expr::bin(Bin::Shr, 8, p, Expr::int(32, 8))));
            }
            if offset + c + width <= whole { lane(a, offset + c, size, f) } else { None }
        }
        Expr::Cast(Cast::Zext, from, _, a) if offset + width <= u32::from(*from) * 8 => lane(a, offset, size, f),
        Expr::Load { addr, float: false, .. } if offset % 8 == 0 && offset + width <= whole => {
            let addr = if offset == 0 {
                (**addr).clone()
            } else {
                Expr::bin(Bin::Add, f.word, (**addr).clone(), Expr::int(u64::from(offset / 8), f.word))
            };
            Some(Expr::load(addr, size))
        }
        // Bits of a value that has no lanes.
        _ if offset == 0 && width < whole => Some(Expr::cast(Cast::Trunc, f.size_of(e), size, e.clone())),
        _ => None,
    }
}

/// Vector code multiplies signed numbers with an unsigned instruction, then
/// corrects the upper half. Returns the plain signed product.
fn signed_product(sum: &Expr) -> Option<Expr> {
    let Expr::Bin(Bin::Add, 8, x, y) = sum else { return None };
    let product = |e: &Expr| match e {
        Expr::Bin(Bin::Mul, 8, a, k) => match &**a {
            Expr::Cast(Cast::Zext, 4, 8, a) => Some(((**a).clone(), k.as_const()?)),
            _ => None,
        },
        _ => None,
    };
    for (plain, correction) in [(x, y), (y, x)] {
        let (Some((a, k)), Expr::Bin(Bin::Shl, 8, c, by)) = (product(plain), &**correction) else { continue };
        let Some((sign, k2)) = product(c) else { continue };
        let negative = |e: &Expr| match as_mask(e) {
            Some(Expr::Bin(Bin::SLt, 4, v, zero)) => **v == a && zero.is_const(0),
            _ => matches!(e, Expr::Bin(Bin::Sar, 4, v, n) if **v == a && n.is_const(31)),
        };
        if k == k2 && k < 1 << 31 && by.is_const(32) && negative(&sign) {
            return Some(Expr::bin(Bin::Mul, 8, Expr::cast(Cast::Sext, 4, 8, a), Expr::int(k, 8)));
        }
    }
    None
}

/// The condition behind a value that is all ones when it holds, else zero.
pub fn as_mask(e: &Expr) -> Option<&Expr> {
    let Expr::Un(Un::Neg, _, x) = e else { return None };
    match &**x {
        Expr::Cast(Cast::Zext, _, _, c) if is_boolean(c) => Some(c),
        c if is_boolean(c) => Some(c),
        _ => None,
    }
}

/// Selections written with masks: `mask & x`, `~mask & x`, and their union.
fn masked(op: Bin, size: u8, a: &Expr, b: &Expr) -> Option<Expr> {
    let zero = Expr::int(0, size);
    let select = |c: &Expr, x: &Expr, y: &Expr| {
        Some(Expr::Select(Box::new(c.clone()), Box::new(x.clone()), Box::new(y.clone()), size))
    };
    if op == Bin::And {
        for (m, x) in [(a, b), (b, a)] {
            if let Some(c) = as_mask(m) {
                return select(c, x, &zero);
            }
            if let Expr::Un(Un::Not, _, m) = m {
                if let Some(c) = as_mask(m) {
                    return select(c, &zero, x);
                }
            }
        }
    }
    let (Expr::Select(c, x, y, _), Expr::Select(d, v, w, _)) = (a, b) else { return None };
    if op != Bin::Or || !c.same_value(d) {
        return None;
    }
    if y.is_const(0) && v.is_const(0) {
        return select(c, x, w);
    }
    (x.is_const(0) && w.is_const(0)).then(|| select(c, v, y)).flatten()
}

fn cast(kind: Cast, from: u8, to: u8, a: &Expr, f: &Func) -> Option<Expr> {
    use Cast::*;
    if kind == Trunc && from == 8 {
        if let Some(lane) = lane(a, 0, to, f).filter(|l| !matches!(l, Expr::Cast(Trunc, _, _, x) if **x == *a)) {
            return Some(lane);
        }
    }
    // The second byte of a register that holds two small values.
    if let (Trunc, 1, Expr::Bin(Bin::Shr, _, x, by)) = (kind, to, a) {
        if by.is_const(8) && matches!(**x, Expr::Bin(Bin::Or, ..)) {
            if let Some(byte) = lane(x, 8, 1, f) {
                return Some(byte);
            }
        }
    }
    if (kind, from, to) == (Trunc, 8, 4) {
        if let Some(q) = unsigned_quotient(&Expr::cast(Trunc, 8, 4, a.clone()), 4) {
            return Some(q);
        }
    }
    if from == to && matches!(kind, Zext | Sext | Trunc | FloatToFloat) {
        return Some(a.clone());
    }
    match (kind, a) {
        (Zext | Trunc, Expr::Const(v, _)) => Some(Expr::int(*v, to)),
        (Sext, Expr::Const(v, _)) => Some(Expr::int(sign_extend(*v, from) as u64, to)),
        (Zext | Sext | Trunc, Expr::Unknown(_, tag)) => Some(Expr::Unknown(to, *tag)),
        // What a call left can still become its result, as a number.
        (BitsToFloat, Expr::Unknown(_, tag)) if *tag == 0 || a.is_unset() => Some(Expr::Unknown(to, *tag)),
        (BitsToFloat, Expr::Const(v, _)) => {
            Some(Expr::Float(if to == 4 { f64::from(f32::from_bits(*v as u32)) } else { f64::from_bits(*v) }, to))
        }
        (BitsToFloat, Expr::Cast(FloatToBits, _, _, x)) | (FloatToBits, Expr::Cast(BitsToFloat, _, _, x)) => {
            Some((**x).clone())
        }
        (BitsToFloat, Expr::Load { addr, size, .. }) => {
            Some(Expr::Load { addr: addr.clone(), size: *size, float: true })
        }
        (BitsToFloat, Expr::Select(c, x, y, s)) => {
            let convert = |e: &Expr| Box::new(Expr::cast(BitsToFloat, from, to, e.clone()));
            Some(Expr::Select(c.clone(), convert(x), convert(y), *s))
        }
        // Flipping or clearing the sign bit of a float.
        (BitsToFloat, Expr::Bin(op @ (Bin::Xor | Bin::And), _, x, c)) => {
            let sign = 1u64 << (u32::from(to) * 8 - 1);
            let c = c.as_const()? & mask(to);
            let inner = Expr::cast(BitsToFloat, from, to, (**x).clone());
            match op {
                Bin::Xor if c == sign => Some(Expr::un(Un::FNeg, to, inner)),
                Bin::And if c == mask(to) & !sign => Some(Expr::un(Un::FAbs, to, inner)),
                _ => None,
            }
        }
        (FloatToFloat, Expr::Float(v, _)) => Some(Expr::Float(if to == 4 { f64::from(*v as f32) } else { *v }, to)),
        (Zext, Expr::Cast(Zext, inner, _, x)) => Some(Expr::cast(Zext, *inner, to, (**x).clone())),
        (Sext, Expr::Cast(Sext, inner, _, x)) => Some(Expr::cast(Sext, *inner, to, (**x).clone())),
        (Sext, Expr::Cast(Zext, inner, _, x)) => Some(Expr::cast(Zext, *inner, to, (**x).clone())),
        (Sext, e) if is_boolean(e) => Some(Expr::cast(Zext, from, to, a.clone())),
        (Trunc, Expr::Cast(Trunc, _, _, x)) => Some(Expr::cast(Trunc, f.size_of(x), to, (**x).clone())),
        (Trunc, Expr::Cast(k @ (Zext | Sext), inner, _, x)) => Some(if *inner >= to {
            Expr::cast(Trunc, *inner, to, (**x).clone())
        } else {
            Expr::cast(*k, *inner, to, (**x).clone())
        }),
        // The low part of these only depends on the low part of the operands.
        (Trunc, Expr::Bin(op @ (Bin::Add | Bin::Sub | Bin::Mul | Bin::And | Bin::Or | Bin::Xor), _, x, y))
            if to >= 4 || matches!(op, Bin::And | Bin::Or | Bin::Xor) || y.as_const().is_some() =>
        {
            let low = |e: &Expr| Expr::cast(Trunc, from, to, e.clone());
            Some(Expr::bin(*op, to, low(x), low(y)))
        }
        (Trunc, Expr::Bin(Bin::Shl, _, x, c)) if c.as_const().is_some_and(|c| c < u64::from(to) * 8) => {
            let low = Expr::cast(Trunc, from, to, (**x).clone());
            Some(Expr::bin(Bin::Shl, to, low, Expr::int(c.as_const()?, to)))
        }
        (Trunc, Expr::Un(op @ (Un::Neg | Un::Not), _, x)) => {
            Some(Expr::un(*op, to, Expr::cast(Trunc, from, to, (**x).clone())))
        }
        (Trunc, Expr::Select(c, x, y, _)) => {
            let low = |e: &Expr| Box::new(Expr::cast(Trunc, from, to, e.clone()));
            Some(Expr::Select(c.clone(), low(x), low(y), to))
        }
        (Trunc, Expr::Load { addr, float: false, .. }) => Some(Expr::load((**addr).clone(), to)),
        _ => None,
    }
}

/// Turns a condition code applied to flags into a comparison.
fn condition(code: u8, flags: &Expr) -> Option<Expr> {
    match flags {
        Expr::Flags { op: FlagOp::ArmAdd | FlagOp::ArmLogic | FlagOp::ArmFloat, .. } => return arm_condition(code, flags),
        // Flags that a condition selected, as in `a && b`.
        Expr::Select(c, x, y, _) => {
            let (yes, no) = (part_condition(code, x)?, part_condition(code, y)?);
            return Some(match no.as_const() {
                Some(0) => Expr::bin(Bin::LogAnd, 1, (**c).clone(), yes),
                Some(_) => Expr::bin(Bin::LogOr, 1, not(c), yes),
                None => Expr::Select(c.clone(), Box::new(yes), Box::new(no), 1),
            });
        }
        _ => {}
    }
    if code & 1 == 1 {
        // Odd codes are the opposite of the even code before them.
        let base = condition(code & !1, flags)?;
        // `a >= b` on floats is not the opposite of `a < b` for NaN; the
        // processor defines it as "not below", which is what we keep.
        if let Expr::Flags { op: FlagOp::Float, a, b, size, .. } = flags {
            let direct = |op, x: &Expr, y: &Expr| Some(Expr::bin(op, *size, x.clone(), y.clone()));
            return match code {
                3 => direct(Bin::FLe, b, a),
                7 => direct(Bin::FLt, b, a),
                _ => Some(not(&base)),
            };
        }
        return Some(not(&base));
    }
    let Expr::Flags { op, size, a, b, result } = flags else {
        return matches!(flags, Expr::Unknown(..)).then_some(Expr::Unknown(1, 0));
    };
    let size = *size;
    let (a, b, r) = (&**a, &**b, &**result);
    let compare = |op, x: &Expr, y: &Expr| Some(Expr::bin(op, size, x.clone(), y.clone()));
    let zero = Expr::int(0, size);
    // Conditions that only look at the result.
    let on_result = match code {
        4 => compare(Bin::Eq, r, &zero),
        8 => compare(Bin::SLt, r, &zero),
        _ => None,
    };
    match op {
        FlagOp::Float => match code {
            2 => Some(not(&Expr::bin(Bin::FLe, size, b.clone(), a.clone()))),
            4 => compare(Bin::FEq, a, b),
            6 => Some(not(&Expr::bin(Bin::FLt, size, b.clone(), a.clone()))),
            10 => compare(Bin::FUnordered, a, b),
            _ => None,
        },
        FlagOp::Sub => match code {
            2 => compare(Bin::ULt, a, b),
            4 | 8 => on_result,
            6 => compare(Bin::ULe, a, b),
            12 => compare(Bin::SLt, a, b),
            14 => compare(Bin::SLe, a, b),
            // Only the smallest number has no opposite.
            0 if a.is_const(0) => compare(Bin::Eq, b, &Expr::int(1 << (8 * size - 1), size)),
            // The sign of the result is not the sign of the true difference.
            0 => {
                let differ = |x: &Expr, y: &Expr| Expr::bin(Bin::Xor, size, x.clone(), y.clone());
                compare(Bin::SLt, &Expr::bin(Bin::And, size, differ(a, b), differ(a, r)), &zero)
            }
            _ => None,
        },
        FlagOp::Logic => match code {
            0 | 2 => Some(Expr::int(0, 1)),
            4 | 8 => on_result,
            10 => r.as_const().map(|v| Expr::int(u64::from((v as u8).count_ones() % 2 == 0), 1)),
            6 => compare(Bin::Eq, r, &zero),
            12 => compare(Bin::SLt, r, &zero),
            14 => compare(Bin::SLe, r, &zero),
            _ => None,
        },
        FlagOp::Add if code == 2 => compare(Bin::ULt, r, a),
        FlagOp::Add if code == 0 => {
            let differ = |x: &Expr, y: &Expr| Expr::bin(Bin::Xor, size, x.clone(), y.clone());
            compare(Bin::SLt, &Expr::bin(Bin::And, size, differ(a, r), differ(b, r)), &zero)
        }
        // Signed additions of a program do not overflow.
        FlagOp::Add | FlagOp::Result => match code {
            12 => compare(Bin::SLt, r, &zero),
            14 => compare(Bin::SLe, r, &zero),
            _ => on_result,
        },
        FlagOp::UnsignedMul if code <= 2 => compare(Bin::Ne, &Expr::bin(Bin::UMulHigh, size, a.clone(), b.clone()), &zero),
        FlagOp::SignedMul if code <= 2 && size < 8 => {
            let wide = |e: &Expr| Expr::cast(Cast::Sext, size, 8, e.clone());
            let short = Expr::bin(Bin::Mul, size, a.clone(), b.clone());
            Some(Expr::bin(Bin::Ne, 8, Expr::bin(Bin::Mul, 8, wide(a), wide(b)), wide(&short)))
        }
        FlagOp::SignedMul if code <= 2 => {
            let high = Expr::bin(Bin::SMulHigh, 8, a.clone(), b.clone());
            let low = Expr::bin(Bin::Mul, 8, a.clone(), b.clone());
            compare(Bin::Ne, &high, &Expr::bin(Bin::Sar, 8, low, Expr::int(63, 8)))
        }
        FlagOp::UnsignedMul | FlagOp::SignedMul => None,
        FlagOp::ArmAdd | FlagOp::ArmLogic | FlagOp::ArmFloat => None,
        FlagOp::Zeros => match code {
            2 => compare(Bin::Eq, b, &zero),
            6 => Some(Expr::bin(Bin::LogOr, 1, compare(Bin::Eq, a, &zero)?, compare(Bin::Eq, b, &zero)?)),
            4 => compare(Bin::Eq, a, &zero),
            _ => None,
        },
        FlagOp::Bit => (code == 2).then(|| compare(Bin::Ne, r, &zero)).flatten(),
    }
    .or(Some(Expr::Unknown(1, 0)))
}

/// A condition on one of two possible flags. Constants hold the four flags of
/// ARM64: negative, zero, carry and overflow.
fn part_condition(code: u8, flags: &Expr) -> Option<Expr> {
    let Expr::Const(v, _) = flags else { return condition(code, flags) };
    let (n, z, c, v) = (v & 8 != 0, v & 4 != 0, v & 2 != 0, v & 1 != 0);
    let holds = match code & !1 {
        0 => v,
        2 => !c,
        4 => z,
        6 => !c || z,
        8 => n,
        12 => n != v,
        14 => z || n != v,
        _ => return None,
    };
    Some(Expr::int(u64::from(holds != (code & 1 == 1)), 1))
}

/// Conditions after instructions whose flags differ from those of x86.
fn arm_condition(code: u8, flags: &Expr) -> Option<Expr> {
    let Expr::Flags { op, size, a, b, result } = flags else { return None };
    let bin = |op, x: &Expr, y: &Expr| Expr::bin(op, *size, x.clone(), y.clone());
    let with = |op| Expr::Flags { op, size: *size, a: a.clone(), b: b.clone(), result: result.clone() };
    let zero = Expr::int(0, *size);
    match (op, code) {
        // Here the carry is set when the sum does not fit.
        (FlagOp::ArmAdd, 2) => Some(bin(Bin::ULe, a, result)),
        (FlagOp::ArmAdd, 3) => Some(bin(Bin::ULt, result, a)),
        (FlagOp::ArmAdd, 6 | 7) => {
            let above = Expr::bin(Bin::LogAnd, 1, bin(Bin::ULt, result, a), bin(Bin::Ne, result, &zero));
            Some(if code == 7 { above } else { not(&above) })
        }
        (FlagOp::ArmAdd, _) => condition(code, &with(FlagOp::Add)),
        // The carry is always clear.
        (FlagOp::ArmLogic, 2 | 6) => Some(Expr::int(1, 1)),
        (FlagOp::ArmLogic, 3 | 7) => Some(Expr::int(0, 1)),
        (FlagOp::ArmLogic, _) => condition(code, &with(FlagOp::Logic)),
        // Conditions made for "less" are true when a value is not a number.
        (_, 0) => Some(bin(Bin::FUnordered, a, b)),
        (_, 1) => Some(not(&bin(Bin::FUnordered, a, b))),
        (_, 2 | 8) => Some(bin(Bin::FLt, a, b)),
        (_, 3 | 9) => Some(not(&bin(Bin::FLt, a, b))),
        (_, 4) => Some(bin(Bin::FEq, a, b)),
        (_, 5) => Some(not(&bin(Bin::FEq, a, b))),
        (_, 6) => Some(bin(Bin::FLe, a, b)),
        (_, 7) => Some(not(&bin(Bin::FLe, a, b))),
        (_, 12) => Some(not(&bin(Bin::FLe, b, a))),
        (_, 13) => Some(bin(Bin::FLe, b, a)),
        (_, 14) => Some(not(&bin(Bin::FLt, b, a))),
        (_, 15) => Some(bin(Bin::FLt, b, a)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn func() -> Func {
        let var = Var { size: 4, float: false, origin: Origin::Temp, param: None, source: None };
        Func { addr: 0, word: 8, blocks: Vec::new(), vars: vec![var; 4], bottom: 0, starts: Default::default(), named: Default::default(), widths: Default::default(), inputs: Default::default(), maps: Vec::new(), loose: false, methods: Default::default(), caught: Vec::new(), passed: Default::default() }
    }

    fn check(mut e: Expr, expected: Expr) {
        simplify(&mut e, &func());
        assert_eq!(e, expected);
    }

    #[test]
    fn folds_constants_at_their_width() {
        let sum = Expr::bin(Bin::Add, 1, Expr::int(200, 1), Expr::int(100, 1));
        check(sum, Expr::int(44, 1));
        let shift = Expr::bin(Bin::Sar, 4, Expr::int(0x8000_0000, 4), Expr::int(31, 4));
        check(shift, Expr::int(0xffff_ffff, 4));
    }

    #[test]
    fn lea_chains_become_products() {
        let x = Expr::Var(0);
        let five = Expr::bin(Bin::Add, 4, x.clone(), Expr::bin(Bin::Mul, 4, x.clone(), Expr::int(4, 4)));
        check(five, Expr::bin(Bin::Mul, 4, x, Expr::int(5, 4)));
    }

    #[test]
    fn unsigned_division_by_zero_is_not_folded() {
        let e = Expr::bin(Bin::UDiv, 4, Expr::int(1, 4), Expr::int(0, 4));
        check(e.clone(), e);
    }

    #[test]
    fn float_comparisons_are_not_inverted() {
        let less = Expr::bin(Bin::FLt, 8, Expr::Float(1.0, 8), Expr::Float(2.0, 8));
        assert!(negate(&less).is_none());
    }
}
