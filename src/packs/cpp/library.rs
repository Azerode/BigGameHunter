//! The library of C++: the declarations of its functions, made from their
//! names, and the structures of its usual types.

use super::names::{decode, Decoded, Role, HIDDEN, SHORTER};
use crate::ctype::{CType, Prototype};
use crate::image::{Abi, Format, Image};
use crate::packs::Structure;
use crate::symbols::{Field, Record};
use std::cell::RefCell;

/// Namespaces of the library that have functions of their own.
const NAMESPACES: &[&str] = &[
    "std", "chrono", "filesystem", "this_thread", "__detail", "pmr", "ranges", "experimental", "__parallel", "regex_constants", "literals", "__exception_ptr", "__gnu_cxx",
    "placeholders", "execution", "views",
];

/// Classes whose functions receive no object.
const WITHOUT_OBJECT: &[&str] = &["char_traits", "allocator_traits", "__alloc_traits", "numeric_limits", "iterator_traits", "steady_clock", "system_clock", "high_resolution_clock"];

/// Other functions of the same kind, with their class.
const STATIC: &[(&str, &str)] = &[
    ("locale", "classic"), ("locale", "global"), ("ios_base", "sync_with_stdio"), ("ios_base", "xalloc"), ("thread", "hardware_concurrency"), ("ctype", "classic_table"),
    ("exception_ptr", "current_exception"),
];

/// Classes that are always given by their address, because copying them runs
/// code.
const NEVER_COPIED: &[&str] = &[
    "vector", "deque", "list", "forward_list", "map", "multimap", "set", "multiset", "unordered_map", "unordered_set", "unordered_multimap", "unordered_multiset", "function", "locale", "shared_ptr",
    "weak_ptr", "unique_ptr", "exception_ptr", "path", "basic_regex", "any", "stack", "queue", "priority_queue",
];

/// Classes that are only an address.
const ADDRESSES: &[&str] = &[
    "__normal_iterator", "_Rb_tree_iterator", "_Rb_tree_const_iterator", "_List_iterator", "_List_const_iterator", "_Node_iterator", "_Node_const_iterator", "_Fwd_list_iterator",
    "coroutine_handle", "reference_wrapper",
];

/// Classes that are only a number, with its size.
const NUMBERS: &[(&str, u8)] = &[
    ("_Ios_Openmode", 4), ("_Ios_Fmtflags", 4), ("_Ios_Iostate", 4), ("_Ios_Seekdir", 4), ("memory_order", 4), ("_Lock_policy", 4), ("future_errc", 4), ("errc", 4), ("io_errc", 4), ("launch", 4),
    ("float_round_style", 4), ("duration", 8), ("time_point", 8), ("byte", 1), ("cv_status", 4), ("future_status", 4), ("_Rb_tree_color", 4),
];

/// Sizes of the classes that GCC keeps in its library: for Linux on x64, x86
/// and ARM64, then for Windows on x64 and x86. With the strings of before
/// 2015, the last classes lose the size of three addresses, or of five.
const SIZES: &[(&str, [u64; 5])] = &[
    ("std_istream", [280, 144, 280, 280, 144]),
    ("std_ostream", [272, 140, 272, 272, 140]),
    ("std_iostream", [288, 148, 288, 288, 148]),
    ("std_ios", [264, 136, 264, 264, 136]),
    ("std_ofstream", [512, 276, 520, 464, 244]),
    ("std_ifstream", [520, 280, 528, 472, 248]),
    ("std_fstream", [528, 284, 536, 480, 252]),
    ("std_filebuf", [240, 136, 248, 192, 104]),
    ("std_streambuf", [64, 32, 64, 64, 32]),
    ("std_ios_base", [216, 112, 216, 216, 112]),
    ("std_locale", [8, 4, 8, 8, 4]),
    ("std_unordered_map", [56, 28, 56, 56, 28]),
    ("std_unordered_set", [56, 28, 56, 56, 28]),
    ("std_deque", [80, 40, 80, 80, 40]),
    ("std_function", [32, 16, 32, 32, 16]),
    ("std_filesystem_path", [40, 28, 40, 40, 28]),
    ("std_condition_variable", [48, 48, 48, 0, 0]),
    ("std_thread", [8, 4, 8, 0, 0]),
];
const WITH_STRING: &[(&str, [u64; 5])] = &[
    ("std_ostringstream", [376, 200, 376, 376, 200]),
    ("std_istringstream", [384, 204, 384, 384, 204]),
    ("std_stringstream", [392, 208, 392, 392, 208]),
    ("std_stringbuf", [104, 60, 104, 104, 60]),
];

