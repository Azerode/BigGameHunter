//! Symbols of Free Pascal: `P$SHOP$_$TCOUNTER_$__$$_NEXT$LONGINT$$LONGINT` is
//! `shop.tcounter.next(longint): longint`. The capitals of the source are lost.

use crate::packs::Owner;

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
    "strings", "objects", "printer", "sockets", "matrix", "ucomplex", "si_prc", "si_c", "si_c21", "si_dll", "sysinitpas", "sysinitcyg", "sysinitgprof",
];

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

    /// The class that has the function.
    pub fn owner(&self) -> Option<Owner> {
        let place = self.place.get(..self.class?)?;
        Some(Owner { name: place.join("."), short: place.join("_"), sure: true })
    }

    /// Whether the author surely did not write it.
    pub fn is_library(&self) -> bool {
        self.added || LIBRARY.contains(&self.place[0].as_str())
    }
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
        let place = vec![unit.to_lowercase()];
        return Some(Name { kind, place, name: name.to_string(), params: Vec::new(), result: None, class: None, added });
    }
    let symbol = symbol.strip_prefix(PROGRAM).unwrap_or(symbol);
    let (place, rest) = symbol.rsplit_once(PLACE)?;
    // A function around another one has its parameters too.
    // Only the name of a class ends with this mark.
    let class = place.split(INSIDE).position(|part| part.ends_with("_$_") || part.ends_with("_$__")).map(|i| i + 1);
    let around = |part: &str| part.trim_end_matches("_$_").split('$').next().unwrap_or_default().to_lowercase();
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
    let params = params.split('$').filter(|p| !p.is_empty()).map(str::to_lowercase).collect();
    let result = result.filter(|r| !r.is_empty()).map(|r| r.to_lowercase());
    let added = name.ends_with("_implicit") || symbol.starts_with(WRAPPER);
    Some(Name { kind, place, name: name.to_lowercase(), params, result, class, added })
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
