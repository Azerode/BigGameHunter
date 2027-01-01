//! Structures whose first field tells that they are in fact another one, as with
//! the addresses of networks: functions receive a `struct sockaddr`, and the
//! program fills a `struct sockaddr_in`.

use super::build::{self, NamedSlot, StackObject};
use super::ir::{Expr, Func, Stmt};
use super::Context;
use crate::ctype::CType;
use std::collections::BTreeSet;

pub fn find(cx: &Context, objects: &[StackObject], locals: &mut [NamedSlot], func: &Func) {
    let program = cx.program;
    let mut changed = false;
    for i in 0..locals.len() {
        let CType::Record(name) = &locals[i].t else { continue };
        let Some(first) = first_field(func, locals[i].start, program.symbols.records.get(name).and_then(|r| r.fields.first()).map_or(0, |f| program.symbols.size(&f.t))) else { continue };
        let Some(real) = program.pack.told_by_first(name, first, &program.image) else { continue };
        let Some(record) = program.symbols.records.get(real) else { continue };
        let (start, end) = (locals[i].start, locals[i].start.saturating_add_unsigned(record.size));
        // A larger one must have its whole place.
        let free = end <= locals[i].end || objects.iter().any(|o| o.start == start && o.end >= end) && locals.iter().all(|l| l.start <= start || l.start >= end);
        if free {
            locals[i].t = CType::Record(real.to_string());
            locals[i].end = end;
            changed = true;
        }
    }
    if changed {
        build::number(program, locals);
    }
}

/// The only value that the code writes in the first field, apart from zero.
fn first_field(func: &Func, start: i64, size: u64) -> Option<u64> {
    let mut values = BTreeSet::new();
    for s in func.blocks.iter().flat_map(|b| &b.stmts) {
        if let Stmt::Store { addr: Expr::Stack(at), size: wide, value, .. } = s {
            if *at == start && u64::from(*wide) >= size && (1..8).contains(&size) {
                values.insert(value.as_const()? & ((1 << (8 * size)) - 1));
            }
        }
    }
    values.remove(&0);
    values.first().copied().filter(|_| values.len() == 1)
}
