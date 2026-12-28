//! Names of Go functions, such as `net/http.(*Server).Serve.func1`.

use crate::image::{Made, Maker};
use crate::packs::Owner;
/// First part of the packages of the standard library.
const STANDARD: &[&str] = &[
    "archive", "arena", "bufio", "bytes", "cmp", "compress", "container", "context", "crypto", "database", "debug",
    "embed", "encoding", "errors", "expvar", "flag", "fmt", "go", "hash", "html", "image", "index", "internal", "io", "iter",
    "log", "maps", "math", "mime", "net", "os", "path", "plugin", "reflect", "regexp", "runtime", "simd", "slices", "sort",
    "strconv", "strings", "structs", "sync", "syscall", "testing", "text", "time", "unicode", "unique", "unsafe", "uuid",
    "vendor", "weak",
];

/// The package of a function, with its whole path, and the rest of its name.
pub fn split(name: &str) -> Option<(&str, &str)> {
    // The parameters of a generic function can have paths too.
    let end = name.find(['[', '(']).unwrap_or(name.len());
    let start = name[..end].rfind('/').map_or(0, |i| i + 1);
    let dot = start + name[start..].find('.')?;
    Some((&name[..dot], &name[dot + 1..]))
}

/// Whether a package, or a file by its path after the sources of Go, is part of
/// the standard library.
pub fn is_standard(path: &str) -> bool {
    path.split('/').next().is_some_and(|first| STANDARD.contains(&first))
}

/// Whether a function is not the author's: the standard library, the runtime,
/// and what the compiler makes.
pub fn is_included(name: &str) -> bool {
    let Some((package, _)) = split(name) else { return true };
    // The linker gives `_` to some functions of the runtime.
    package == "_" || package.contains(':') || is_standard(package)
}

/// Parameters in registers of the functions of the runtime that are written in
/// assembly: the table does not have them.
pub fn assembly(name: &str) -> Option<usize> {
    match name.strip_prefix("runtime.")? {
        "memclrNoHeapPointers" | "memequal64" | "memequal32" | "strhash" => Some(2),
        "memequal" | "memmove" | "memhash" => Some(3),
        "cmpstring" => Some(4),
        _ => None,
    }
}

/// Functions of the runtime that receive the description of a type, and what
/// they give.
pub fn maker(name: &str) -> Option<Maker> {
    let name = name.strip_prefix("runtime.")?;
    let (argument, made) = match name {
        "newobject" | "makeslice" | "makeslice64" | "makeslicecopy" | "unsafe_New" => (0, Made::Address),
        "growslice" => (4, Made::Address),
        "makemap" | "makemap64" | "makechan" | "makechan64" => (0, Made::Value),
        _ if name.starts_with("mallocgc") => (1, Made::Address),
        _ if name.starts_with("mapaccess") || name.starts_with("mapassign") => (0, Made::Element),
        _ => return None,
    };
    Some(Maker { argument, made })
}

/// Dots in paths are written as `%2e`.
fn decoded(path: &str) -> String {
    let mut out = String::new();
    let mut rest = path;
    while let Some(i) = rest.find('%') {
        let code = rest.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push_str(&rest[..i]);
        out.push(code.map_or('%', char::from));
        rest = &rest[i + if code.is_some() { 3 } else { 1 }..];
    }
    out + rest
}

/// Without the types between brackets, which can be long.
fn without_types(name: &str) -> String {
    let mut depth = 0;
    let keep = |c: &char| {
        depth += i32::from(*c == '[');
        let inside = depth > 0;
        depth -= i32::from(*c == ']');
        !inside
    };
    name.chars().filter(keep).collect()
}

/// Functions that the compiler makes around the call of a `go` or a `defer`.
pub fn is_wrapper(name: &str) -> bool {
    let last = name.rsplit('.').next().unwrap_or(name);
    ["deferwrap", "gowrap"].iter().any(|m| last.strip_prefix(m).is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit())))
}

/// Functions without parameters or results, by the rules of the language: those
/// that start a program or a package, and those that the compiler makes for the
/// calls of `go` and `defer`.
pub fn is_silent(name: &str) -> bool {
    // The functions `init` have a number, since a package can have several.
    let start = split(name).is_some_and(|(_, rest)| {
        rest == "init" || rest.strip_prefix("init.").is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
    });
    name == "main.main" || is_wrapper(name) || start
}

