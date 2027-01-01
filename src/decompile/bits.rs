//! Which bits of each value matter. A register keeps old bits when code only
//! writes a part of it: nothing reads them, but around a loop they look like a
//! value that the function received.

use super::ir::*;
use std::collections::BTreeMap;

const ALL: u64 = u64::MAX;

/// All the bits up to the highest one of `bits`: those that an addition or a
/// product reads to give them.
fn below(bits: u64) -> u64 {
    ALL.checked_shr(bits.leading_zeros()).unwrap_or(0)
}

/// Bits of each operand that decide the wanted bits of `e`.
fn operands(e: &Expr, wanted: u64) -> Vec<u64> {
    let count = e.children().count();
    let every = |bits: u64| vec![bits; count];
    match e {
        Expr::Cast(Cast::Trunc, _, to, _) => every(wanted & mask(*to)),
        Expr::Cast(Cast::Zext, from, _, _) => every(wanted & mask(*from)),
        Expr::Cast(Cast::Sext, from, _, _) => {
            // The upper bits all come from the sign.
            let sign = if wanted & !mask(*from) != 0 { mask(*from) & !(mask(*from) >> 1) } else { 0 };
            every(wanted & mask(*from) | sign)
        }
        Expr::Bin(Bin::And, _, a, b) => vec![wanted & b.as_const().unwrap_or(ALL), wanted & a.as_const().unwrap_or(ALL)],
        Expr::Bin(Bin::Or, _, a, b) => vec![wanted & !b.as_const().unwrap_or(0), wanted & !a.as_const().unwrap_or(0)],
        Expr::Bin(Bin::Xor, ..) => every(wanted),
        Expr::Bin(Bin::Add | Bin::Sub | Bin::Mul, ..) => every(below(wanted)),
        Expr::Bin(Bin::Shl, size, _, n) if n.as_const().is_some_and(|n| n < u64::from(*size) * 8) => {
            vec![(wanted & mask(*size)) >> n.as_const().unwrap_or(0), ALL]
        }
        Expr::Bin(Bin::Shr, size, _, n) if n.as_const().is_some_and(|n| n < u64::from(*size) * 8) => {
            vec![(wanted << n.as_const().unwrap_or(0)) & mask(*size), ALL]
        }
        Expr::Un(Un::Not, ..) => every(wanted),
        Expr::Select(..) => vec![ALL, wanted, wanted],
        _ => every(ALL),
    }
}

/// Adds the bits that `e` reads of each variable.
fn read(e: &Expr, wanted: u64, found: &mut dyn FnMut(VarId, u64)) {
    if let Expr::Var(v) = e {
        return found(*v, wanted);
    }
    // What does not matter still runs when it calls something.
    for (c, bits) in e.children().into_iter().zip(operands(e, wanted)) {
        read(c, bits, found);
    }
}

/// Puts zero in place of the variables of `e` that change nothing.
fn clear(e: &mut Expr, wanted: u64, sizes: &[u8]) -> bool {
    match e {
        Expr::Var(v) if wanted & mask(sizes[*v]) == 0 => {
            *e = Expr::int(0, sizes[*v]);
            return true;
        }
        Expr::Unknown(size, _) if wanted & mask(*size) == 0 => {
            *e = Expr::int(0, *size);
            return true;
        }
        _ => {}
    }
    let bits = operands(e, wanted);
    e.children_mut().into_iter().zip(bits).fold(false, |done, (c, bits)| clear(c, bits, sizes) | done)
}

/// The bits of each variable that something reads.
struct Needed {
    bits: Vec<u64>,
    /// Variables that need more bits since their values were read.
    work: Vec<VarId>,
}

impl Needed {
    fn read(&mut self, e: &Expr, wanted: u64) {
        read(e, wanted, &mut |v, bits| self.add(v, bits));
    }

    fn add(&mut self, v: VarId, bits: u64) {
        if bits & !self.bits[v] != 0 {
            self.bits[v] |= bits;
            self.work.push(v);
        }
    }

    fn find(func: &Func) -> Needed {
        let mut out = Needed { bits: vec![0; func.vars.len()], work: Vec::new() };
        func.widths.keys().chain(func.passed.values()).for_each(|&v| out.add(v, ALL));
        let mut given: BTreeMap<VarId, Vec<&Expr>> = BTreeMap::new();
        for b in &func.blocks {
            for p in &b.phis {
                given.entry(p.var).or_default().extend(p.args.iter().map(|a| &a.1));
            }
            for s in &b.stmts {
                match s {
                    Stmt::Assign(v, e, _) => {
                        given.entry(*v).or_default().push(e);
                        // Calls run even when nothing reads their result.
                        if e.has_call() {
                            out.read(e, 0);
                        }
                    }
                    _ => s.exprs().into_iter().for_each(|e| out.read(e, ALL)),
                }
            }
            b.term.exprs().into_iter().for_each(|e| out.read(e, ALL));
        }
        while let Some(v) = out.work.pop() {
            let bits = out.bits[v];
            given.get(&v).into_iter().flatten().for_each(|e| out.read(e, bits));
        }
        out
    }
}

/// Removes the uses of values whose bits do not matter.
pub fn forget_unread(func: &mut Func) -> bool {
    let needed = Needed::find(func).bits;
    let sizes: Vec<u8> = func.vars.iter().map(|v| if v.float { 8 } else { v.size }).collect();
    let mut changed = false;
    for b in &mut func.blocks {
        for p in &mut b.phis {
            for (_, e) in &mut p.args {
                changed |= clear(e, needed[p.var], &sizes);
            }
        }
        for s in &mut b.stmts {
            if let Stmt::Assign(v, e, _) = s {
                changed |= clear(e, needed[*v], &sizes);
            } else {
                s.exprs_mut().into_iter().for_each(|e| changed |= clear(e, ALL, &sizes));
            }
        }
        b.term.exprs_mut().into_iter().for_each(|e| changed |= clear(e, ALL, &sizes));
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `x = phi(received, (x & !0xff) | 1)`, of which only one byte is read.
    #[test]
    fn a_byte_written_in_a_loop_does_not_read_the_register() {
        let mut func = Func::new(0, 8);
        let x = func.new_var(8, Origin::Temp);
        let kept = Expr::bin(Bin::And, 8, Expr::Var(x), Expr::int(!0xff, 8));
        let written = Expr::bin(Bin::Or, 8, kept, Expr::int(1, 8));
        func.blocks.push(Block {
            addr: 0,
            phis: vec![Phi { var: x, args: vec![(0, Expr::Var(9)), (0, written)] }],
            stmts: vec![Stmt::Eval(Expr::cast(Cast::Trunc, 8, 1, Expr::Var(x)), Origins::default())],
            term: Term::Stop,
            from: Origins::default(),
        });
        assert!(forget_unread(&mut func));
        let args = &func.blocks[0].phis[0].args;
        assert_eq!(args[0].1, Expr::Var(9));
        assert!(!args[1].1.any(&mut |e| matches!(e, Expr::Var(_))));
    }
}
