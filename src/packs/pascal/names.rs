//! Symbols of Free Pascal: `P$SHOP$_$TCOUNTER_$__$$_NEXT$LONGINT$$LONGINT` is
//! `shop.tcounter.next(longint): longint`. The capitals of the
//! source are lost, except in the names of classes, which their tables have.

use crate::image::{Held, Received};
use crate::packs::Owner;
use std::collections::HashMap;

/// Before the name of a program. The one of a unit is alone.
const PROGRAM: &str = "P$";

/// Between where something is and its name.
const PLACE: &str = "_$$_";

/// Between the unit, the class and the function around another one.
const INSIDE: &str = "$_$";

/// What comes before the names of variables and of tables.
const KINDS: &[(&str, &str)] = &[("U_$", ""), ("TC_$", ""), ("VMT_$", "class "), ("RTTI_$", "type "), ("INIT_$", "type ")];

/// Before the functions that find the object of an interface, and then call its
/// method.
const WRAPPER: &str = "WRPR_$";

/// The code that a unit runs when the program starts and when it ends.
const STEPS: &[(&str, &str)] = &[("INIT$_$", "initialization"), ("FINALIZE$_$", "finalization")];

/// Units of the library that comes with the compiler.
const LIBRARY: &[&str] = &[
    "system", "objpas", "sysutils", "classes", "strutils", "dateutils", "math", "types", "typinfo", "rtlconsts", "sysconst", "variants", "varutils",
    "unix", "baseunix", "unixtype", "unixutil", "linux", "syscall", "termio", "initc", "ctypes", "dynlibs", "windows", "crt", "dos", "keyboard", "mouse",
    "video", "heaptrc", "lineinfo", "exeinfo", "cthreads", "cmem", "cwstring", "fgl", "contnrs", "character", "charset", "unicodedata", "getopts",
    "strings", "errors", "objects", "printer", "sockets", "matrix", "ucomplex", "si_prc", "si_c", "si_c21", "si_dll", "sysinitpas", "sysinitcyg", "sysinitgprof",
];

/// Texts, which functions give back at an address that they receive.
const TEXTS: [&str; 5] = ["ansistring", "unicodestring", "widestring", "shortstring", "rawbytestring"];

/// What a simple type is in C.
fn number(name: &str) -> Option<&'static str> {
    Some(match name {
        "longint" | "smallint" | "shortint" => "int",
        "longword" | "word" | "byte" | "dword" | "cardinal" => "unsigned int",
        "int64" => "long long",
        "qword" => "unsigned long long",
        "boolean" => "bool",
        "char" => "char",
        "double" => "double",
        "single" => "float",
        _ => return None,
    })
}

/// Bytes that the same type takes.
fn number_size(name: &str) -> Option<u8> {
    Some(match name {
        "int" | "unsigned int" | "float" => 4,
        "long long" | "unsigned long long" | "double" => 8,
        "bool" | "char" => 1,
        _ => return None,
    })
}

/// Whether a unit comes with the compiler.
pub fn is_library(unit: &str) -> bool {
    LIBRARY.contains(&unit.to_lowercase().as_str())
}

/// A symbol, once read.
#[derive(Debug, PartialEq)]
pub struct Name {
    /// `class ` or `type ` for the tables that the compiler makes.
    kind: &'static str,
    /// The unit, or the program, then what is around.
    place: Vec<String>,
    name: String,
    params: Vec<String>,
    result: Option<String>,
    /// How many parts of the place there are up to the class that has it.
    class: Option<usize>,
    /// The compiler made it, and the source has nothing for it.
    added: bool,
}

impl Name {
    /// The name in C.
    pub fn short(&self) -> String {
        let kind = self.kind.trim_end();
        let parts = self.place.iter().chain([&self.name]).map(String::as_str);
        parts.chain(Some(kind).filter(|k| !k.is_empty())).collect::<Vec<_>>().join("_")
    }

    /// The name as the author would write it, with the types that the symbol has.
    pub fn full(&self) -> String {
        let mut out = format!("{}{}.{}", self.kind, self.place.join("."), self.name);
        if !self.params.is_empty() {
            out += &format!("({})", self.params.join(", "));
        }
        self.result.iter().for_each(|r| out += &format!(": {r}"));
        out
    }