/// A name for C and the one for the reader. Names without a package are left:
/// they can be those of C functions.
pub fn readable(symbol: &str) -> Option<(String, String)> {
    let symbol = symbol.strip_suffix(".abi0").unwrap_or(symbol);
    let (path, rest) = split(symbol)?;
    if rest.is_empty() || symbol.starts_with(['.', '_', '?', '$']) || symbol.contains(' ') && !symbol.contains('[') {
        return None;
    }
    let full = format!("{}.{rest}", decoded(path));
    let package = decoded(path.rsplit('/').next().unwrap_or(path));
    // `(*Server).Serve` is a method of `Server`.
    let short: String = without_types(rest).chars().filter(|c| !matches!(c, '(' | ')' | '*')).collect();
    let short = short.strip_suffix("-fm").map_or(short.clone(), |s| format!("{s}_bound"));
    Some((crate::model::identifier(&format!("{package}.{short}")), full))
}

/// The type that a method belongs to, such as `main.Square` for
/// `main.(*Square).Name`, also when the function is inside the method.
pub fn owner(symbol: &str) -> Option<Owner> {
    let (_, full) = readable(symbol)?;
    let (path, rest) = split(&full)?;
    let rest = without_types(rest);
    let mut parts = rest.split('.');
    let (first, next) = (parts.next()?, parts.next()?);
    let pointer = first.strip_prefix("(*").and_then(|t| t.strip_suffix(')'));
    // `total.func1` is inside a function, and `init.0` is one of several.
    let numbered = ["func", "gowrap", "deferwrap", ""].iter().any(|w| next.strip_prefix(w).is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit())));
    if first.is_empty() || pointer.is_none() && (numbered || next.is_empty()) {
        return None;
    }
    let own = pointer.unwrap_or(first);
    let package = path.rsplit('/').next().unwrap_or(path);
    Some(Owner { name: format!("{path}.{own}"), short: crate::model::identifier(&format!("{package}.{own}")), sure: true })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn methods_belong_to_their_type() {
        let of = |n: &str| owner(n).map(|o| (o.name, o.short));
        let square = Some(("main.Square".to_string(), "main_Square".to_string()));
        for name in ["main.(*Square).Name", "main.Square.Area", "main.Square.Area-fm", "main.(*Square).Name.func1", "main.(*Square[go.shape.int]).Name"] {
            assert_eq!(of(name), square, "{name}");
        }
        assert_eq!(of("net/http.(*Server).Serve").unwrap().0, "net/http.Server");
        for name in ["main.total", "main.total.func1", "main.init.0", "main.worker.gowrap1", "main.worker.func1-range2", "main.glob..func1", "puts"] {
            assert_eq!(of(name), None, "{name}");
        }
    }

    #[test]
    fn names_keep_their_package() {
        let short = |n: &str| readable(n).map(|r| r.0);
        assert_eq!(short("main.total").as_deref(), Some("main_total"));
        assert_eq!(short("net/http.(*Server).Serve.func1").as_deref(), Some("http_Server_Serve_func1"));
        assert_eq!(short("main.Map[go.shape.int,go.shape.string]").as_deref(), Some("main_Map"));
        assert_eq!(short("gopkg.in/yaml%2ev3.(*Node).Decode").as_deref(), Some("yaml_v3_Node_Decode"));
        assert_eq!(short("main.(*Square).Name-fm").as_deref(), Some("main_Square_Name_bound"));
        assert_eq!(readable("memeqbody"), None);
        assert_eq!(readable("gopkg.in/yaml%2ev3.Unmarshal").map(|r| r.1).as_deref(), Some("gopkg.in/yaml.v3.Unmarshal"));
    }

    #[test]
    fn some_functions_have_no_result() {
        for name in ["main.main", "example.com/shop.init", "main.init.0", "main.worker.deferwrap1", "main.main.gowrap2", "main.(*T).Run.func1.deferwrap1"] {
            assert!(is_silent(name), "{name}");
        }
        for name in ["main.total", "shop.main", "main.(*T).init", "main.init.0.func1", "main.gowrapper", "main.initial"] {
            assert!(!is_silent(name), "{name}");
        }
    }

    #[test]
    fn the_standard_library_is_known() {
        for name in ["fmt.Println", "encoding/json.Marshal", "runtime.gopanic", "type:.eq.main.Item", "memeqbody", "vendor/golang.org/x/net/idna.init"] {
            assert!(is_included(name), "{name}");
        }
        for name in ["main.main", "github.com/spf13/cobra.(*Command).Execute", "example.com/fmt.Print", "shop.Total[go.shape.int]"] {
            assert!(!is_included(name), "{name}");
        }
    }
}