/// Variables of the library, with their class.
const VARIABLES: &[(&str, &str)] = &[
    ("cin", "std_istream"), ("cout", "std_ostream"), ("cerr", "std_ostream"), ("clog", "std_ostream"), ("wcin", "std_wistream"), ("wcout", "std_wostream"), ("wcerr", "std_wostream"),
    ("wclog", "std_wostream"),
];

/// Which library a program uses, as the layout of its types depends on it.
#[derive(Clone, Copy, PartialEq)]
enum Library {
    Gnu,
    Clang,
    Visual,
}

struct Reading<'a> {
    image: &'a Image,
    word: u8,
    library: Library,
    enums: &'a [String],
    found: RefCell<Vec<Structure>>,
}

/// How a function receives a value.
enum Given {
    /// In these places.
    Values(Vec<CType>),
    /// By the address of a copy.
    Address(CType),
}

/// What is known of a function from its name.
struct Declared {
    result: CType,
    params: Vec<CType>,
    variadic: bool,
    /// Position of the address of the result, for a large one.
    hidden: Option<usize>,
}

pub fn prototype(name: &str, image: &Image) -> Option<Prototype> {
    let d = decoded(name)?;
    let made = Reading::new(name, &d, image).function(name, &d)?;
    Some(Prototype { name: d.identifier(), result: made.result, params: made.params, variadic: made.variadic })
}

/// Position of the address of the result, when a register that is not for
/// parameters has it.
pub fn result_place(name: &str, image: &Image) -> Option<usize> {
    if image.abi != Abi::Arm64 {
        return None;
    }
    let d = decoded(name)?;
    Reading::new(name, &d, image).function(name, &d)?.hidden
}

/// Methods receive their object in `ecx` on Windows.
pub fn in_registers(name: &str, image: &Image) -> usize {
    if image.abi != Abi::X86 || image.format != Format::Pe {
        return 0;
    }
    let Some(d) = decoded(name).filter(|d| !d.params.iter().flatten().any(|p| p == "...")) else { return 0 };
    let object = if name.starts_with('?') { d.has_object == Some(true) && d.cleans } else { has_object(&d) };
    object.into()
}

/// Bytes that a function takes off the stack itself, on x86.
pub fn removed(name: &str, image: &Image) -> Option<u32> {
    if image.abi != Abi::X86 {
        return None;
    }
    let d = decoded(name)?;
    let made = Reading::new(name, &d, image).function(name, &d)?;
    let registers = in_registers(name, image);
    let own = if name.starts_with('?') { d.cleans } else { registers > 0 };
    let size = |t: &CType| u32::from(t.size(4)).max(1).next_multiple_of(4);
    Some(match made.hidden {
        _ if own && !made.variadic => made.params.iter().skip(registers).map(size).sum(),
        // Other systems than Windows only remove the address of the result.
        Some(_) if image.format == Format::Elf => 4,
        _ => 0,
    })
}

/// Structures that a symbol mentions.
pub fn structures(symbol: &str, image: &Image) -> Vec<Structure> {
    let Some(d) = decoded(symbol) else { return Vec::new() };
    let r = Reading::new(symbol, &d, image);
    if let Some(class) = class_of(symbol, &d) {
        let t = r.variable(class);
        return t.into_iter().flat_map(|_| r.found.take()).collect();
    }
    let _ = r.function(symbol, &d);
    let texts = d.params.iter().flatten().chain(&d.result);
    texts.for_each(|t| drop(r.ty(t)));
    d.class().map(|c| r.ty(&c));
    r.found.into_inner()
}

/// The type of what a `catch` receives.
pub fn caught(what: &str, image: &Image) -> Option<CType> {
    let d = Decoded::default();
    let t = Reading::new(if image.format == Format::Pe { "?" } else { "" }, &d, image).ty(what)?;
    Some(if t.is_pointer() { t } else { t.pointer() })
}

/// The type of a variable of the library.
pub fn variable(symbol: &str, image: &Image) -> Option<CType> {
    let d = decoded(symbol)?;
    Reading::new(symbol, &d, image).variable(class_of(symbol, &d)?)
}

