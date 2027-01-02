//! Places inside a text. A loop over the letters of a text stops when it
//! reaches its end, and the compiler writes that address as a number. Shown as
//! the text that starts there, it would be another place in the C.

use super::emit::string_at;
use super::ir::{Bin, Expr, FlagOp, Func};
use crate::model::Program;
use std::collections::BTreeMap;

/// Longest text that is looked at.
const LONGEST: u64 = 1 << 12;

/// The addresses to show from the start of another text, with that start. Two
/// texts of the source can share their end: when this is not certain, the
/// second value is true, and only comparisons show it.
pub fn find(program: &Program, func: &Func) -> BTreeMap<u64, (u64, bool)> {
    // How many times each address is there, and in how many comparisons.
    let mut all: BTreeMap<u64, usize> = BTreeMap::new();
    let mut compared: BTreeMap<u64, usize> = BTreeMap::new();
    let mut distances: Vec<(u64, u64)> = Vec::new();
    func.for_each_expr(&mut |e| {
        e.visit(&mut |e| match e {
            Expr::Addr(a) => *all.entry(*a).or_default() += 1,
            Expr::Bin(Bin::Sub, _, a, b) if matches!((plain(a), b.as_const()), (Expr::Addr(_), Some(1..=LONGEST))) => {
                if let (Expr::Addr(a), Some(by)) = (plain(a), b.as_const()) {
                    distances.push((*a, a.saturating_sub(by)));
                }
            }
            Expr::Bin(Bin::Eq | Bin::Ne | Bin::ULt | Bin::ULe | Bin::SLt | Bin::SLe | Bin::Sub, _, a, b) | Expr::Flags { op: FlagOp::Sub, a, b, .. } => {
                let mut note = |a: u64| *compared.entry(a).or_default() += 1;
                addresses(a, &mut note);
                addresses(b, &mut note);
            }
            _ => {}
        })
    });
    let image = &program.image;
    let mut out = BTreeMap::new();
    if compared.is_empty() || !image.told.lengths.is_empty() {
        return out;
    }
    // Where the text that starts at an address ends.
    let end = |a: u64| {
        let plain = program.object_containing(a).is_none() && !image.texts.contains_key(&a);
        string_at(image, a).filter(|_| plain).map(|_| a + image.bytes_at(a).iter().take(LONGEST as usize).take_while(|b| **b != 0).count() as u64)
    };
    // A loop that goes back stops at the start, known by its distance.
    let starts: Vec<u64> = distances.iter().filter(|(from, to)| end(*to).is_some_and(|e| e >= *from)).map(|d| d.1).collect();
    starts.iter().for_each(|a| {
        all.entry(*a).or_default();
        compared.entry(*a).or_default();
    });
    let ends: BTreeMap<u64, u64> = all.keys().filter_map(|a| Some((*a, end(*a)?))).collect();
    for (&a, &times) in &compared {
        let before = |more: u64| ends.range(a.saturating_sub(LONGEST)..a).find(|(_, e)| a <= **e + more).map(|b| *b.0);
        let own = ends.get(&a).is_some_and(|e| all.range(a..=*e).nth(1).is_some()).then_some(a);
        // After the zero that ends the text is the next one, which is shown as
        // itself when the code does more than compare its address.
        let only = all.get(&a).is_some_and(|n| *n <= times);
        let start = before(0).or(own).or_else(|| before(1).filter(|_| only));
        let Some(start) = start else { continue };
        let inside = all.keys().copied().filter(|b| *b > start && (*b <= ends[&start] || *b == a));
        for b in inside {
            let doubt = own != Some(start);
            out.entry(b).and_modify(|known: &mut (u64, bool)| known.1 &= doubt).or_insert((start, doubt));
        }
    }
    out
}

/// What is under the conversions.
fn plain(e: &Expr) -> &Expr {
    if let Expr::Cast(_, _, _, x) = e { plain(x) } else { e }
}

/// The addresses that take part in a calculation.
fn addresses(e: &Expr, out: &mut dyn FnMut(u64)) {
    match e {
        Expr::Addr(a) => out(*a),
        Expr::Bin(Bin::Add | Bin::Sub, _, a, b) => {
            addresses(a, out);
            addresses(b, out);
        }
        Expr::Cast(_, _, _, a) => addresses(a, out),
        _ => {}
    }
}
