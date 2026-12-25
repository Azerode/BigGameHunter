// Development aid: writes src/packs/csharp/library.txt from the reference files
// of .NET, which say what each library contains without any code.
//
// cargo run --example dotnet_library -- FILE.dll... > src/packs/csharp/library.txt
use bgh::dotnet::attributes::Value;
use bgh::dotnet::signature::Type;
use bgh::dotnet::{tables, Assembly};
use std::collections::{BTreeMap, BTreeSet};

fn main() {
    // By namespace, then by type: what comes after the name.
    let mut all: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for path in std::env::args().skip(1) {
        let bytes = std::fs::read(&path).expect("readable file");
        let Ok(image) = bgh::image::Image::load(&bytes) else { continue };
        let Ok(a) = Assembly::load(&image) else { continue };
        for (i, t) in a.types.iter().enumerate() {
            if let Some((space, name)) = public_name(&a, i) {
                let kind = match () {
                    _ if a.is_enum(i) => if a.has_attribute(tables::TYPE_DEF, i as u32 + 1, "System", "FlagsAttribute") { "flags" } else { "enum" },
                    _ if a.is_delegate(i) => "delegate",
                    _ if a.is_interface(i) => "interface",
                    _ if a.is_struct(i) => "struct",
                    _ => "class",
                };
                let more = if a.is_enum(i) { constants(&a, i) } else { methods(&a, i) };
                let line = format!("{kind}{more}");
                let list = all.entry(space).or_default().entry(name).or_default();
                if line.len() > list.len() {
                    *list = line;
                }
            }
            let _ = t;
        }
    }
    println!("# What the libraries of .NET 8 contain, for the names that the code of a program does not have.");
    println!("# Written by examples/dotnet_library.rs from the reference files of .NET (MIT license).");
    for (space, types) in all {
        println!("# {space}");
        for (name, line) in types {
            let (kind, more) = line.split_once(' ').unwrap_or((&line, ""));
            println!("{}", format!("{kind} {name} {more}").trim_end());
        }
    }
}

/// The namespace and the name of a type that other programs can use.
fn public_name(a: &Assembly, index: usize) -> Option<(String, String)> {
    let t = &a.types[index];
    match (t.flags & 7, t.outer) {
        (1, None) => Some((t.space.clone(), t.name.clone())),
        (2 | 4 | 7, Some(o)) => public_name(a, o).map(|(space, name)| (space, format!("{name}.{}", t.name))),
        _ => None,
    }
}

/// The names of an enumeration. A value that follows the last one is left out.
fn constants(a: &Assembly, index: usize) -> String {
    let mut out = String::new();
    let mut next = 0;
    for f in a.types[index].fields.clone() {
        let Some(Value::Int(n, _)) = a.constant_value(tables::FIELD, f as u32 + 1) else { continue };
        out.push(' ');
        out.push_str(&a.fields[f].name);
        if n != next {
            out.push_str(&format!("={n}"));
        }
        next = n.wrapping_add(1);
    }
    out
}

/// Methods with `out` and `in` parameters: name, number of parameters, and
/// those that are special.
fn methods(a: &Assembly, index: usize) -> String {
    let mut out = BTreeSet::new();
    for m in a.types[index].methods.clone().map(|m| &a.methods[m]).filter(|m| matches!(m.flags & 7, 4..=6)) {
        let mut special = String::new();
        for (i, p) in m.params.iter().enumerate() {
            let is_ref = m.signature.params.get(i).is_some_and(|t| matches!(t, Type::Ref(_)));
            match p.flags & 3 {
                2 if is_ref => special.push_str(&format!(":o{i}")),
                1 if is_ref => special.push_str(&format!(":i{i}")),
                _ => {}
            }
        }
        if !special.is_empty() {
            out.insert(format!(" {}/{}{special}", m.name, m.signature.params.len()));
        }
    }
    out.into_iter().collect()
}