/// The class and the parameters of a function, when they are objects of the
/// library or lead to one.
pub fn types_of(symbol: &str, image: &Image) -> (Option<CType>, Vec<Option<CType>>) {
    let Some(d) = decoded(symbol) else { return Default::default() };
    let r = Reading::new(symbol, &d, image);
    let of = |text: &str| r.ty(text).filter(leads_to_structure);
    let class = d.class().filter(|_| has_object(&d)).and_then(|c| of(&c)).map(CType::pointer);
    let params = d.params.iter().flatten().map(|p| match r.given(p)? {
        Given::Address(t) => Some(t.pointer()),
        Given::Values(t) => t.into_iter().next(),
    });
    (class, params.map(|t| t.filter(leads_to_structure)).collect())
}

fn leads_to_structure(t: &CType) -> bool {
    match t {
        CType::Record(_) => true,
        CType::Pointer(t) => leads_to_structure(t),
        _ => false,
    }
}

fn decoded(name: &str) -> Option<Decoded> {
    // Only names of the language have types.
    name.starts_with(['_', '?']).then(|| decode(name))?
}

/// The class of a variable of the library.
fn class_of(symbol: &str, d: &Decoded) -> Option<&'static str> {
    let [first, name] = &d.path[..] else { return None };
    let known = VARIABLES.iter().find(|v| v.0 == name)?.1;
    // `std::cout` of a program itself would have another symbol.
    (first == "std" && d.params.is_none() && (symbol.starts_with("_ZSt") || symbol.contains("@std@@"))).then_some(known)
}

/// The names of what contains a function and its own, without the versions of
/// the library.
fn words(d: &Decoded) -> Vec<&str> {
    let words = d.path.iter().map(String::as_str).filter(|w| !HIDDEN.contains(w));
    words.map(shorter).collect()
}

fn shorter(word: &str) -> &str {
    SHORTER.iter().find(|s| s.0 == word).map_or(word, |s| s.1)
}

/// Whether a function receives an object. The names of GCC do not tell it, but
/// few functions of the library belong to a class and have none.
fn has_object(d: &Decoded) -> bool {
    if let Some(known) = d.has_object {
        return known;
    }
    if d.role != Role::Other {
        return matches!(d.role, Role::Constructor | Role::Destructor | Role::Deleter | Role::Conversion);
    }
    let words = words(d);
    let [.., class, name] = words[..] else { return false };
    let alone = WITHOUT_OBJECT.contains(&class) || STATIC.contains(&(class, name)) || name.starts_with("_S_");
    words[0] == "std" && words.len() > 2 && !NAMESPACES.contains(&class) && !alone
}

/// Splits a name at the `::` that are not between `<` and `>`, and gives the
/// first argument of the last template.
fn parts(text: &str) -> (Vec<&str>, Option<&str>) {
    let (mut depth, mut start) = (0, 0);
    let (mut open, mut first) = (0, None);
    let mut end = None;
    let mut out = Vec::new();
    for (i, c) in text.char_indices() {
        match c {
            '<' => {
                if depth == 0 {
                    (end, open, first) = (end.or(Some(i)), i + 1, None);
                }
                depth += 1;
            }
            '>' | ',' if depth == 1 => {
                first = first.or(Some(text[open..i].trim()));
                depth -= i32::from(c == '>');
            }
            '>' => depth -= 1,
            ':' if depth == 0 && i >= start => {
                out.push(&text[start..end.unwrap_or(i)]);
                (start, end) = (i + 2, None);
            }
            _ => {}
        }
    }
    out.push(text.get(start..end.unwrap_or(text.len())).unwrap_or(""));
    (out, first.filter(|_| end.is_some()))
}

/// Whether a type is that of a function, or of something that has one.
fn is_function(text: &str) -> bool {
    let mut depth = 0;
    text.char_indices().any(|(i, c)| {
        depth += i32::from(c == '<') - i32::from(c == '>');
        c == '(' && depth == 0 && !text[i..].starts_with("(anonymous")
    })
}