    /// What the machine code of a method receives after its object, in the form
    /// of C++: a class is always an address. A type of the program that is not a
    /// class also looks like one, and can then take several registers.
    pub fn received(&self) -> Vec<String> {
        let own = self.owner().and_then(|o| o.name.rsplit('.').next().map(str::to_string));
        let result = self.result.as_deref();
        let makes = own.is_some() && result == own.as_deref() && self.name.starts_with("create");
        // Constructors and destructors also receive whether they must ask for
        // the memory, or give it back.
        let mut out = Vec::new();
        if makes || own.is_some() && self.name == "destroy" {
            out.push("long long".to_string());
        } else if let Some(r) = result.filter(|r| number(r).is_none() && Some(*r) != own.as_deref()) {
            // The place for a large result comes first.
            if !TEXTS.contains(&r) {
                return Vec::new();
            }
            out.push("void*".to_string());
        }
        for p in &self.params {
            match (number(p), p.strip_prefix("array_of_")) {
                (Some(c), _) => out.push(c.to_string()),
                // The position of the last element comes next.
                (_, Some(of)) => out.extend([format!("{of}{}", if number(of).is_some() { "*" } else { "**" }), "long long".to_string()]),
                _ if TEXTS.contains(&p.as_str()) || p == "pchar" || p == "pansichar" => out.push("char*".to_string()),
                _ if p == "pointer" => out.push("void*".to_string()),
                _ => out.push(format!("{p}*")),
            }
        }
        out
    }

    /// The registers of the first ones, and of the object, up to a type that is
    /// not known. `is_class` tells for a name.
    pub fn registers(&self, is_class: &dyn Fn(&str) -> bool) -> Vec<Received> {
        let (mut general, mut float) = (0, 0);
        let mut out = Vec::new();
        let object = self.class.map(|_| "void*".to_string());
        for p in object.into_iter().chain(self.received()) {
            let name = p.trim_end_matches('*');
            if name.len() < p.len() && !matches!(name, "void" | "char") && number_size(name).is_none() && !is_class(name) {
                break;
            }
            let is_float = matches!(p.as_str(), "double" | "float");
            let n = if is_float { &mut float } else { &mut general };
            *n += 1;
            // The others are on the stack.
            if *n > if is_float { 8 } else { 6 } {
                break;
            }
            let place = if is_float { Held::Float(*n - 1) } else { Held::General(*n - 1) };
            out.push(Received { place, size: number_size(&p).unwrap_or(8) });
        }
        out
    }

    /// The name alone.
    pub fn own(&self) -> String {
        crate::model::identifier(&self.name)
    }

    /// The class that has the function.
    pub fn owner(&self) -> Option<Owner> {
        let place = self.place.get(..self.class?)?;
        Some(Owner { name: place.join("."), short: place.join("_"), sure: true })
    }

    /// Whether the author surely did not write it.
    pub fn is_library(&self) -> bool {
        self.added || is_library(&self.place[0])
    }
}

/// Symbols only have capitals, and the source can have any. The names of classes
/// were put back as in the source.
pub fn plain(name: &str) -> String {
    let word = |w: &str| {
        let fine = w.contains(|c: char| c.is_ascii_uppercase()) && w.contains(|c: char| c.is_ascii_lowercase());
        if fine { w.to_string() } else { w.to_lowercase() }
    };
    let words = name.split_inclusive(|c: char| !c.is_ascii_alphanumeric());
    words.map(word).collect()
}

/// Puts back the names of classes in a symbol. `known` has them by their name in
/// capitals.
pub fn with_classes(symbol: &str, known: &HashMap<String, String>) -> Option<String> {
    let mut changed = false;
    let mut out = String::with_capacity(symbol.len());
    for part in symbol.split_inclusive(|c: char| !c.is_ascii_alphanumeric()) {
        let word = part.trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
        let class = known.get(word);
        changed |= class.is_some();
        out.push_str(class.map_or(word, String::as_str));
        out.push_str(&part[word.len()..]);
    }
    changed.then_some(out)
}

/// The start of a symbol that is too long: the compiler replaces its end with
/// `$crc` and eight digits.
fn start_of(symbol: &str) -> Option<&str> {
    const DIGITS: usize = 8;
    let (start, end) = symbol.rsplit_once("$crc")?;
    (end.len() == DIGITS && end.bytes().all(|b| b.is_ascii_hexdigit())).then_some(start)
}

