//! Writes `new` and `delete` in place of the calls that they are made of: one
//! for the memory, and one for the constructor or the destructor.

use super::ir::*;
use super::tries::{called, maker};
use super::Context;
use crate::classes::Kind;
use crate::ctype::CType;
use crate::packs::Memory;

/// Runs once the variables are final.
pub fn find(cx: &Context, func: &mut Func) {
    // What the compiler writes for `delete` cannot use it.
    let deleter = cx.program.classes.methods.get(&func.addr).is_some_and(|m| m.kind == Kind::Deleter);
    for b in &mut func.blocks {
        creations(cx, &mut b.stmts);
        if !deleter {
            deletions(cx, &mut b.stmts);
        }
    }
}

/// Whether a call takes or gives back memory for one object.
fn memory(cx: &Context, e: &Expr, wanted: Memory) -> bool {
    called(cx, e).is_some_and(|n| cx.program.pack.memory(&n) == Some(wanted))
}

/// Whether a call reaches the `new` that compilers of Microsoft copy into each
/// program, without its name: a small function that asks `malloc`.
fn asks_for_memory(cx: &Context, e: &Expr) -> bool {
    const LONGEST: usize = 40;
    let Expr::Call(c) = e else { return false };
    let Callee::Address(mut at) = c.callee else { return false };
    if c.args.len() != 1 || cx.program.classes.list.is_empty() {
        return false;
    }
    // It can be behind a jump.
    for _ in 0..2 {
        let Some(f) = cx.program.functions.get(&at).filter(|f| f.code.len() <= LONGEST) else { return false };
        let mut only = f.instructions();
        match (only.next(), only.next()) {
            (Some(i), None) if i.name == "jmp" && i.target().is_some() => at = i.target().unwrap_or(at),
            _ => {
                return f.instructions().filter(|i| matches!(i.name, "call" | "jmp")).any(|i| {
                    let known = i.target().and_then(|t| cx.program.functions.get(&t)?.forwards.clone());
                    known.or_else(|| super::build::called_import(cx, i)).is_some_and(|n| n == "malloc")
                })
            }
        }
    }
    false
}

fn mentions(s: &Stmt, v: VarId) -> bool {
    matches!(s, Stmt::Assign(to, ..) if *to == v) || s.exprs().into_iter().any(|e| e.any(&mut |e| matches!(e, Expr::Var(x) if *x == v)))
}

fn call_of(s: &Stmt) -> Option<&Call> {
    match s {
        Stmt::Assign(_, Expr::Call(c), _) | Stmt::Eval(Expr::Call(c), _) => Some(c),
        _ => None,
    }
}

/// An expression for the reader. The calls that it stands for stay inside, so
/// that the lists of calls have them.
fn made(callee: Callee, args: Vec<Expr>, site: u64, size: u8, result: Option<CType>) -> Expr {
    Expr::Call(Box::new(Call { site, callee, args, types: Vec::new(), guessed_from: usize::MAX, size, float: false, result }))
}

/// `v = operator_new(16); Dog_constructor(v, 3);` is `v = new Dog(3);`.
fn creations(cx: &Context, stmts: &mut Vec<Stmt>) {
    let mut at = 0;
    while at < stmts.len() {
        at += 1;
        let Stmt::Assign(v, taken, from) = &stmts[at - 1] else { continue };
        let (v, size) = (*v, cx.program.image.abi.word());
        if !memory(cx, taken, Memory::Take) && !asks_for_memory(cx, taken) {
            continue;
        }
        // What the constructor receives can be computed in between.
        let Some(next) = (at..stmts.len()).find(|i| mentions(&stmts[*i], v)) else { continue };
        let Some(call) = call_of(&stmts[next]).filter(|c| c.args.first() == Some(&Expr::Var(v))) else { continue };
        let again = call.args[1..].iter().any(|a| a.any(&mut |e| matches!(e, Expr::Var(x) if *x == v)));
        let Some(class) = maker(cx, &Expr::Call(Box::new(call.clone()))).filter(|_| !again) else { continue };
        // The constructor of a class based on it, copied here, starts with this
        // one, then puts its own table.
        let table = |s: &Stmt| matches!(s, Stmt::Store { addr: Expr::Var(x), value: Expr::Addr(_), .. } if *x == v);
        if stmts[next + 1..].iter().any(table) {
            continue;
        }
        let known = match call.callee {
            Callee::Address(a) => cx.program.classes.methods.get(&a).filter(|_| cx.shows_objects()).map(|m| cx.program.classes.structure(m.class).pointer()),
            _ => None,
        };
        let from = from.clone().with(&stmts[next].origins());
        let mut inner = call.clone();
        inner.args[0] = taken.clone();
        let site = inner.site;
        let new = made(Callee::New(class), vec![Expr::Call(Box::new(inner))], site, size, known.or_else(|| Some(CType::Void.pointer())));
        // Some constructors give the object back.
        let copy = if let Stmt::Assign(to, ..) = &stmts[next] { Some(*to).filter(|to| *to != v) } else { None };
        stmts[next] = Stmt::Assign(v, new, from.clone());
        if let Some(to) = copy {
            stmts.insert(next + 1, Stmt::Assign(to, Expr::Var(v), from));
        }
        stmts.remove(at - 1);
        at -= 1;
    }
}

/// Those of the virtual destructors, which also give the memory back, and
/// `Dog_destructor(v); operator_delete(v);`.
fn deletions(cx: &Context, stmts: &mut Vec<Stmt>) {
    let classes = &cx.program.classes;
    let kind = |c: &Call| match &c.callee {
        Callee::Address(a) => classes.methods.get(a).map(|m| m.kind),
        Callee::Pointer(_) => {
            let all: Vec<Kind> = classes.reached(cx.family(c.site)?).iter().filter_map(|a| classes.methods.get(a)).map(|m| m.kind).collect();
            all.first().copied().filter(|k| all.iter().all(|other| other == k))
        }
        _ => None,
    };
    let mut at = 0;
    while at < stmts.len() {
        at += 1;
        let Stmt::Eval(Expr::Call(call), from) = &stmts[at - 1] else { continue };
        let Some(object) = call.args.first().filter(|o| !o.has_call()) else { continue };
        match kind(call) {
            // Those of Microsoft can also be asked to keep the memory.
            Some(Kind::Deleter) if call.args.len() == 1 || call.args.len() == 2 && call.args[1].as_const() == Some(1) => {
                let args = vec![object.clone(), Expr::Call(call.clone())];
                stmts[at - 1] = Stmt::Eval(made(Callee::Delete, args, call.site, 0, None), from.clone());
            }
            Some(Kind::Destructor) => {
                let Some(Stmt::Eval(gives @ Expr::Call(second), also)) = stmts.get(at) else { continue };
                if !memory(cx, gives, Memory::Give) || second.args.first() != Some(object) {
                    continue;
                }
                let args = vec![object.clone(), Expr::Call(call.clone()), gives.clone()];
                stmts[at - 1] = Stmt::Eval(made(Callee::Delete, args, call.site, 0, None), from.clone().with(also));
                stmts.remove(at);
            }
            _ => {}
        }
    }
}
