//! Structures on the stack that the code first fills with zeros. Compilers do it
//! with several large numbers, each over a few fields, mixed with the first
//! values. The source has one statement, and then the values.

use super::build::NamedSlot;
use super::ir::{Call, Callee, Expr, Func, Origins, Stmt};
use super::Context;
use crate::ctype::CType;
use crate::symbols::{Record, Symbols};

/// What a statement writes at a fixed place of the stack.
struct Written {
    start: i64,
    end: i64,
    zero: bool,
}

fn written(s: &Stmt) -> Option<Written> {
    match s {
        Stmt::Store { addr: Expr::Stack(start), size, value, .. } => Some(Written { start: *start, end: start.saturating_add(i64::from(*size)), zero: value.is_const(0) }),
        Stmt::Eval(Expr::Call(c), _) => match (&c.callee, &c.args[..]) {
            (Callee::Import(name), [Expr::Stack(start), Expr::Const(0, _), Expr::Const(bytes, _)]) if name.starts_with("bgh_fill") || name == "memset" => {
                let end = start.checked_add(i64::try_from(*bytes).ok()?)?;
                Some(Written { start: *start, end, zero: true })
            }
            _ => None,
        },
        _ => None,
    }
}

/// Whether a statement can come between the ones that fill a structure.
fn is_apart(s: &Stmt) -> bool {
    match s {
        // Nothing reads the memory, and no address is given.
        Stmt::Assign(_, e, _) => is_simple(e),
        Stmt::Store { addr: Expr::Stack(_), value, .. } => is_simple(value),
        _ => written(s).is_some(),
    }
}

fn is_simple(e: &Expr) -> bool {
    let mut simple = true;
    e.visit(&mut |e| simple &= !matches!(e, Expr::Load { .. } | Expr::Call(_)));
    simple
}

pub fn find(cx: &Context, locals: &[NamedSlot], func: &mut Func) {
    let symbols = &cx.program.symbols;
    let known = |l: &&NamedSlot| matches!(&l.t, CType::Record(n) if symbols.records.contains_key(n));
    for l in locals.iter().filter(known) {
        let CType::Record(name) = &l.t else { continue };
        let record = &symbols.records[name];
        for b in &mut func.blocks {
            fill(l, record, symbols, &mut b.stmts);
        }
    }
}

/// Replaces the zeros of one structure in a list of statements.
fn fill(slot: &NamedSlot, record: &Record, symbols: &Symbols, stmts: &mut Vec<Stmt>) {
    let inside = |w: &Written| slot.start <= w.start && w.end <= slot.end;
    let touches = |w: &Written| w.start < slot.end && slot.start < w.end;
    let Some(first) = stmts.iter().position(|s| written(s).is_some_and(|w| inside(&w))) else { return };
    let run = stmts[first..].iter().take_while(|s| is_apart(s) && written(s).is_none_or(|w| inside(&w) || !touches(&w))).count();
    let all: Vec<(usize, Written)> = (first..first + run).filter_map(|i| Some((i, written(&stmts[i]).filter(|w| inside(w))?))).collect();
    let zeros: Vec<&(usize, Written)> = all.iter().filter(|w| w.1.zero).collect();
    // A zero over a value that came before would be lost.
    let replaced = zeros.iter().any(|z| all.iter().any(|w| !w.1.zero && w.0 < z.0 && w.1.start < z.1.end && z.1.start < w.1.end));
    let size = (slot.end - slot.start) as u64;
    if zeros.is_empty() || replaced || size > 1 << 16 || record.size != size {
        return;
    }
    // Zeros that are each the value of one field already read well.
    let field = |w: &Written| {
        let (at, size) = ((w.start - slot.start) as u64, (w.end - w.start) as u64);
        record.fields.iter().any(|f| f.offset == at && symbols.size(&f.t) == size && !matches!(f.t, CType::Record(_) | CType::Array(..)))
    };
    if zeros.iter().all(|z| field(&z.1)) && zeros.len() < 8 {
        return;
    }
    let mut covered = vec![false; size as usize];
    for w in &all {
        covered[(w.1.start - slot.start) as usize..(w.1.end - slot.start) as usize].fill(true);
    }
    // Nothing needs to write between two fields.
    let used = |i: u64| record.fields.iter().any(|f| (f.offset..f.offset + symbols.size(&f.t).max(1)).contains(&i));
    if covered.iter().enumerate().any(|(i, c)| !c && used(i as u64)) {
        return;
    }
    let mut from = Origins::default();
    for z in &zeros {
        if let Stmt::Store { from: f, .. } | Stmt::Eval(_, f) = &stmts[z.0] {
            from.add(f);
        }
    }
    let gone: Vec<usize> = zeros.iter().map(|z| z.0).collect();
    let args = vec![Expr::Stack(slot.start), Expr::int(0, 4), Expr::int(size, 4)];
    let types = vec![CType::Void.pointer(), CType::Int(4, true), CType::Int(symbols.size(&CType::Function) as u8, false)];
    let call = Call { site: 0, callee: Callee::Import("memset".into()), args, types, guessed_from: usize::MAX, size: 0, float: false, result: None };
    let mut i = 0;
    stmts.retain(|_| {
        i += 1;
        !gone.contains(&(i - 1))
    });
    stmts.insert(first, Stmt::Eval(Expr::Call(Box::new(call)), from));
}
