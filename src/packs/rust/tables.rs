//! The tables that lead from `dyn Trait` to the methods of a type: what gives
//! back the memory of the value, its size, its alignment, then the methods.

use super::names;
use crate::ctype::CType;
use crate::image::{Image, Types};
use crate::model::identifier;
use crate::symbols::{Field, Record, Variable};
use std::collections::{BTreeMap, BTreeSet};

/// Words before the first method.
const HEAD: u64 = 3;

/// Most methods of a trait.
const MOST: u64 = 200;

/// The structure of a table whose trait has no name.
const ANY: &str = "trait_methods";

/// A table, and the functions that it has. A place can be empty, or lead to the
/// table of another trait.
struct Table {
    addr: u64,
    drop: u64,
    methods: Vec<Option<u64>>,
}

/// Reads the table at an address. The next one starts at `limit`.
fn read(image: &Image, addr: u64, limit: u64) -> Option<Table> {
    let word = u64::from(image.abi.word());
    if addr % word != 0 || image.section_at(addr).is_none_or(|s| s.exec) {
        return None;
    }
    let slot = |n: u64| image.read_uint(addr + n * word, word);
    let (drop, size, alignment) = (slot(0)?, slot(1)?, slot(2)?);
    let sizes = alignment.is_power_of_two() && alignment <= 1 << 16 && size % alignment == 0 && size <= 1 << 32;
    if !sizes || drop != 0 && !image.is_code(drop) {
        return None;
    }
    let mut methods = Vec::new();
    for n in HEAD..(HEAD + MOST).min(limit.saturating_sub(addr) / word) {
        let Some(value) = slot(n).filter(|v| *v == 0 || image.is_address(addr + n * word, *v)) else { break };
        methods.push(Some(value).filter(|v| image.is_code(*v)));
    }
    let count = methods.iter().rposition(Option::is_some)? + 1;
    methods.truncate(count);
    Some(Table { addr, drop, methods })
}

/// The trait of a table, from the names of its methods. Those of the traits that
/// it needs come first, and some can be the same for every type.
fn of_trait(t: &Table, named: &BTreeMap<u64, Option<String>>) -> Option<String> {
    let known = t.methods.iter().rev().flatten().filter_map(|m| named.get(m)?.as_deref());
    known.filter_map(names::trait_name).next()
}

/// The type that a table is for.
fn for_type(t: &Table, named: &BTreeMap<u64, Option<String>>) -> Option<String> {
    let name = |a: &u64| named.get(a)?.as_deref();
    let own = t.methods.iter().rev().flatten().filter_map(name).find_map(names::own_type);
    own.or_else(|| names::dropped_type(name(&t.drop)?))
}

/// Finds the tables among the addresses that the program uses.
pub fn find(image: &Image, starts: &BTreeSet<u64>, named: &BTreeMap<u64, Option<String>>) -> Types {
    let ends = starts.iter().skip(1).copied().chain([u64::MAX]);
    let tables = starts.iter().zip(ends).filter_map(|(a, end)| read(image, *a, end));
    let mut groups: BTreeMap<Option<String>, BTreeMap<usize, Vec<Table>>> = BTreeMap::new();
    for t in tables {
        groups.entry(of_trait(&t, named)).or_default().entry(t.methods.len()).or_default().push(t);
    }
    let mut out = Types::default();
    let word = u64::from(image.abi.word());
    let mut most: Option<&Table> = None;
    for (of, sizes) in &groups {
        let name = of.as_ref().map_or(ANY.to_string(), |of| format!("{of}_methods"));
        let usual = sizes.iter().max_by_key(|s| s.1.len()).map(|s| *s.0);
        for (count, tables) in sizes {
            let Some(first) = tables.first() else { continue };
            // Functions that serve several types can hide the trait: those of
            // another length are apart.
            let record = if Some(*count) == usual && of.is_some() { name.clone() } else { format!("{name}_{count}") };
            out.records.insert(record.clone(), describe(first, of.as_ref().map(|_| named), word));
            for t in tables {
                let name = match (for_type(t, named), of) {
                    (Some(own), Some(of)) => format!("{own}_as_{of}"),
                    (None, Some(of)) => format!("{of}_table"),
                    (own, None) => format!("{}methods_{:x}", own.map_or(String::new(), |o| o + "_"), t.addr),
                };
                out.variables.insert(t.addr, Variable { name, t: CType::Record(record.clone()) });
            }
            most = most.filter(|m| m.methods.len() >= *count).or(Some(first));
        }
    }
    if let Some(t) = most {
        out.records.insert(ANY.to_string(), describe(t, None, word));
        out.table = Some(ANY.to_string());
    }
    out
}

/// The structure of a table. The methods only have their names when the trait is
/// known.
fn describe(t: &Table, named: Option<&BTreeMap<u64, Option<String>>>, word: u64) -> Record {
    let number = || CType::Int(word as u8, false);
    let method = |result| CType::Method(Box::new(result));
    let mut fields: Vec<(String, CType)> = vec![("drop".into(), method(CType::Void)), ("size".into(), number()), ("alignment".into(), number())];
    for (n, m) in t.methods.iter().enumerate() {
        let known = m.and_then(|m| named?.get(&m)?.as_deref()).and_then(|full| names::parts(full).pop());
        let mut name = known.map_or_else(|| format!("method{}", n + 1), |k| identifier(&k));
        if fields.iter().any(|f| f.0 == name) {
            name = format!("{name}_{}", n + 1);
        }
        fields.push((name, method(CType::Int(word as u8, true))));
    }
    let size = word * fields.len() as u64;
    let fields = fields.into_iter().zip(0..).map(|((name, t), n)| Field { name, offset: n * word, t, bits: None }).collect();
    Record { union: false, size, fields }
}
