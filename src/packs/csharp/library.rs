//! What the application knows about the libraries of .NET. A program only has
//! the names that it uses: not those of the values of an enumeration, nor
//! whether a method only writes to an address that it receives.

use crate::dotnet::signature::{Type, TypeId};
use crate::dotnet::{Assembly, MethodRef};
use std::collections::HashMap;
use std::sync::OnceLock;

/// Written by `examples/dotnet_library.rs`.
const LIBRARY: &str = include_str!("library.txt");

struct Entry {
    kind: &'static str,
    /// Values of an enumeration, or methods with special parameters.
    more: &'static str,
}

#[derive(Default)]
struct Library {
    /// By namespace and name, with a space between them.
    types: HashMap<String, Entry>,
    /// Namespaces of each name.
    spaces: HashMap<&'static str, Vec<&'static str>>,
}

fn library() -> &'static Library {
    static READ: OnceLock<Library> = OnceLock::new();
    READ.get_or_init(|| {
        let mut out = Library::default();
        let mut space = "";
        for line in LIBRARY.lines() {
            if let Some(s) = line.strip_prefix("# ") {
                space = s;
                continue;
            }
            let mut words = line.splitn(3, ' ');
            let (Some(kind), Some(name)) = (words.next(), words.next()) else { continue };
            out.types.insert(format!("{space} {name}"), Entry { kind, more: words.next().unwrap_or("") });
            if !name.contains('.') {
                out.spaces.entry(name).or_default().push(space);
            }
        }
        out
    })
}

/// The namespace of a type, and its name with those around it.
fn full_name(a: &Assembly, id: TypeId) -> (String, String) {
    let (space, name, outer) = a.names_of(id);
    match outer {
        Some(o) => {
            let (space, around) = full_name(a, o);
            (space, format!("{around}.{name}"))
        }
        None => (space.to_string(), name.to_string()),
    }
}

fn find(a: &Assembly, t: &Type) -> Option<&'static Entry> {
    let simple = match t {
        Type::I1 => "SByte",
        Type::U1 => "Byte",
        Type::I2 => "Int16",
        Type::U2 => "UInt16",
        Type::I4 => "Int32",
        Type::U4 => "UInt32",
        Type::I8 => "Int64",
        Type::U8 => "UInt64",
        Type::R4 => "Single",
        Type::R8 => "Double",
        Type::Char => "Char",
        Type::Bool => "Boolean",
        Type::I => "IntPtr",
        Type::U => "UIntPtr",
        Type::Text => "String",
        _ => "",
    };
    if !simple.is_empty() {
        return library().types.get(&format!("System {simple}"));
    }
    let Type::Named(id @ TypeId::Library(_), _) = t else { return None };
    let (space, name) = full_name(a, *id);
    library().types.get(&format!("{space} {name}"))
}

/// The namespaces of .NET that have a type of this name.
pub fn spaces(name: &str) -> &'static [&'static str] {
    library().spaces.get(name).map_or(&[], |s| s)
}

/// `class`, `struct`, `interface`, `delegate`, `enum` or `flags`.
pub fn kind(a: &Assembly, t: &Type) -> Option<&'static str> {
    find(a, t).map(|e| e.kind)
}

/// The values of an enumeration, and whether they can be combined.
pub fn constants(a: &Assembly, t: &Type) -> Option<(Vec<(i64, &'static str)>, bool)> {
    let e = find(a, t).filter(|e| matches!(e.kind, "enum" | "flags"))?;
    let mut next = 0i64;
    let list = e.more.split(' ').filter(|w| !w.is_empty()).map(|w| {
        let (name, value) = w.split_once('=').map_or((w, next), |(n, v)| (n, v.parse().unwrap_or(next)));
        next = value.wrapping_add(1);
        (value, name)
    });
    Some((list.collect(), e.kind == "flags"))
}

/// The names of a value of an enumeration, one after the other when it is a
/// combination.
pub fn named(a: &Assembly, t: &Type, value: i64) -> Option<String> {
    let (all, flags) = constants(a, t)?;
    if let Some((_, name)) = all.iter().find(|c| c.0 == value) {
        return Some(name.to_string());
    }
    let mut left = value;
    let mut names = Vec::new();
    let mut parts: Vec<&(i64, &str)> = all.iter().filter(|c| flags && c.0 > 0).collect();
    parts.sort_by_key(|c| std::cmp::Reverse(c.0));
    for (n, name) in parts {
        if left & n == *n {
            left &= !n;
            names.push(*name);
        }
    }
    names.reverse();
    (left == 0 && !names.is_empty()).then(|| names.join(", "))
}

/// `out` or `in`, when a method of .NET receives an address in this way.
pub fn mode(a: &Assembly, method: &MethodRef, index: usize) -> Option<&'static str> {
    let start = format!("{}/{}:", method.name, method.signature.params.len());
    let given = find(a, &method.owner)?.more.split(' ').find_map(|w| w.strip_prefix(start.as_str()))?;
    given.split(':').find_map(|p| match p.split_at_checked(1)? {
        ("o", n) if n.parse() == Ok(index) => Some("out "),
        ("i", n) if n.parse() == Ok(index) => Some("in "),
        _ => None,
    })
}

/// Whether a type of .NET has a word about one of its methods.
fn says(a: &Assembly, t: &Type, word: &str, name: &str) -> bool {
    find(a, t).is_some_and(|e| e.more.split(' ').any(|w| w.strip_prefix(word) == Some(name)))
}

/// Whether a method of .NET can be called as if its first argument had it.
pub fn extends(a: &Assembly, m: &MethodRef) -> bool {
    says(a, &m.owner, "this:", &m.name)
}

/// Whether a type of .NET has its own method with the name of an extension.
pub fn hides(a: &Assembly, t: &Type, name: &str) -> bool {
    says(a, t, "own:", name)
}

/// What `foreach` gives for a type of .NET. Pairs are only known when they are
/// among some types.
pub fn item(a: &Assembly, t: &Type, among: &[Type]) -> Option<Type> {
    let given = find(a, t)?.more.split(' ').find_map(|w| w.strip_prefix("each:"))?;
    let args: Vec<Type> = given.chars().filter_map(|c| t.generic_args().get(c.to_digit(10)? as usize).cloned()).collect();
    match &args[..] {
        [one] => Some(one.clone()),
        [_, _] => among.iter().find(|p| p.generic_args() == args && matches!(p, Type::Named(id, _) if a.names_of(*id).1 == "KeyValuePair`2")).cloned(),
        _ => None,
    }
}
