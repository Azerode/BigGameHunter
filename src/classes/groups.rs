//! The functions of the program by class, or by type or part of the source for
//! the languages that have those instead.

use super::text;
use crate::model::Program;
use crate::packs::Owner;
use std::collections::{BTreeMap, BTreeSet, HashSet};

#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    /// As the author wrote it.
    pub name: String,
    /// What the names of its functions start with.
    pub short: String,
    /// What it is based on, in words.
    pub about: Option<String>,
    /// Addresses of its functions: those that create objects first.
    pub members: Vec<u64>,
}

/// The class that a type in a declaration leads to.
fn bare(of: &str) -> &str {
    let mut of = of.trim();
    while let Some(shorter) = of.strip_suffix(['&', '*']).or_else(|| of.strip_suffix(" const")).or_else(|| of.strip_prefix("const ")) {
        of = shorter.trim();
    }
    of
}

/// The classes that have functions, by name.
pub fn groups(program: &Program) -> Vec<Group> {
    let classes = &program.classes;
    let mut known: HashSet<String> = classes.list.iter().map(|c| c.name.clone()).collect();
    let mut found: Vec<(u64, Owner)> = Vec::new();
    for f in program.functions.values().filter(|f| f.forwards.is_none()) {
        let symbol = program.raw_name(f.addr);
        if let Some(owner) = symbol.and_then(|s| program.pack.owner(s)) {
            if owner.sure {
                known.insert(owner.name.clone());
            }
            found.push((f.addr, owner));
        } else if let Some(m) = classes.methods.get(&f.addr) {
            let class = &classes.list[m.class];
            found.push((f.addr, Owner { name: class.name.clone(), short: class.short.clone(), sure: true }));
        } else if let Some(part) = program.outline.as_ref().and_then(|o| o.owner(f.addr)) {
            found.push((f.addr, Owner { name: part.to_string(), short: crate::model::identifier(part), sure: true }));
        }
        // A namespace is not the type of a parameter.
        let declared = symbol.and_then(|s| program.pack.declared_types(s));
        known.extend(declared.iter().flat_map(|d| &d.params).map(|p| bare(p).to_string()));
    }
    let mut out: BTreeMap<String, (String, BTreeSet<(u8, u64)>)> = BTreeMap::new();
    for (addr, owner) in found.into_iter().filter(|(_, o)| o.sure || known.contains(&o.name)) {
        let name = &program.functions[&addr].name;
        let own = name.strip_prefix(&owner.short).unwrap_or(name);
        let rank = ["_constructor", "_destructor", "_delete"].iter().position(|w| own.starts_with(w)).unwrap_or(3) as u8;
        out.entry(owner.name).or_insert_with(|| (owner.short, BTreeSet::new())).1.insert((rank, addr));
    }
    let headings = text::headings(program);
    let group = |(name, (short, members)): (String, (String, BTreeSet<(u8, u64)>))| {
        let about = headings.get(name.as_str()).cloned();
        Group { short, about, members: members.into_iter().map(|m| m.1).collect(), name }
    };
    out.into_iter().map(group).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_type_leads_to_its_class() {
        for of in ["Shape", "Shape&", "Shape const&", "const Shape *", "Shape const* const"] {
            assert_eq!(bare(of), "Shape", "{of}");
        }
    }
}