impl<'a> Reading<'a> {
    fn new(symbol: &str, d: &'a Decoded, image: &'a Image) -> Reading<'a> {
        let library = match symbol {
            s if s.starts_with('?') => Library::Visual,
            s if s.contains("St3__1") || s.contains("St6__ndk1") => Library::Clang,
            _ => Library::Gnu,
        };
        Reading { image, word: image.abi.word(), library, enums: &d.enums, found: RefCell::default() }
    }

    /// The type that a text of the decoded name tells. Nothing when it is not
    /// known, except behind an address.
    fn ty(&self, text: &str) -> Option<CType> {
        let text = [" const", " volatile", " __restrict", " restrict"].iter().fold(text.trim(), |t, w| t.trim_end_matches(w));
        if is_function(text) {
            return (text.contains("(*)") || text.contains("(&)")).then_some(CType::Function);
        }
        if let Some(inner) = text.strip_suffix("&&").or_else(|| text.strip_suffix(['&', '*'])) {
            return Some(self.ty(inner).unwrap_or(CType::Void).pointer());
        }
        self.number(text).or_else(|| self.class(text))
    }

    fn number(&self, text: &str) -> Option<CType> {
        let long = self.image.abi.long();
        let wide = if self.image.format == Format::Pe { 2 } else { 4 };
        Some(match text {
            "void" => CType::Void,
            "bool" => CType::Int(1, false),
            "char" => CType::Char,
            "signed char" | "__int8" => CType::Int(1, true),
            "unsigned char" | "unsigned __int8" | "char8_t" | "std::byte" => CType::Int(1, false),
            "short" | "__int16" => CType::Int(2, true),
            "unsigned short" | "unsigned __int16" | "char16_t" => CType::Int(2, false),
            "int" | "__int32" => CType::Int(4, true),
            "unsigned int" | "unsigned __int32" | "char32_t" => CType::Int(4, false),
            "long" => CType::Int(long, true),
            "unsigned long" => CType::Int(long, false),
            "long long" | "__int64" => CType::Int(8, true),
            "unsigned long long" | "unsigned __int64" => CType::Int(8, false),
            "wchar_t" => CType::Int(wide, wide == 4),
            "float" => CType::Float(4),
            "double" => CType::Float(8),
            // Visual C++ gives it the size of a `double`.
            "long double" if self.library == Library::Visual => CType::Float(8),
            "std::nullptr_t" | "decltype(nullptr)" => CType::Void.pointer(),
            "std::align_val_t" => CType::Int(self.word, false),
            t if self.enums.iter().any(|e| e == t) => CType::Int(4, true),
            _ => return None,
        })
    }

    /// A class, by its name. Only those of the library have a known content.
    fn class(&self, text: &str) -> Option<CType> {
        let (path, argument) = parts(text);
        if path[0] != "std" || path.len() < 2 {
            let clear = |w: &&str| w.starts_with(|c: char| c.is_alphabetic() || c == '_') && w.chars().all(|c| c.is_alphanumeric() || c == '_');
            let named = argument.is_none() && path.iter().all(|w| clear(&w)) && !NAMESPACES.contains(&path[0]);
            return named.then(|| CType::Record(format!("struct {}", crate::model::identifier(&path.join("_")))));
        }
        let words: Vec<&str> = path.into_iter().filter(|w| !HIDDEN.contains(w)).collect();
        let last = *words.last()?;
        // The memory that a program gives to its lists is not worth a name.
        if matches!(last, "allocator" | "char_traits" | "initializer_list") {
            return None;
        }
        if let Some(size) = NUMBERS.iter().find(|n| n.0 == last) {
            return Some(CType::Int(size.1, true));
        }
        if ADDRESSES.contains(&last) {
            let target = argument.filter(|a| last == "__normal_iterator" && a.ends_with(['*', '*'])).and_then(|a| self.ty(a));
            return Some(target.unwrap_or(CType::Void.pointer()));
        }
        let short = shorter(last);
        let kind = match argument.filter(|_| short != last) {
            Some("wchar_t") => "w",
            Some("char16_t") => "u16",
            Some("char32_t") => "u32",
            Some("char8_t") => "u8",
            _ => "",
        };
        let before: Vec<&str> = words[..words.len() - 1].to_vec();
        let mut tag = crate::model::identifier(&format!("{}_{kind}{short}", before.join("_")));
        let element = argument.filter(|_| last == "vector").and_then(|a| self.ty(a));
        if let Some(name) = element.as_ref().and_then(element_name) {
            tag = format!("{tag}_{name}");
        }
        // Without the content of a class, nothing tells its size.
        let element = element.filter(|t| {
            let CType::Record(name) = t else { return true };
            self.found.borrow().iter().any(|s| s.name == *name)
        });
        // Before 2015, GCC had other strings, that programs can still use.
        let old = self.library == Library::Gnu && !text.contains("__cxx11");
        if old && short == "string" {
            tag = tag.replace("string", "old_string");
        }
        self.describe(&tag, short, kind, element, old && argument != Some("bool"));
        Some(CType::Record(format!("struct {tag}")))
    }

    /// Keeps the structure of a class, when it is known.
    fn describe(&self, tag: &str, short: &str, kind: &str, element: Option<CType>, old: bool) {
        let name = format!("struct {tag}");
        if self.found.borrow().iter().any(|s| s.name == name) {
            return;
        }
        let made = match short {
            "string" => self.string(tag, kind, old),
            "string_view" => Some(self.view()),
            "vector" if element == Some(CType::Int(1, false)) => None,
            "vector" => self.vector(element),
            _ => self.opaque(tag, short, old),
        };
        let Some(record) = made else { return };
        let short = short_name(short);
        self.found.borrow_mut().push(Structure { name, record, short });
    }

    fn field(&self, name: &str, words: u64, t: CType) -> Field {
        Field { name: name.into(), offset: words * u64::from(self.word), t, bits: None }
    }

    /// Release or debug version of the library of Visual C++, among those whose
    /// types are known.
    fn visual(&self) -> Option<bool> {
        let names: Vec<String> = self.image.libraries.iter().map(|l| l.to_lowercase()).filter(|l| l.starts_with("msvcp")).collect();
        let known = names.iter().all(|l| ["msvcp11", "msvcp12", "msvcp14"].iter().any(|v| l.starts_with(v)));
        known.then(|| names.iter().any(|l| l.trim_end_matches(".dll").ends_with('d')))
    }

    fn string(&self, tag: &str, kind: &str, old: bool) -> Option<Record> {
        let word = u64::from(self.word);
        let element = match kind {
            "" => CType::Char,
            "w" => self.number("wchar_t")?,
            "u16" => CType::Int(2, false),
            "u32" => CType::Int(4, false),
            _ => CType::Int(1, false),
        };
        let number = CType::Int(self.word, false);
        let text = element.clone().pointer();
        if old {
            return Some(Record { union: false, size: word, fields: vec![self.field("text", 0, text)] });
        }
        if self.library == Library::Clang {
            // The lowest bit tells whether the text is inside the object.
            let fields = vec![self.field("data", 0, CType::Array(Box::new(CType::Int(1, false)), 3 * word))];
            return Some(Record { union: false, size: 3 * word, fields });
        }
        let small = CType::Array(Box::new(element.clone()), 16 / u64::from(element.size(self.word)));
        let part = format!("union {tag}_memory");
        let inner = |other: Field| Record { union: true, size: 16, fields: vec![self.field("small", 0, small.clone()), other] };
        let (memory, fields) = match self.library {
            Library::Visual => {
                let first = u64::from(self.visual()?);
                let after = first + 16 / word;
                let mut fields = vec![self.field("", first, CType::Record(part.clone())), self.field("length", after, number.clone()), self.field("capacity", after + 1, number)];
                if first > 0 {
                    fields.insert(0, self.field("proxy", 0, CType::Void.pointer()));
                }
                (inner(self.field("text", 0, text)), fields)
            }
            _ => {
                let fields = vec![self.field("text", 0, text), self.field("length", 1, number.clone()), self.field("", 2, CType::Record(part.clone()))];
                (inner(self.field("capacity", 0, number)), fields)
            }
        };
        let last = fields.last()?;
        let size = last.offset + if last.name.is_empty() { 16 } else { word };
        self.found.borrow_mut().push(Structure { name: part, record: memory, short: "" });
        Some(Record { union: false, size, fields })
    }

    fn view(&self) -> Record {
        let (text, number) = (CType::Char.pointer(), CType::Int(self.word, false));
        let order = if self.library == Library::Gnu { [("length", number), ("text", text)] } else { [("text", text), ("length", number)] };
        let fields = order.into_iter().enumerate().map(|(i, (name, t))| self.field(name, i as u64, t)).collect();
        Record { union: false, size: 2 * u64::from(self.word), fields }
    }

    fn vector(&self, element: Option<CType>) -> Option<Record> {
        let first = u64::from(self.library == Library::Visual && self.visual()?);
        let t = element.unwrap_or(CType::Void).pointer();
        let mut fields: Vec<Field> = (first..).zip(["first", "last", "end"]).map(|(i, n)| self.field(n, i, t.clone())).collect();
        if first > 0 {
            fields.insert(0, self.field("proxy", 0, CType::Void.pointer()));
        }
        Some(Record { union: false, size: (3 + first) * u64::from(self.word), fields })
    }

    /// A class whose content does not matter.
    fn opaque(&self, tag: &str, short: &str, old: bool) -> Option<Record> {
        let word = u64::from(self.word);
        if matches!(short, "shared_ptr" | "weak_ptr") {
            let fields = vec![self.field("object", 0, CType::Void.pointer()), self.field("counts", 1, CType::Void.pointer())];
            return Some(Record { union: false, size: 2 * word, fields });
        }
        if self.library != Library::Gnu {
            return None;
        }
        if tag == "std__Rb_tree_node_base" {
            let link = |name, words| self.field(name, words, CType::Record(format!("struct {tag}")).pointer());
            let fields = vec![self.field("color", 0, CType::Int(4, true)), link("parent", 1), link("left", 2), link("right", 3)];
            return Some(Record { union: false, size: 4 * word, fields });
        }
        if matches!(short, "map" | "multimap" | "set" | "multiset" | "_Rb_tree") {
            // What compares two keys has no content, most of the time. The root is
            // the parent of the end.
            let node = self.ty("std::_Rb_tree_node_base")?;
            let fields = vec![self.field("compare", 0, CType::Int(1, false)), self.field("end", 1, node), self.field("length", 5, CType::Int(self.word, false))];
            return Some(Record { union: false, size: 6 * word, fields });
        }
        if short == "list" && !old {
            let node = self.ty("std::__detail::_List_node_base")?;
            let fields = vec![self.field("end", 0, node), self.field("length", 2, CType::Int(self.word, false))];
            return Some(Record { union: false, size: 3 * word, fields });
        }
        if tag.ends_with("_List_node_base") {
            let link = |name, words| self.field(name, words, CType::Record(format!("struct {tag}")).pointer());
            return Some(Record { union: false, size: 2 * word, fields: vec![link("next", 0), link("previous", 1)] });
        }
        let column = match (self.image.abi, self.image.format) {
            (Abi::Win64, _) => 3,
            (Abi::X86, Format::Pe) => 4,
            (Abi::X86, _) => 1,
            (Abi::Arm64, _) => 2,
            (Abi::WinArm64, _) => return None,
            _ => 0,
        };
        // The streams of wide characters have the same sizes on 64 bits.
        let narrow = tag.replacen("std_w", "std_", usize::from(word == 8));
        let find = |list: &[(&str, [u64; 5])]| list.iter().find(|s| s.0 == narrow).map(|s| s.1[column]);
        let less = if old { word * if word == 8 { 3 } else { 5 } } else { 0 };
        let size = find(SIZES).or_else(|| find(WITH_STRING).map(|s| s - less)).filter(|s| *s > 0)?;
        let has_table = short.contains("stream") || short.contains("buf") || short.starts_with("ios");
        let mut fields = Vec::new();
        if has_table {
            fields.push(self.field("methods", 0, CType::Void.pointer()));
        }
        let start = fields.len() as u64;
        fields.push(self.field(if has_table { "rest" } else { "data" }, start, CType::Array(Box::new(CType::Int(1, false)), size - start * word)));
        Some(Record { union: false, size, fields })
    }

    fn variable(&self, class: &'static str) -> Option<CType> {
        let short = &class[class.find('_')? + 1..];
        let name = format!("struct {class}");
        self.describe(class, short, "", None, false);
        if self.found.borrow().iter().all(|s| s.name != name) {
            // Only the start is known. No variable of the program has this type.
            let fields = vec![self.field("bases", 0, CType::Void.pointer())];
            self.found.borrow_mut().push(Structure { name: name.clone(), record: Record { union: false, size: self.word.into(), fields }, short: "" });
        }
        Some(CType::Record(name))
    }

    /// Whether objects of a class are given by their address.
    fn is_large(&self, text: &str) -> bool {
        let (path, _) = parts(text);
        let last = path.last().copied().unwrap_or_default();
        path[0] == "std" && (NEVER_COPIED.contains(&last) || shorter(last) != last && last != "basic_string_view" || last == "string")
    }

    /// How a function receives a parameter of this type.
    fn given(&self, text: &str) -> Option<Given> {
        let text = text.trim_end_matches(" const");
        let is_pointer = text.ends_with(['*', '&']) || is_function(text);
        let known = self.ty(text);
        if is_pointer || known.as_ref().is_some_and(|t| !matches!(t, CType::Record(_) | CType::Void)) {
            return Some(Given::Values(vec![known?]));
        }
        let t = known.unwrap_or(CType::Void);
        let visual = self.library == Library::Visual;
        if visual && self.image.abi == Abi::X86 {
            // The whole object is on the stack.
            return None;
        }
        if self.is_large(text) {
            return Some(Given::Address(t));
        }
        if text.starts_with("std::basic_string_view<") {
            if self.image.abi == Abi::Win64 {
                return Some(Given::Address(t));
            }
            let (number, text) = (CType::Int(self.word, false), CType::Char.pointer());
            return Some(Given::Values(if self.library == Library::Gnu { vec![number, text] } else { vec![text, number] }));
        }
        // Any object takes one place: itself or its address.
        (visual && self.image.abi == Abi::Win64).then(|| Given::Values(vec![CType::Int(8, true)]))
    }

    fn function(&self, name: &str, d: &Decoded) -> Option<Declared> {
        let texts = d.params.as_ref()?;
        let visual = self.library == Library::Visual;
        if matches!(d.role, Role::Table | Role::Description | Role::Thunk) || !visual && d.path[0] != "std" && !matches!(d.role, Role::Constructor | Role::Destructor) {
            return None;
        }
        let object = has_object(d);
        let class = d.class().unwrap_or_default();
        let mut params = Vec::new();
        if object {
            params.push(self.ty(&class).unwrap_or(CType::Void).pointer());
        }
        // The part of an object that others share is made with a table.
        let shares = words(d).iter().rev().nth(1).is_some_and(|c| c.ends_with("stream"));
        if !visual && shares && ["C2E", "D2E"].iter().any(|c| name.contains(c)) {
            params.push(CType::Void.pointer());
        }
        let variadic = texts.last().is_some_and(|p| p == "...");
        for p in texts.iter().filter(|p| *p != "...") {
            match self.given(p)? {
                Given::Values(list) => params.extend(list),
                Given::Address(t) => params.push(t.pointer()),
            }
        }
        if visual && shares && d.role == Role::Constructor {
            // Whether to make what other objects can share.
            params.push(CType::Int(4, true));
        }
        let mut hidden = None;
        let result = match self.result(d, object) {
            // Visual C++ gives the object back.
            _ if visual && object && d.role == Role::Constructor => params[0].clone(),
            Some(Given::Values(t)) => t.into_iter().next().unwrap_or(CType::Void),
            Some(Given::Address(t)) => {
                // Visual C++ puts the object first.
                let at = usize::from(object && self.image.format == Format::Pe && (visual || self.image.abi == Abi::X86));
                params.insert(at, t.clone().pointer());
                hidden = Some(at);
                if self.image.abi == Abi::Arm64 { CType::Void } else { t.pointer() }
            }
            None => CType::Int(self.word, true),
        };
        Some(Declared { result, params, variadic, hidden })
    }

    fn result(&self, d: &Decoded, object: bool) -> Option<Given> {
        let value = |t: CType| Some(Given::Values(vec![t]));
        if matches!(d.role, Role::Constructor | Role::Destructor | Role::Deleter) {
            return value(CType::Void);
        }
        if let Some(text) = &d.result {
            let known = self.ty(text);
            let visual = self.library == Library::Visual;
            let plain = text.ends_with(['*', '&']) || known.as_ref().is_some_and(|t| !matches!(t, CType::Record(_)));
            if plain {
                return value(known?);
            }
            // Methods give all their objects by address. Most other classes
            // have a constructor, and are given in the same way.
            if visual && (object || !text.contains("string_view")) || self.is_large(text) {
                return Some(Given::Address(known.unwrap_or(CType::Void)));
            }
            return None;
        }
        self.usual_result(d)
    }

    /// The names of GCC do not have the results of methods.
    fn usual_result(&self, d: &Decoded) -> Option<Given> {
        let words = words(d);
        let [.., class, name] = words[..] else { return None };
        let class = class.trim_start_matches('w');
        let own = || self.ty(&d.class()?).map(CType::pointer);
        let of = |tag: &str| {
            let wide = if words[words.len() - 2].starts_with('w') { "wchar_t" } else { "char" };
            self.ty(&format!("std::basic_{tag}<{wide}>")).map(CType::pointer)
        };
        let number = CType::Int(self.word, false);
        let flag = CType::Int(1, false);
        let params = d.params.as_deref().unwrap_or_default();
        let is_output = matches!(class, "ostream" | "ofstream" | "ostringstream");
        let is_input = matches!(class, "istream" | "ifstream" | "istringstream");
        let t = match (class, name) {
            (_, "what") => CType::Char.pointer(),
            (_, n) if n.starts_with("__throw_") => CType::Void,
            ("std", "terminate" | "_Rb_tree_insert_and_rebalance" | "ios_base_library_init") => CType::Void,
            ("std", "_Rb_tree_increment" | "_Rb_tree_decrement" | "_Rb_tree_rebalance_for_erase") => self.ty("std::_Rb_tree_node_base")?.pointer(),
            ("std", "uncaught_exception") => flag,
            ("std", "uncaught_exceptions") => CType::Int(4, true),
            ("string", "operator_assign" | "operator_add_to" | "append" | "assign" | "replace" | "_M_append" | "_M_replace" | "_M_replace_aux") => own()?,
            ("string", "insert" | "erase") if !params.iter().any(|p| p.contains("__normal_iterator")) => own()?,
            ("string", "size" | "length" | "capacity" | "max_size" | "copy") => number,
            ("string", n) if n == "rfind" || n.starts_with("find") => number,
            ("string", "compare") => CType::Int(4, true),
            ("string", "empty" | "starts_with" | "ends_with") => flag,
            ("string", "c_str" | "data" | "_M_data" | "_M_create" | "at" | "operator_index" | "front" | "back" | "begin" | "end") => match self.ty(&d.class()?)? {
                CType::Record(n) => self.found.borrow().iter().find(|s| s.name == n)?.record.fields.iter().find(|f| f.name == "text")?.t.clone(),
                _ => return None,
            },
            ("string", "swap" | "clear" | "reserve" | "resize" | "push_back" | "pop_back" | "shrink_to_fit") => CType::Void,
            ("string", n) if n.starts_with("_M_") && !n.contains("iter") => CType::Void,
            ("string", "substr") => return Some(Given::Address(self.ty(&d.class()?)?)),
            ("ostringstream" | "istringstream" | "stringstream" | "stringbuf", "str") if params.is_empty() => {
                // Both have the strings of the same time.
                let version = if d.full.contains("__cxx11") { "__cxx11::" } else { "" };
                let wide = if words[words.len() - 2].starts_with('w') { "wchar_t" } else { "char" };
                return Some(Given::Address(self.ty(&format!("std::{version}basic_string<{wide}>"))?));
            }
            ("ostringstream" | "istringstream" | "stringstream" | "stringbuf", "str") => CType::Void,
            (_, "operator_shift_left" | "put" | "write" | "flush" | "seekp" | "_M_insert" | "_M_write") if is_output => of("ostream")?,
            (_, "operator_shift_right" | "getline" | "ignore" | "read" | "putback" | "unget" | "seekg" | "_M_extract") if is_input => of("istream")?,
            (_, "get") if is_input && !params.is_empty() => of("istream")?,
            (_, "get" | "peek") if is_input => CType::Int(4, true),
            ("filebuf", "open" | "close") => own()?,
            (_, "is_open") => flag,
            ("ofstream" | "ifstream" | "fstream", "open" | "close") => CType::Void,
            ("ios", "good" | "eof" | "fail" | "bad" | "operator_not" | "to_bool") => flag,
            ("ios", "rdstate") => CType::Int(4, true),
            ("ios", "init" | "clear" | "setstate" | "_M_setstate" | "_M_cache_locale") => CType::Void,
            ("ios", "widen" | "fill" | "narrow") => CType::Char,
            ("ios", "rdbuf") => of("streambuf")?,
            ("ios", "tie") => of("ostream")?,
            ("ctype", "_M_widen_init" | "_M_narrow_init") => CType::Void,
            ("locale", "operator_assign") => own()?,
            ("locale", "name") => return Some(Given::Address(self.ty("std::__cxx11::basic_string<char>")?)),
            ("thread", "join" | "detach" | "_M_start_thread") | ("condition_variable", _) => CType::Void,
            _ => return None,
        };
        Some(Given::Values(vec![t]))
    }
}

/// What a list has, in its name.
fn element_name(t: &CType) -> Option<String> {
    Some(match t {
        CType::Record(n) => n.trim_start_matches("struct ").trim_start_matches("std_").to_string(),
        CType::Char => "char".into(),
        CType::Int(4, true) => "int".into(),
        CType::Int(..) | CType::Float(_) => t.name().replace(' ', "_"),
        CType::Pointer(t) => format!("{}_pointer", element_name(t)?),
        _ => return None,
    })
}

/// A name for variables of a class.
fn short_name(class: &str) -> &'static str {
    match class {
        "string" | "string_view" => "text",
        "vector" => "list",
        "list" | "forward_list" | "deque" => "queue",
        "map" | "multimap" | "unordered_map" | "unordered_multimap" => "map",
        "set" | "multiset" | "unordered_set" | "unordered_multiset" => "set",
        "function" => "action",
        "locale" => "locale",
        "path" => "path",
        "thread" => "thread",
        "shared_ptr" | "weak_ptr" => "shared",
        c if c.ends_with("stream") => "stream",
        "_Rb_tree" => "map",
        "_Rb_tree_node_base" | "_List_node_base" => "node",
        _ => "object",
    }
}
