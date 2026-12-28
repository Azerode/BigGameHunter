//! The functions of the runtime, and the members of the objects that the
//! language has itself.

use crate::ctype::{CType, Prototype};
use crate::image::Image;
use crate::objects::{reference, variant, Action, Class, Meaning, Member, Objects};
use crate::packs::Phrase;
use std::collections::HashMap;
use std::sync::OnceLock;

const RUNTIME: &str = include_str!("runtime.txt");
const CLASSES: &str = include_str!("classes.txt");
/// Imports that are only known by their number start with this.
const NUMBERED: &str = "MSVBVM60_ordinal_";

pub struct Function {
    pub prototype: Prototype,
    /// Name for the reader.
    pub shown: &'static str,
    pub meaning: Option<Meaning>,
    pub phrase: Option<Phrase>,
    /// Parameters that come in registers.
    pub in_registers: usize,
    /// Whether the only one is at the top of the floating point stack.
    pub takes_float: bool,
}

struct Runtime {
    functions: HashMap<&'static str, Function>,
    numbers: HashMap<u32, &'static str>,
}

fn runtime() -> &'static Runtime {
    static TABLE: OnceLock<Runtime> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut all = Runtime { functions: HashMap::new(), numbers: HashMap::new() };
        for line in RUNTIME.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let words: Vec<&'static str> = line.split(' ').collect();
            let [name, number, shown, call, result, params, ref rest @ ..] = words[..] else { panic!("not a function: {line}") };
            let params = types(if params == "-" { "" } else { params });
            let prototype = Prototype { name: name.to_string(), result: value(result), params, variadic: call == "list" };
            let in_registers = if call == "fast" { prototype.params.len().min(2) } else { 0 };
            let phrase = rest.first().and_then(|m| phrase(m));
            all.numbers.insert(number.parse().expect("the number of a function"), name);
            all.functions.insert(name, Function { prototype, shown, meaning: rest.first().filter(|_| phrase.is_none()).map(|m| meaning(m)), phrase, in_registers, takes_float: call == "top" });
        }
        all
    })
}

pub fn function(name: &str) -> Option<&'static Function> {
    runtime().functions.get(name)
}

/// The real name of a function imported by its number.
pub fn numbered(name: &str) -> Option<&'static str> {
    runtime().numbers.get(&name.strip_prefix(NUMBERED)?.parse().ok()?).copied()
}

/// A statement of the source.
fn phrase(text: &str) -> Option<Phrase> {
    let mut parts = text.split(':');
    let kind = parts.next().unwrap_or_default();
    let numbers: Vec<usize> = parts.filter_map(|p| p.parse().ok()).collect();
    Some(match (kind, &numbers[..]) {
        ("each", &[item, list]) => Phrase::Each { item, list, address: false },
        ("each_value", &[item, list]) => Phrase::Each { item, list, address: true },
        ("count", &[counter, first, last, step]) => Phrase::Count { counter, first, last, step },
        ("next", []) => Phrase::Next,
        ("errors", []) => Phrase::Errors,
        ("resume", []) => Phrase::Resume,
        _ => return None,
    })
}

fn meaning(text: &'static str) -> Meaning {
    if let Some(symbol) = text.strip_prefix("op:") {
        return Meaning::Operate { symbol };
    }
    let mut parts = text.split(':');
    let kind = parts.next().unwrap_or_default();
    let numbers: Vec<usize> = parts.map(|p| p.parse().expect("a number")).collect();
    match (kind, &numbers[..]) {
        ("nothing", []) => Meaning::Nothing,
        ("store", &[to, value, size]) => Meaning::Store { to, value, variant: size == 16 },
        ("into", &[to, size]) => Meaning::Into { to, variant: size == 16 },
        ("keep", &[place]) => Meaning::Keep(place),
        ("free", []) => Meaning::Free { list: false },
        ("free", [_]) => Meaning::Free { list: true },
        ("convert", []) => Meaning::Convert,
        ("new", []) => Meaning::New,
        ("create", []) => Meaning::Create,
        ("call", &[object]) => Meaning::Call(object),
        ("put", &[object]) => Meaning::Put(object),
        ("raise", []) => Meaning::Raise,
        ("index", []) => Meaning::Index,
        _ => panic!("not a meaning: {text}"),
    }
}

fn types(list: &str) -> Vec<CType> {
    list.split(',').filter(|t| !t.is_empty()).map(value).collect()
}

pub fn text() -> CType {
    CType::Named("wchar_t".into()).pointer()
}

