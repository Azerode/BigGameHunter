//! The descriptions of types that every Go program keeps, to print values and to
//! follow interfaces: structures, methods with their parameters, and which
//! methods an interface leads to.

use super::table::{varint, Entry};
use crate::ctype::CType;
use crate::image::{Image, Symbol, SymbolKind, Types};
use crate::model::identifier;
use crate::symbols::{Field, FunctionSymbols, Record, Variable};
use std::collections::{BTreeMap, HashMap};

/// No structure or function has more parts.
const MOST: u64 = 2000;

/// Types inside each other deeper than this are damaged.
const DEPTH: usize = 60;

mod kind {
    pub const BOOL: u8 = 1;
    pub const INT: u8 = 2;
    pub const INT64: u8 = 6;
    pub const UINT: u8 = 7;
    pub const UINT64: u8 = 11;
    pub const UINTPTR: u8 = 12;
    pub const FLOAT32: u8 = 13;
    pub const FLOAT64: u8 = 14;
    pub const COMPLEX64: u8 = 15;
    pub const COMPLEX128: u8 = 16;
    pub const ARRAY: u8 = 17;
    pub const CHAN: u8 = 18;
    pub const FUNC: u8 = 19;
    pub const INTERFACE: u8 = 20;
    pub const MAP: u8 = 21;
    pub const POINTER: u8 = 22;
    pub const SLICE: u8 = 23;
    pub const STRING: u8 = 24;
    pub const STRUCT: u8 = 25;
}

/// Set when a type has a name of its own or methods, whose list comes after it.
const WITH_METHODS: u8 = 1;
/// Set when the name starts with a star that is not part of it.
const EXTRA_STAR: u8 = 2;

pub struct Reader<'a> {
    image: &'a Image,
    word: u64,
    /// Where the descriptions are.
    start: u64,
    end: u64,
    /// Where the code starts.
    text: u64,
    /// Before Go 1.17, the length of a name takes two bytes.
    old_names: bool,
    /// Before Go 1.19, the place of a field also says if it has a name.
    old_fields: bool,
    /// Distance from the start of a table to its methods.
    first_method: u64,
    /// What was read already.
    known: HashMap<u64, CType>,
    /// The type that has each name, since several can have the same one.
    names: HashMap<String, u64>,
    records: BTreeMap<String, Record>,
}

/// A method that a type has: its name, the type of its function, and its code.
struct Method {
    name: String,
    signature: u64,
    code: u64,
}

