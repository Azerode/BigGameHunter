//! What a decision of the user changes. A new name or a comment leaves the
//! analysis of the functions as it was: only the text has to be written again.

use crate::decompile::pairs;
use crate::model::{Function, Program};
use crate::symbols::{FunctionSymbols, Variable};

/// Whether two readings of one program only differ by the names of its functions
/// and variables, and by what is not in the code, such as comments.
pub fn only_names(old: &Program, new: &Program) -> bool {
    old.project.program == new.project.program
        && old.project.structures == new.project.structures
        && old.pack.manifest().name == new.pack.manifest().name
        && same_places(old, new)
        && same_types(old, new)
}

/// The same functions and variables, at the same places.
fn same_places(old: &Program, new: &Program) -> bool {
    let sizes = |p: &Program| p.objects.iter().map(|(a, o)| (*a, o.1)).collect::<Vec<_>>();
    old.functions.len() == new.functions.len()
        && old.functions.values().zip(new.functions.values()).all(|(a, b)| same_function(old, new, a, b))
        && sizes(old) == sizes(new)
}

fn same_function(old: &Program, new: &Program, a: &Function, b: &Function) -> bool {
    a.addr == b.addr
        && a.library == b.library
        && a.forwards == b.forwards
        && a.returns == b.returns
        && a.code.keys().eq(b.code.keys())
        && old.is_declared(a.addr) == new.is_declared(b.addr)
        && (a.name == b.name || says_nothing(old, &a.name) && says_nothing(new, &b.name))
}

/// Whether a function with this name is read like any other one. The name of a
/// function of a library tells what it receives, or that it never returns.
fn says_nothing(p: &Program, name: &str) -> bool {
    let (pack, image) = (p.pack, &p.image);
    !pack.never_returns(name)
        && !pack.is_runtime(name)
        && !name.contains("_constprop_")
        && pairs::support_function(name).is_none()
        && pack.role(name, image).is_none()
        && pack.prototype(name, image).is_none()
        && pack.readable(name).is_none()
}

fn same_types(old: &Program, new: &Program) -> bool {
    let (a, b) = (&old.symbols, &new.symbols);
    a.records == b.records
        && a.functions.len() == b.functions.len()
        && a.functions.iter().zip(&b.functions).all(|((x, f), (y, g))| x == y && same_declaration(f, g))
        && a.variables.len() == b.variables.len()
        && a.variables.iter().zip(&b.variables).all(|((x, v), (y, w))| x == y && v.t == w.t)
}

fn same_declaration(a: &FunctionSymbols, b: &FunctionSymbols) -> bool {
    let types = |all: &[Variable]| all.iter().map(|v| v.t.clone()).collect::<Vec<_>>();
    let places = |f: &FunctionSymbols| f.locals.iter().map(|l| (l.t.clone(), l.base, l.offset)).collect::<Vec<_>>();
    a.result == b.result
        && types(&a.params) == types(&b.params)
        && a.outputs.as_deref().map(types) == b.outputs.as_deref().map(types)
        && a.groups == b.groups
        && (a.variadic, a.changed) == (b.variadic, b.changed)
        && places(a) == places(b)
}