pub fn value(name: &str) -> CType {
    if let Some(name) = name.strip_suffix('*') {
        return if name == "any" { CType::Void.pointer() } else { value(name).pointer() };
    }
    match name {
        "void" => CType::Void,
        "int" => CType::Int(4, true),
        "short" => CType::Int(2, true),
        "truth" => CType::Truth(2),
        "flag" => CType::Truth(4),
        "byte" => CType::Int(1, false),
        "money" => CType::Int(8, true),
        "float" => CType::Float(4),
        "double" => CType::Float(8),
        "text" => text(),
        "variant" => variant(),
        class => reference(class),
    }
}

/// Reads a constant text: its size in bytes comes before it, and a zero after.
pub fn text_at(image: &Image, addr: u64) -> Option<String> {
    /// The compiler accepts no line so long.
    const LONGEST: u64 = 2000;
    let size = image.read_uint(addr.checked_sub(4)?, 4).filter(|s| s % 2 == 0 && *s <= LONGEST)?;
    let constant = image.is_code(addr) && image.read_uint(addr + size, 2) == Some(0);
    let units: Vec<u16> = image.bytes_at(addr).get(..size as usize)?.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let text = String::from_utf16(&units).ok()?;
    (constant && !text.contains('\0')).then_some(text)
}

/// The objects of the language itself.
pub fn objects() -> Objects {
    let mut all = Objects::default();
    for line in CLASSES.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        if let Some((id, name)) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')?.split_once(' ')) {
            all.identifiers.insert(identifier(id).expect("the identifier of a class"), all.classes.len());
            all.classes.push(Class { name: name.to_string(), ..Class::default() });
            continue;
        }
        let class = all.classes.last_mut().expect("a class first");
        let (place, rest) = line.split_once(' ').expect("a place and a member");
        let place = u32::from_str_radix(place, 16).expect("the place of a member");
        if let Some((name, rest)) = rest.split_once('(') {
            let (params, result) = rest.split_once(')').expect("a list of parameters");
            let result = Some(result.trim()).filter(|r| !r.is_empty()).map(value);
            class.members.insert(place, Member { name: name.to_string(), action: Action::Call, params: types(params), result, direct: false, function: None });
            continue;
        }
        let (name, t) = rest.split_once(' ').expect("a name and a type");
        let (name, index) = match name.split_once('[') {
            Some((name, index)) => (name, types(index.trim_end_matches(']'))),
            None => (name, Vec::new()),
        };
        class.members.insert(place, Member::get(name, index.clone(), value(t)));
        class.members.insert(place + 4, Member::put(name, index, value(t)));
    }
    all.unnamed = all.named("Global");
    all
}

/// Reads an identifier in its usual form, as the programs keep it.
pub fn identifier(text: &str) -> Option<[u8; 16]> {
    let digits: String = text.chars().filter(|c| *c != '-').collect();
    let mut out = [0; 16];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(digits.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    out[..4].reverse();
    out[4..6].reverse();
    out[6..8].reverse();
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_of_functions_is_complete() {
        for (name, f) in &runtime().functions {
            let count = f.prototype.params.len();
            let inside = match f.meaning {
                Some(Meaning::Store { to, value, .. }) => to.max(value) < count,
                Some(Meaning::Into { to, .. } | Meaning::Keep(to)) => to < count,
                Some(Meaning::Call(object) | Meaning::Put(object)) => object + 3 == count,
                Some(Meaning::Create | Meaning::Convert) => count == 2,
                Some(Meaning::New) => count == 1,
                Some(Meaning::Index | Meaning::Raise) => count == 3,
                Some(Meaning::Operate { symbol }) => count == 3 || count == 2 && symbol != "+",
                Some(Meaning::Free { .. }) => count == 1,
                Some(Meaning::Nothing) | None => true,
            };
            assert!(inside, "{name}");
        }
        assert_eq!(numbered("MSVBVM60_ordinal_595"), Some("rtcMsgBox"));
        assert_eq!(numbered("KERNEL32_ordinal_595"), None);
        assert_eq!(function("__vbaStrCopy").map(|f| f.in_registers), Some(2));
    }

    #[test]
    fn members_have_two_places() {
        let all = objects();
        let class = &all.classes[all.named("TextBox").unwrap()];
        assert_eq!((class.members[&0xa0].name.as_str(), class.members[&0xa0].action), ("Text", Action::Get));
        assert_eq!((class.members[&0xa4].name.as_str(), class.members[&0xa4].action), ("Text", Action::Put));
        assert_eq!(identifier("33ad4ed9-6699-11cf-b70c-00aa0060d393").unwrap()[..6], [0xd9, 0x4e, 0xad, 0x33, 0x99, 0x66]);
    }
}