impl<'a> Reader<'a> {
    pub fn new(image: &'a Image, (start, end): (u64, u64), text: u64, old_names: bool, old_fields: bool) -> Reader<'a> {
        let word = image.abi.word().into();
        let mut r = Reader { image, word, start, end, text, old_names, old_fields, first_method: 2 * word + 8, known: HashMap::new(), names: HashMap::new(), records: BTreeMap::new() };
        // Older versions have four more bytes there in 32-bit programs.
        if word == 4 && r.listed().iter().any(|(at, ..)| image.read_uint(at + 12, 4).is_some_and(|a| image.is_code(a))) {
            r.first_method = 12;
        }
        r
    }

    fn number(&self, at: u64, size: u64) -> Option<u64> {
        self.image.read_uint(at, size)
    }

    fn address(&self, at: u64) -> Option<u64> {
        self.number(at, self.word)
    }

    /// Size of what all the kinds of types start with.
    fn head(&self) -> u64 {
        4 * self.word + 16
    }

    fn marks(&self, a: u64) -> u8 {
        self.number(a + 2 * self.word + 4, 1).unwrap_or(0) as u8
    }

    fn kind(&self, a: u64) -> u8 {
        self.number(a + 2 * self.word + 7, 1).unwrap_or(0) as u8 & 0x1f
    }

    fn is_type(&self, a: u64) -> bool {
        (self.start..self.end).contains(&a) && a % self.word == 0 && super::table::is_type(self.image, self.start, a)
    }

    /// One of the addresses that come after the head.
    fn part(&self, a: u64, n: u64) -> Option<u64> {
        self.address(a + self.head() + n * self.word)
    }

    /// A type that another one leads to.
    fn inner(&self, a: u64, n: u64) -> Option<u64> {
        self.part(a, n).filter(|t| self.is_type(*t))
    }

    /// A name: some marks, its length, and its text.
    fn name(&self, at: u64) -> Option<String> {
        let bytes = self.image.bytes_at(at);
        let (length, from) = if self.old_names {
            (usize::from(*bytes.get(1)?) << 8 | usize::from(*bytes.get(2)?), 3)
        } else {
            let length = varint(bytes.get(1..)?)? as usize;
            (length, 1 + bytes[1..].iter().position(|b| b & 0x80 == 0)? + 1)
        };
        std::str::from_utf8(bytes.get(from..from.checked_add(length)?)?).ok().map(str::to_string)
    }

    fn name_near(&self, at: u64) -> Option<String> {
        let place = self.number(at, 4).filter(|n| *n != 0)?;
        self.name(self.start.checked_add(place)?)
    }

    /// The type as the source writes it, such as `map[string]*main.Item`.
    pub fn title(&self, a: u64) -> Option<String> {
        let text = self.name_near(a + 4 * self.word + 8)?;
        Some(if self.marks(a) & EXTRA_STAR != 0 { text.strip_prefix('*')?.to_string() } else { text })
    }

    /// A list of the runtime: its address and its length.
    fn list(&self, at: u64) -> Option<(u64, u64)> {
        let count = self.address(at + self.word)?;
        (count <= MOST).then_some((self.address(at)?, count))
    }

    /// The methods that an interface asks for, in the order of its tables: their
    /// name, and the type of their function.
    fn asked(&self, a: u64) -> Vec<(String, u64)> {
        let list = self.list(a + self.head() + self.word).unwrap_or((0, 0));
        (0..list.1).map_while(|n| Some((self.name_near(list.0 + 8 * n)?, self.start + self.number(list.0 + 8 * n + 4, 4)?))).collect()
    }

    /// The parameters and the results of a function.
    fn signature(&self, a: u64) -> Option<(Vec<u64>, Vec<u64>)> {
        if self.kind(a) != kind::FUNC {
            return None;
        }
        let at = a + self.head();
        /// Set when the last parameter takes any number of values.
        const VARIADIC: u64 = 0x8000;
        let (count, results) = (self.number(at, 2)?, self.number(at + 2, 2)? & !VARIADIC);
        if count + results > MOST {
            return None;
        }
        let methods = if self.marks(a) & WITH_METHODS != 0 { 16 } else { 0 };
        let first = (at + 4).next_multiple_of(self.word) + methods;
        let all: Option<Vec<u64>> = (0..count + results).map(|n| self.address(first + n * self.word).filter(|t| self.is_type(*t))).collect();
        let mut all = all?;
        let results = all.split_off(count as usize);
        Some((all, results))
    }

    fn methods(&self, a: u64) -> Vec<Method> {
        if self.marks(a) & WITH_METHODS == 0 {
            return Vec::new();
        }
        let words = match self.kind(a) {
            kind::POINTER | kind::SLICE => 1,
            kind::CHAN => 2,
            kind::ARRAY => 3,
            kind::STRUCT | kind::INTERFACE => 4,
            // Two numbers of two bytes.
            kind::FUNC => 1,
            // Its content depends on the version. Few maps have methods.
            kind::MAP => return Vec::new(),
            _ => 0,
        };
        let at = a + self.head() + words * self.word;
        let read = || Some((self.number(at + 4, 2)?, self.number(at + 8, 4)?));
        let Some((count, distance)) = read().filter(|r| r.0 <= MOST) else { return Vec::new() };
        let one = |n: u64| {
            let m = at + distance + 16 * n;
            // The linker leaves out the code that nothing uses.
            let code = self.number(m + 12, 4).filter(|c| *c != u64::from(u32::MAX))?;
            let signature = self.start + self.number(m + 4, 4)?;
            Some(Method { name: self.name_near(m)?, signature, code: self.text.checked_add(code)? }).filter(|m| self.is_type(m.signature))
        };
        (0..count).filter_map(one).collect()
    }

    /// A name for the structure of a type, which no other type has.
    fn unique(&mut self, name: &str, a: u64) -> String {
        let name = readable("", name);
        let mut out = format!("struct {name}");
        let mut n = 2;
        while *self.names.entry(out.clone()).or_insert(a) != a {
            out = format!("struct {name}_{n}");
            n += 1;
        }
        out
    }

    fn record(&mut self, name: String, size: u64, fields: Vec<(String, u64, CType)>) -> CType {
        let fields = fields.into_iter().map(|(name, offset, t)| Field { name, offset, t, bits: None }).collect();
        self.records.insert(name.clone(), Record { union: false, size, fields });
        CType::Record(name)
    }

    /// The type in C.
    pub fn ctype(&mut self, a: u64, depth: usize) -> CType {
        if let Some(t) = self.known.get(&a) {
            return t.clone();
        }
        if depth > DEPTH || !self.is_type(a) {
            return CType::Void;
        }
        let t = self.read(a, depth + 1);
        self.known.insert(a, t.clone());
        t
    }

    fn read(&mut self, a: u64, depth: usize) -> CType {
        let w = self.word;
        let word = w as u8;
        let size = self.address(a).unwrap_or(0);
        let kind = self.kind(a);
        let inner = |s: &mut Self, n| s.inner(a, n).map_or(CType::Void, |t| s.ctype(t, depth));
        let number = CType::Int(word, true);
        match kind {
            kind::BOOL => CType::Int(1, false),
            kind::INT..=kind::INT64 => CType::Int(size.min(8) as u8, true),
            kind::UINT..=kind::UINT64 | kind::UINTPTR => CType::Int(size.min(8) as u8, false),
            kind::FLOAT32 | kind::FLOAT64 => CType::Float(size.min(8) as u8),
            kind::COMPLEX64 | kind::COMPLEX128 => {
                let part = CType::Float((size / 2).min(8) as u8);
                let name = format!("struct complex{}", size * 8);
                self.record(name, size, vec![("real".into(), 0, part.clone()), ("imaginary".into(), size / 2, part)])
            }
            kind::STRING => self.record("struct string".into(), size, vec![("text".into(), 0, CType::Char.pointer()), ("length".into(), w, number)]),
            kind::ARRAY => {
                let count = self.part(a, 2).unwrap_or(0);
                CType::Array(Box::new(inner(self, 0)), count)
            }
            // The caller of a function gives it the address of this structure, which
            // also holds the variables that the function uses from around it.
            kind::FUNC => self.record("struct closure".into(), w, vec![("code".into(), 0, CType::Function)]).pointer(),
            kind::POINTER => {
                // A structure can lead to itself.
                self.known.insert(a, CType::Void.pointer());
                inner(self, 0).pointer()
            }
            kind::SLICE | kind::MAP | kind::CHAN | kind::STRUCT | kind::INTERFACE => {
                let title = self.title(a).unwrap_or_else(|| format!("type_{a:x}"));
                let name = match (kind, self.inner(a, 0).and_then(|e| self.title(e))) {
                    // Those that only send or only receive are the same thing.
                    (kind::CHAN, Some(element)) => format!("struct {}", readable("chan_", &element)),
                    _ => self.unique(closure(&title).as_deref().unwrap_or(&title), a),
                };
                let t = CType::Record(name.clone());
                let t = if matches!(kind, kind::MAP | kind::CHAN) { t.pointer() } else { t };
                self.known.insert(a, t.clone());
                let fields = match kind {
                    kind::SLICE => vec![("array".into(), 0, inner(self, 0).pointer()), ("length".into(), w, number.clone()), ("capacity".into(), 2 * w, number)],
                    kind::STRUCT => self.fields(a, depth),
                    kind::INTERFACE => self.interface(a, &name, depth),
                    // Only the runtime looks inside.
                    _ => {
                        self.records.insert(name, Record { union: false, size: 0, fields: Vec::new() });
                        return t;
                    }
                };
                self.record(name, size, fields);
                t
            }
            _ => CType::Void.pointer(),
        }
    }

    fn fields(&mut self, a: u64, depth: usize) -> Vec<(String, u64, CType)> {
        let (at, count) = self.list(a + self.head() + self.word).unwrap_or((0, 0));
        let mut out: Vec<(String, u64, CType)> = Vec::new();
        for n in 0..count {
            let field = at + 3 * n * self.word;
            let (Some(name), Some(t), Some(place)) = (self.address(field), self.address(field + self.word), self.address(field + 2 * self.word)) else { break };
            let name = self.name(name).unwrap_or_default();
            let place = if self.old_fields { place >> 1 } else { place };
            // The code of a closure comes before the variables that it uses.
            let t = if n == 0 && name == "F" && self.kind(t) == kind::UINTPTR { CType::Function } else { self.ctype(t, depth) };
            // Several can have the name `_`, or letters that C does not have.
            let name = if name.is_empty() || name == "_" { format!("unused_{n}") } else { identifier(&name) };
            let name = if out.iter().any(|f| f.0 == name) { format!("{name}_{n}") } else { name };
            out.push((name, place, t));
        }
        out
    }

    /// The two parts of an interface: what the value inside is, and the value.
    fn interface(&mut self, a: u64, name: &str, depth: usize) -> Vec<(String, u64, CType)> {
        let word = self.word;
        let asked = self.asked(a);
        let first = if asked.is_empty() {
            ("type".to_string(), 0, CType::Void.pointer())
        } else {
            ("methods".to_string(), 0, self.table(name, &asked, depth).pointer())
        };
        vec![first, ("value".into(), word, CType::Void.pointer())]
    }

    /// The table that leads from an interface to the methods of a type.
    fn table(&mut self, name: &str, asked: &[(String, u64)], depth: usize) -> CType {
        let w = self.word;
        let mut fields = vec![("interface".to_string(), 0, CType::Void.pointer()), ("type".into(), w, CType::Void.pointer()), ("hash".into(), 2 * w, CType::Int(4, false))];
        let first = self.first_method;
        for ((name, t), n) in asked.iter().zip(0..) {
            let results = self.signature(*t).map_or(Vec::new(), |s| s.1);
            let result = results.first().map_or(CType::Void, |t| self.first_part(*t, depth));
            fields.push((identifier(name), first + n * w, CType::Method(Box::new(result))));
        }
        self.record(format!("{name}_methods"), first + w * asked.len() as u64, fields)
    }

    /// The type of what the first register has for a value of this type.
    fn first_part(&mut self, t: u64, depth: usize) -> CType {
        let mut t = self.ctype(t, depth);
        while let CType::Record(name) = &t {
            let Some(first) = self.records.get(name).and_then(|r| r.fields.first()) else { return CType::Int(self.word as u8, true) };
            t = first.t.clone();
        }
        // Arrays are on the stack.
        if let CType::Array(..) = t { CType::Void } else { t }
    }

    /// The value that a function receives or returns, when it has one.
    fn variable(&mut self, name: &str, t: u64) -> Variable {
        Variable { name: name.into(), t: self.ctype(t, 0) }
    }

    /// Reads all the descriptions, and what the functions say with them.
    pub fn read_all(mut self, entries: &[Entry]) -> (Types, Vec<Symbol>) {
        let all: Vec<u64> = (self.start.next_multiple_of(self.word)..self.end).step_by(self.word as usize).filter(|a| self.is_type(*a)).collect();
        let starts: HashMap<u64, &str> = entries.iter().map(|f| (f.start, f.name.as_str())).collect();
        let mut out = Types::default();
        let mut symbols = Vec::new();
        for &a in &all {
            let t = self.ctype(a, 0);
            out.described.insert(a, t);
            if self.kind(a) == kind::MAP {
                let element = self.inner(a, 1).map_or(CType::Void, |e| self.ctype(e, 0));
                out.elements.insert(a, element);
            }
            if let Some(title) = self.title(a) {
                symbols.push(Symbol { name: readable("type_", &title), addr: a, size: self.head(), kind: SymbolKind::Object });
            }
            for m in self.methods(a) {
                let owned = |name: &&str| name.strip_suffix(m.name.as_str()).is_some_and(|n| n.ends_with('.'));
                let Some(name) = starts.get(&m.code).filter(|n| owned(n)) else { continue };
                let Some((params, results)) = self.signature(m.signature) else { continue };
                let mut f = FunctionSymbols { name: (*name).to_string(), ..FunctionSymbols::default() };
                f.params.push(self.variable("this", a));
                f.params.extend(params.iter().map(|t| self.variable("", *t)));
                f.outputs = Some(results.iter().map(|t| self.variable("", *t)).collect());
                out.functions.insert(m.code, f);
            }
        }
        self.tables(&mut out);
        out.records = self.records;
        (out, symbols)
    }

    /// Finds the tables of methods that the program has, for a type and an
    /// interface.
    fn tables(&mut self, out: &mut Types) {
        for (at, asked, t) in self.listed() {
            let (Some(own), Some(other)) = (self.title(t), self.title(asked)) else { continue };
            let CType::Record(name) = self.ctype(asked, 0) else { continue };
            let methods = CType::Record(format!("{name}_methods"));
            out.variables.insert(at, Variable { name: format!("{}_as_{}", readable("", &own), readable("", &other)), t: methods });
        }
    }

    /// The address of each table, with its interface and its type. It also has the
    /// number of the type, which makes it sure.
    fn listed(&self) -> Vec<(u64, u64, u64)> {
        let w = self.word;
        let one = |at: u64| {
            let (asked, t) = (self.address(at)?, self.address(at + w)?);
            let inside = |a: u64| (self.start..self.end).contains(&a);
            let same = inside(asked) && inside(t) && self.kind(asked) == kind::INTERFACE && self.number(at + 2 * w, 4) == self.number(t + 2 * w, 4);
            (same && self.is_type(asked) && self.is_type(t) && !self.asked(asked).is_empty()).then_some((at, asked, t))
        };
        let data = self.image.sections.iter().filter(|s| !s.exec);
        data.flat_map(|s| (s.addr..(s.addr + s.data.len() as u64).saturating_sub(3 * w)).step_by(w as usize)).filter_map(one).collect()
    }
}

/// A shorter name for what the compiler makes to keep a function with the
/// variables that it uses: `struct { F uintptr; X0 int }`.
fn closure(title: &str) -> Option<String> {
    let fields = title.strip_prefix("struct { F uintptr")?.strip_suffix(" }")?;
    let types: Vec<&str> = fields.split("; ").skip(1).map(|f| f.split_once(' ').map_or(f, |t| t.1)).collect();
    Some(format!("closure {}", types.join(" ")))
}

/// A name for C from a type of the source.
fn readable(before: &str, title: &str) -> String {
    /// Structures without a name have all their fields there.
    const LONGEST: usize = 60;
    let mut out = String::from(before);
    let words = title.replace("interface {}", "any").replace("[]", "slice_").replace('*', "ptr_").replace("struct {}", "empty");
    for c in words.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    out.truncate(LONGEST);
    identifier(out.trim_matches('_'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_get_names_for_c() {
        let name = |title: &str| readable("", title);
        assert_eq!(name("main.Square"), "main_Square");
        assert_eq!(name("map[string][]*main.Item"), "map_string_slice_ptr_main_Item");
        assert_eq!(name("interface {}"), "any");
        assert_eq!(name("chan struct {}"), "chan_empty");
        assert_eq!(readable("type_", "int"), "type_int");
        assert!(name(&"struct { A int }".repeat(20)).len() <= 60);
    }

    #[test]
    fn functions_kept_with_variables_have_a_short_name() {
        assert_eq!(closure("struct { F uintptr; X0 chan int; X1 string }").unwrap(), "closure chan int string");
        assert_eq!(closure("struct { F uintptr }").unwrap(), "closure ");
        assert_eq!(closure("struct { A int }"), None);
    }
}
