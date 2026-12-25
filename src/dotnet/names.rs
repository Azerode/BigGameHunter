//! Names of the local variables. A program does not contain them: compilers
//! write them in a PDB file, which can also be inside the program. The recent
//! kind has the same tables as programs, and the older one is that of Windows.

use super::tables::{self, Tables};
use crate::image::Image;
use crate::symbols::{managed_locals, ManagedLocal, PDB};
use std::collections::BTreeMap;

/// Key of the recent kind in the symbols of an image.
pub const PORTABLE: &str = "portable pdb";

/// A name, and the part of the method where a slot has it.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalName {
    pub slot: usize,
    pub start: u32,
    pub end: u32,
    pub name: String,
}

/// The number that a program shares with a file of the recent kind.
pub fn build(bytes: &[u8]) -> Option<Vec<u8>> {
    Some(Tables::load(bytes)?.id.get(..16)?.to_vec())
}

/// Whether these symbols say something about .NET code.
pub fn known(image: &Image) -> bool {
    image.debug.contains_key(PORTABLE) || image.debug.contains_key(PDB)
}

/// The names of the variables of each method, by the row of the method.
pub fn load(image: &Image) -> BTreeMap<u32, Vec<LocalName>> {
    let all = match (image.debug.get(PORTABLE), image.debug.get(PDB)) {
        (Some(bytes), _) => portable(bytes),
        (None, Some(bytes)) => managed_locals(bytes),
        (None, None) => Vec::new(),
    };
    let mut out: BTreeMap<u32, Vec<LocalName>> = BTreeMap::new();
    // Names that no one could write are those of the compiler.
    for l in all.into_iter().filter(|l| is_written(&l.name)) {
        out.entry(l.method).or_default().push(LocalName { slot: l.slot as usize, start: l.start, end: l.end, name: l.name });
    }
    out
}

fn is_written(name: &str) -> bool {
    name.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_') && name.chars().all(|c| c.is_alphanumeric() || c == '_')
}

fn portable(bytes: &[u8]) -> Vec<ManagedLocal> {
    let Some(t) = Tables::load(bytes) else { return Vec::new() };
    let mut out = Vec::new();
    for scope in 1..=t.count(tables::LOCAL_SCOPE) {
        let cell = |column| t.cell(tables::LOCAL_SCOPE, scope, column);
        let (method, start) = (cell(0), cell(4));
        let end = start.saturating_add(cell(5));
        // Damaged files could give the same variables to every scope.
        let variables = t.run(tables::LOCAL_SCOPE, scope, 2, tables::LOCAL_VARIABLE).take(1 << 16);
        for v in variables {
            // A debugger does not show those that the compiler added.
            if t.cell(tables::LOCAL_VARIABLE, v, 0) & 1 == 0 {
                out.push(ManagedLocal { method, slot: t.cell(tables::LOCAL_VARIABLE, v, 1), start, end, name: t.text(tables::LOCAL_VARIABLE, v, 2) });
            }
        }
        if out.len() > MOST {
            break;
        }
    }
    out
}

/// No program has more variables than this.
const MOST: usize = 1 << 22;