/// Reads a symbol. Those of the runtime, such as `fpc_get_output`, are already
/// clear.
pub fn read(symbol: &str) -> Option<Name> {
    if !symbol.is_ascii() || symbol.contains(|c: char| !c.is_ascii_graphic()) {
        return None;
    }
    let (kind, symbol) = KINDS.iter().find_map(|(start, kind)| Some((*kind, symbol.strip_prefix(start)?))).unwrap_or(("", symbol));
    let cut = start_of(symbol);
    let symbol = cut.unwrap_or(symbol);
    if let Some((unit, name)) = STEPS.iter().find_map(|(start, name)| Some((symbol.strip_prefix(start)?, *name))) {
        // Only units have such parts: for a program, the compiler makes empty ones.
        let (unit, added) = unit.strip_prefix(PROGRAM).map_or((unit, false), |program| (program, true));
        let place = vec![plain(unit)];
        return Some(Name { kind, place, name: name.to_string(), params: Vec::new(), result: None, class: None, added });
    }
    let symbol = symbol.strip_prefix(PROGRAM).unwrap_or(symbol);
    let (place, rest) = symbol.rsplit_once(PLACE)?;
    // A function around another one has its parameters too.
    // Only the name of a class ends with this mark.
    let class = place.split(INSIDE).position(|part| part.ends_with("_$_") || part.ends_with("_$__")).map(|i| i + 1);
    let around = |part: &str| plain(part.trim_end_matches("_$_").trim_start_matches("$").split('$').next().unwrap_or_default());
    let place: Vec<String> = place.split(INSIDE).map(around).collect();
    // `$assign$BYTE$$VARIANT` is an operator.
    let rest = rest.strip_prefix('$').unwrap_or(rest);
    let (name, types) = rest.split_once('$').unwrap_or((rest, ""));
    if name.is_empty() || place.iter().any(String::is_empty) {
        return None;
    }
    // `$$` comes before the result, also when there are no parameters.
    let (params, result) = match types.strip_prefix('$') {
        Some(result) => ("", Some(result)),
        None => types.split_once("$$").map_or((types, None), |(p, r)| (p, Some(r))),
    };
    let more = if cut.is_some() { "..." } else { "" };
    let (params, result) = match result {
        Some(result) => (params.to_string(), Some(format!("{result}{more}"))),
        None => (format!("{params}{more}"), None),
    };
    let params = params.split('$').filter(|p| !p.is_empty()).map(plain).collect();
    let result = result.filter(|r| !r.is_empty()).map(|r| plain(&r));
    let added = name.ends_with("_implicit") || symbol.starts_with(WRAPPER);
    Some(Name { kind, place, name: plain(name), params, result, class, added })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn both(symbol: &str) -> (String, String) {
        let name = read(symbol).unwrap_or_else(|| panic!("cannot read {symbol}"));
        (name.short(), name.full())
    }

    #[test]
    fn names_of_the_source() {
        let expected = [
            ("P$SHOP_$$_FIND$TITEMS$ANSISTRING$$LONGINT", "shop_find", "shop.find(titems, ansistring): longint"),
            ("P$SHOP$_$TCOUNTER_$__$$_NEXT$LONGINT$$LONGINT", "shop_tcounter_next", "shop.tcounter.next(longint): longint"),
            ("SYSTEM_$$_PARAMCOUNT$$LONGINT", "system_paramcount", "system.paramcount: longint"),
            ("STOCK$_$OUTER$LONGINT$$LONGINT_$$_INNER", "stock_outer_inner", "stock.outer.inner"),
            ("U_$P$SHOP_$$_ITEMS", "shop_items", "shop.items"),
            ("SHAPES_$$_$plus$POINT$POINT$$POINT", "shapes_plus", "shapes.plus(point, point): point"),
            ("STOCK_$$_SEARCH$ANSISTRING$TIT$crc5A30FEB1", "stock_search", "stock.search(ansistring, tit...)"),
            ("INIT$_$STOCK", "stock_initialization", "stock.initialization"),
            ("P$SHOP$_$TCounter_$__$$_NEXT$TCounter$$LONGINT", "shop_TCounter_next", "shop.TCounter.next(TCounter): longint"),
            // What is around can be too long, and is then only a number.
            ("CLASSES$_$$CRC6543510B_$$_PROCESSBINARY", "classes_crc6543510b_processbinary", "classes.crc6543510b.processbinary"),
            ("VMT_$P$SHOP_$$_TCOUNTER", "shop_tcounter_class", "class shop.tcounter"),
        ];
        for (symbol, short, full) in expected {
            assert_eq!(both(symbol), (short.to_string(), full.to_string()));
        }
    }

    #[test]
    fn methods_belong_to_their_class() {
        let of = |s: &str| read(s).unwrap().owner().map(|o| (o.name, o.short));
        assert_eq!(of("P$SHOP$_$TCOUNTER_$__$$_NEXT$LONGINT$$LONGINT"), Some(("shop.tcounter".into(), "shop_tcounter".into())));
        assert_eq!(of("STOCK$_$OUTER$LONGINT$$LONGINT_$$_INNER"), None);
        assert_eq!(of("P$SHOP_$$_FIND$TITEMS$ANSISTRING$$LONGINT"), None);
    }

    #[test]
    fn other_names_are_refused() {
        for symbol in ["main", "fpc_get_output", "_ZN4shop4findE", "_$$_", "P$_$$_X", "SHOP_$$_", "SHOP_$$_$", "SHOP_$$_é"] {
            assert_eq!(read(symbol), None, "{symbol}");
        }
    }

    #[test]
    fn units_of_the_library() {
        assert!(read("SYSTEM$_$TOBJECT_$__$$_FREE").unwrap().is_library());
        assert!(read("P$SHOP_$$_init_implicit$").unwrap().is_library());
        assert!(!read("P$SHOP_$$_ADD$LONGINT").unwrap().is_library());
    }
}
