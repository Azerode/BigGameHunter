//! Writes C source files.

use super::ir::*;
use super::joined::{Joined, Places, Target};
use super::signature::Place;
use super::links::{self, mark, Callback, Called, Link};
use super::phrases::ERRORS;
use crate::packs::Phrase;
use crate::progress;
use super::structure::{structure, Catch, Node};
use super::types::{element_of, infer_all, split, Shared, Typed};
use super::{Alone, Body, Context, Hidden};
use crate::classes::Slot;
use crate::ctype::{CType, INVALID_HANDLE};
use crate::image::{Format, Image};
use crate::objects::{is_variant, variant, Action};
use crate::symbols::{whole, Group, NamedValues, Part, Step};
use crate::model::{relative_entry, relative_table, Function, IMPORTED};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Write;

pub struct SourceFile {
    pub name: String,
    pub text: String,
    /// Machine code behind the lines that have some.
    pub links: Vec<Link>,
}

/// What the report says about one function.
pub struct Summary {
    pub addr: u64,
    pub name: String,
    pub level: &'static str,
    pub notes: Vec<String>,
    /// Jumps that no loop or test could express.
    pub gotos: usize,
    /// Characters of its C.
    pub size: usize,
}

#[derive(Default)]
pub struct Output {
    pub files: Vec<SourceFile>,
    pub functions: Vec<Summary>,
    /// Decisions of the user that found nothing to apply to.
    pub refused: Vec<String>,
    pub calls: Vec<Called>,
    /// Addresses of data, and the functions that use them.
    pub uses: Vec<(u64, u64)>,
    /// Functions given to a library, which calls them later.
    pub callbacks: Vec<Callback>,
    /// Definitions of the global data.
    pub data: Vec<String>,
    /// First line, counted from 0, and number of lines of each function, for
    /// languages where functions are inside something else.
    pub places: BTreeMap<u64, (usize, usize)>,
    /// Functions whose code is written inside another one, which comes second.
    pub pieces: BTreeMap<u64, u64>,
    /// The types that hold the functions, for these languages, in the order of
    /// the lines.
    pub types: Vec<TypePlace>,
    /// Line, counted from 0, that gives its name to what is not a function
    /// with code, for these languages.
    pub items: BTreeMap<u64, usize>,
    /// The variables of each function, for these languages.
    pub locals: BTreeMap<u64, BTreeSet<String>>,
}

/// Where a type is written.
#[derive(Debug, Clone, PartialEq)]
pub struct TypePlace {
    pub name: String,
    /// What it is inside, empty when it stands alone.
    pub space: String,
    /// First line, counted from 0, and number of lines.
    pub first: usize,
    pub count: usize,
}

/// What is known about all the functions together, for several writings.
pub struct Prepared {
    typed: Vec<Typed>,
    shared: Shared,
    globals: BTreeMap<u64, Global>,
    /// The names of `globals`, which no variable of a function can have.
    names: HashSet<String>,
    joined: Joined,
    /// Declarations of functions written elsewhere.
    prototypes: std::sync::Mutex<BTreeMap<u64, String>>,
}

pub fn prepare(cx: &Context, bodies: &[Body]) -> Prepared {
    let (typed, shared) = infer_all(bodies, cx);
    let globals = plan_globals(cx, &shared);
    let names = globals.values().map(|g| g.name.clone()).collect();
    let joined = Joined::find(cx, bodies, &shared);
    Prepared { typed, shared, globals, names, joined, prototypes: Default::default() }
}

/// Byte `n` of an expression of 8 bytes, when it is negative.
fn negative_byte(e: &Expr, n: u64) -> Option<&Expr> {
    let Expr::Cast(Cast::Zext, 1, 2 | 4, e) = e else { return None };
    let Expr::Bin(Bin::SLt, 1, byte, zero) = &**e else { return None };
    let Expr::Cast(Cast::Trunc, 8, 1, whole) = &**byte else { return None };
    match &**whole {
        _ if !zero.is_const(0) => None,
        x if n == 0 => Some(x),
        Expr::Bin(Bin::Shr, 8, x, by) if by.is_const(8 * n) => Some(x),
        _ => None,
    }
}

/// The two halves of a vector, when an expression gathers the sign of each of
/// its 16 bytes.
fn sign_bits(e: &Expr) -> Option<(&Expr, &Expr)> {
    const BYTES: u64 = 16;
    let mut rest = e;
    let mut halves: [Option<&Expr>; 2] = [None; 2];
    for n in (0..BYTES).rev() {
        let bit = match rest {
            Expr::Bin(Bin::Or, _, before, bit) if n > 0 => {
                rest = before;
                &**bit
            }
            _ if n == 0 => rest,
            _ => return None,
        };
        let byte = match bit {
            Expr::Bin(Bin::Shl, _, byte, by) if by.is_const(n) => byte,
            _ if n == 0 => bit,
            _ => return None,
        };
        let half = &mut halves[(n / 8) as usize];
        let found = negative_byte(byte, n % 8)?;
        if half.is_some_and(|h| h != found) {
            return None;
        }
        *half = Some(found);
    }
    halves[0].zip(halves[1])
}

/// A result without what other code left in the high part of its register.
fn known_bits(e: &Expr) -> std::borrow::Cow<'_, Expr> {
    use std::borrow::Cow;
    let left = |e: &Expr| match e {
        Expr::Bin(Bin::And, _, a, m) => matches!(**a, Expr::Unknown(..)) && m.as_const().is_some_and(|m| m & 0xff == 0),
        _ => false,
    };
    match e {
        e if left(e) => Cow::Owned(Expr::int(0, 1)),
        Expr::Bin(Bin::Or, _, a, b) if left(a) => Cow::Borrowed(b),
        _ => Cow::Borrowed(e),
    }
}

/// The text stored at an address, when it looks like a string.
pub fn string_at(image: &Image, addr: u64) -> Option<String> {
    if let Some(text) = image.texts.get(&addr).or_else(|| image.told.written.get(&addr)) {
        return Some(text.clone());
    }
    let section = image.section_at(addr)?;
    if section.write || section.exec {
        return None;
    }
    if !image.told.lengths.is_empty() {
        let length = *image.told.lengths.get(&addr)?;
        let bytes = image.bytes_at(addr).get(..usize::try_from(length).ok()?)?;
        return std::str::from_utf8(bytes).ok().map(str::to_string);
    }
    let text = image.c_string(addr)?;
    // Zeros at the start of a number.
    if text.is_empty() && addr % 4 == 0 && image.bytes_at(addr).starts_with(&[0; 4]) {
        return None;
    }
    (!text.contains('\u{fffd}')).then_some(text)
}

/// A constant text of a known length.
pub fn text_of(image: &Image, addr: u64, length: u64) -> Option<String> {
    /// A number found by chance next to an address must not show a whole file.
    const LONGEST: u64 = 1 << 12;
    let section = image.section_at(addr).filter(|s| !s.write && !s.exec && length > 0 && length <= LONGEST);
    let bytes = section.and_then(|_| image.bytes_at(addr).get(..length as usize))?;
    let text = std::str::from_utf8(bytes).ok()?;
    let printable = |c: char| !c.is_control() || matches!(c, '\n' | '\t' | '\r' | '\x1b');
    text.chars().all(printable).then(|| text.to_string())
}

pub fn quote(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => {
                let _ = write!(out, "\\{:03o}", c as u32);
            }
            // Avoids trigraphs.
            '?' if out.ends_with('?') => out.push_str("\\?"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Type of a constant text of two bytes per character.
pub fn wide_text() -> CType {
    CType::Named("wchar_t".into()).pointer()
}

fn character(c: u64) -> Option<String> {
    let c = u8::try_from(c).ok()?;
    Some(match c {
        b'\n' => "'\\n'".to_string(),
        b'\t' => "'\\t'".to_string(),
        b'\r' => "'\\r'".to_string(),
        b'\\' => "'\\\\'".to_string(),
        b'\'' => "'\\''".to_string(),
        0x20..=0x7e => format!("'{}'", c as char),
        _ => return None,
    })
}

/// Everything shared by the files being written.
struct Files<'a> {
    cx: &'a Context<'a>,
    hidden: &'a [Hidden],
    shared: &'a Shared,
    joined: &'a Joined,
    headers: RefCell<BTreeSet<&'static str>>,
    helpers: RefCell<BTreeSet<&'static str>>,
    /// Library functions without a known declaration.
    unknown: RefCell<BTreeSet<String>>,
    /// Classes of the objects that are made or thrown.
    thrown: RefCell<BTreeSet<String>>,
    /// Functions called but not decompiled.
    missing: RefCell<BTreeSet<u64>>,
    /// Type and element count of each global.
    globals: &'a BTreeMap<u64, Global>,
    names: &'a HashSet<String>,
    /// Those that the C written so far uses.
    used: RefCell<BTreeSet<u64>>,
    refused: RefCell<Vec<String>>,
}

impl Files<'_> {
    /// Takes what writing a function needed.
    fn add(&self, other: Files) {
        self.headers.borrow_mut().extend(other.headers.take());
        self.helpers.borrow_mut().extend(other.helpers.take());
        self.unknown.borrow_mut().extend(other.unknown.take());
        self.thrown.borrow_mut().extend(other.thrown.take());
        self.missing.borrow_mut().extend(other.missing.take());
        self.used.borrow_mut().extend(other.used.take());
        self.refused.borrow_mut().extend(other.refused.take());
    }
}

struct Global {
    name: String,
    element: CType,
    count: u64,
    /// Written without brackets.
    scalar: bool,
    /// Declared by a library header.
    library: bool,
}

/// Helper functions that the output may need.
/// Lets a compiler accept pointers to functions that are not declared as the
/// functions themselves.
const POINTERS: &str = "pointers";

const HELPERS: &[(&str, &str)] = &[
    ("text", "// A text: its address and its length.\n#define text(p, n) (struct string){p, n}"),
    ("list", "// A list that is full: its address, and how many values it has.\n#define list(p, n) (struct slice){p, n, n}"),
    ("try", "// C has no exceptions: this only lets a compiler read the code. Nothing is caught.\n#define try if (1)\n#define catch(...) else if (0)"),
    ("throw", "// Stops the program there.\n#define throw while (1)"),
    ("new", "// Makes an object: takes memory for it, then calls its constructor.\n#define new"),
    ("delete", "// Destroys an object, then gives its memory back.\n#define delete (void)"),
    ("bgh_rol8", "static inline uint8_t bgh_rol8(uint8_t x, int n) { n &= 7; return x << n | x >> (-n & 7); }"),
    ("bgh_rol16", "static inline uint16_t bgh_rol16(uint16_t x, int n) { n &= 15; return x << n | x >> (-n & 15); }"),
    ("bgh_rol32", "static inline uint32_t bgh_rol32(uint32_t x, int n) { return x << (n & 31) | x >> (-n & 31); }"),
    ("bgh_rol64", "static inline uint64_t bgh_rol64(uint64_t x, int n) { return x << (n & 63) | x >> (-n & 63); }"),
    ("bgh_ror8", "static inline uint8_t bgh_ror8(uint8_t x, int n) { n &= 7; return x >> n | x << (-n & 7); }"),
    ("bgh_ror16", "static inline uint16_t bgh_ror16(uint16_t x, int n) { n &= 15; return x >> n | x << (-n & 15); }"),
    ("bgh_ror32", "static inline uint32_t bgh_ror32(uint32_t x, int n) { return x >> (n & 31) | x << (-n & 31); }"),
    ("bgh_ror64", "static inline uint64_t bgh_ror64(uint64_t x, int n) { return x >> (n & 63) | x << (-n & 63); }"),
    ("bgh_clz32", "static inline int bgh_clz32(uint32_t x) { return x ? __builtin_clz(x) : 32; }"),
    ("bgh_clz64", "static inline int bgh_clz64(uint64_t x) { return x ? __builtin_clzll(x) : 64; }"),
    ("bgh_ctz32", "static inline int bgh_ctz32(uint32_t x) { return x ? __builtin_ctz(x) : 32; }"),
    ("bgh_ctz64", "static inline int bgh_ctz64(uint64_t x) { return x ? __builtin_ctzll(x) : 64; }"),
    ("bgh_reverse_bits32", "static inline uint32_t bgh_reverse_bits32(uint32_t x) { uint32_t y = 0; for (int i = 0; i < 32; i++) y |= (x >> i & 1) << (31 - i); return y; }"),
    ("bgh_reverse_bits64", "static inline uint64_t bgh_reverse_bits64(uint64_t x) { uint64_t y = 0; for (int i = 0; i < 64; i++) y |= (x >> i & 1) << (63 - i); return y; }"),
    ("bgh_signs", "static inline int bgh_signs(uint64_t low, uint64_t high) { int n = 0; for (int i = 0; i < 8; i++) n |= (low >> (8 * i + 7) & 1) << i | (high >> (8 * i + 7) & 1) << (i + 8); return n; }"),
    ("bgh_float_bits", "static inline uint32_t bgh_float_bits(float x) { uint32_t n; memcpy(&n, &x, 4); return n; }"),
    ("bgh_double_bits", "static inline uint64_t bgh_double_bits(double x) { uint64_t n; memcpy(&n, &x, 8); return n; }"),
    ("bgh_bits_float", "static inline float bgh_bits_float(uint32_t n) { float x; memcpy(&x, &n, 4); return x; }"),
    ("bgh_bits_double", "static inline double bgh_bits_double(uint64_t n) { double x; memcpy(&x, &n, 8); return x; }"),
    ("bgh_fstatus", "static inline unsigned bgh_fstatus(double x, double y) { return x < y ? 0x100 : x == y ? 0x4000 : x > y ? 0 : 0x4500; }"),
    ("bgh_trap", "// Stops the program: the compiler knows that this place is never reached, or that\n// the program cannot go on.\nstatic inline void bgh_trap(void) { __builtin_trap(); }"),
    ("bgh_fill16", "static inline void bgh_fill16(void *p, uint16_t x, size_t bytes) { for (size_t i = 0; i < bytes / 2; i++) ((uint16_t *)p)[i] = x; }"),
    ("bgh_fill32", "static inline void bgh_fill32(void *p, uint32_t x, size_t bytes) { for (size_t i = 0; i < bytes / 4; i++) ((uint32_t *)p)[i] = x; }"),
    ("bgh_fill64", "static inline void bgh_fill64(void *p, uint64_t x, size_t bytes) { for (size_t i = 0; i < bytes / 8; i++) ((uint64_t *)p)[i] = x; }"),
];

impl Files<'_> {
    fn helper(&self, name: &'static str) -> &'static str {
        self.helpers.borrow_mut().insert(name);
        if name.contains("bits") {
            self.header("string.h");
        }
        name
    }

    fn float(&self, v: f64, size: u8) -> String {
        if !v.is_finite() {
            self.header("math.h");
            let name = if v.is_nan() { "NAN" } else { "INFINITY" };
            return if v < 0.0 { format!("-{name}") } else { name.to_string() };
        }
        if size == 4 { format!("{:?}f", v as f32) } else { format!("{v:?}") }
    }

    /// Makes sure that a function of a library is declared.
    fn mention_library(&self, name: &str) {
        match self.cx.program.pack.system_header(name, &self.cx.program.image) {
            Some(h) => self.header(h),
            None => {
                self.unknown.borrow_mut().insert(name.to_string());
            }
        }
    }

    fn header(&self, name: &'static str) {
        self.headers.borrow_mut().insert(name);
    }

    fn global_at(&self, addr: u64) -> Option<(u64, &Global)> {
        let (&start, g) = self.globals.range(..=addr).next_back()?;
        let inside = addr < start + (g.count * self.size(&g.element)).max(1);
        inside.then(|| {
            self.used.borrow_mut().insert(start);
            (start, g)
        })
    }

    /// A value stored in the program, written as C.
    fn constant(&self, v: u64, t: &CType) -> String {
        match t {
            CType::Float(4) => self.float(f64::from(f32::from_bits(v as u32)), 4),
            CType::Float(_) => self.float(f64::from_bits(v), 8),
            CType::Int(s, signed) => literal(v, *s, *signed).s,
            CType::Listed(list, s, signed) => self.named_value(v, list, *s).map_or_else(|| literal(v, *s, *signed).s, |t| t.s),
            CType::Char => character(v).unwrap_or_else(|| literal(v, 1, true).s),
            _ if v == 0 => "0".to_string(),
            _ => pointer_value(self, v, t),
        }
    }

    /// Values with names, from the program or from a library.
    fn list(&self, name: &str) -> Option<&NamedValues> {
        let program = self.cx.program;
        program.symbols.lists.get(name).or_else(|| program.pack.named_values(name))
    }

    /// The name of a value, or the names of its bits.
    fn named_value(&self, v: u64, list: &str, size: u8) -> Option<Text> {
        let values = self.list(list)?;
        let v = v & mask(size);
        let (s, precedence) = match values.name(v) {
            Some(name) => (name.to_string(), ATOM),
            None => {
                let bits = values.bits(v)?;
                (bits.join(" | "), if bits.len() > 1 { 5 } else { ATOM })
            }
        };
        Some(Text { constant: Some(v), ..Text::new(s, precedence, int(size, true)) })
    }

    /// Address of a described part of a global variable.
    fn nested(&self, start: u64, g: &Global, distance: u64) -> Option<(String, CType)> {
        let symbols = &self.cx.program.symbols;
        symbols.variables.get(&start)?;
        let whole = CType::Array(Box::new(g.element.clone()), g.count);
        let (steps, t) = symbols.path(if g.scalar { &g.element } else { &whole }, distance, &[], Part::Address)?;
        if distance == 0 {
            return Some((if g.scalar { format!("&{}", g.name) } else { g.name.clone() }, t));
        }
        let path: String = steps
            .iter()
            .map(|s| match s {
                Step::Field(name) => format!(".{name}"),
                Step::Index(n, _) => format!("[{n}]"),
            })
            .collect();
        let amp = if matches!(t, CType::Array(..)) { "" } else { "&" };
        Some((format!("{amp}{}{path}", g.name), t))
    }

    /// Size of a type in bytes, structures included.
    fn size(&self, t: &CType) -> u64 {
        self.cx.program.symbols.size(t)
    }
}

// Operator precedence, from loosest to tightest.
const TERNARY: u8 = 2;
const UNARY: u8 = 13;
const POSTFIX: u8 = 14;
const ATOM: u8 = 15;

fn operator_precedence(symbol: &str) -> u8 {
    match symbol {
        "*" | "/" | "%" => 12,
        "+" | "-" => 11,
        "<" | ">" | "<=" | ">=" => 9,
        "==" | "!=" => 8,
        "&" => 7,
        "^" => 6,
        _ => 5,
    }
}

/// A type whose values have names, as a number and the name of its list.
fn apart(t: CType) -> (CType, Option<String>) {
    match t {
        CType::Listed(list, size, signed) => (CType::Int(size, signed), Some(list)),
        t => (t, None),
    }
}

/// A piece of C text with what is needed to combine it safely.
#[derive(Clone)]
struct Text {
    s: String,
    precedence: u8,
    t: CType,
    /// False when bits above the size of `t` may be wrong, as in `a + b` on bytes.
    exact: bool,
    constant: Option<u64>,
    /// The list that names the values of this number.
    list: Option<String>,
}

impl Text {
    fn new(s: impl Into<String>, precedence: u8, t: CType) -> Text {
        let (t, list) = apart(t);
        Text { s: s.into(), precedence, t, exact: true, constant: None, list }
    }

    /// The same text with another type.
    fn typed(self, t: CType) -> Text {
        let (t, list) = apart(t);
        Text { t, list, ..self }
    }

    /// The type of a place, with its list of names.
    fn whole_type(&self) -> CType {
        match (&self.t, &self.list) {
            (CType::Int(size, signed), Some(list)) => CType::Listed(list.clone(), *size, *signed),
            (t, _) => t.clone(),
        }
    }

    /// The text, in parentheses when the context binds tighter.
    fn at(&self, precedence: u8) -> String {
        if self.precedence < precedence { format!("({})", self.s) } else { self.s.clone() }
    }

    fn cast(self, t: CType) -> Text {
        let list = self.list.clone().filter(|_| matches!(t, CType::Int(..)));
        Text { list, ..Text::new(format!("({}){}", t.name(), self.at(UNARY)), UNARY, t) }
    }
}

fn int(size: u8, signed: bool) -> CType {
    CType::Int(size, signed)
}

fn literal(v: u64, size: u8, signed: bool) -> Text {
    let value = sign_extend(v, size);
    let s = if signed || size < 4 {
        let value = if signed { value } else { (v & mask(size)) as i64 };
        if value == i64::MIN {
            "INT64_MIN".to_string()
        } else if value == i64::from(i32::MIN) {
            "INT32_MIN".to_string()
        } else if i32::try_from(value).is_ok() {
            if value > 0xffff && value & 0xff == 0 || value > 0xfff_ffff { format!("0x{value:x}") } else { value.to_string() }
        } else {
            format!("{value}LL")
        }
    } else {
        let v = v & mask(size);
        if v <= 9999 {
            v.to_string()
        } else if size == 8 && v > u64::from(u32::MAX) {
            format!("0x{v:x}ULL")
        } else {
            format!("0x{v:x}u")
        }
    };
    let precedence = if s.starts_with('-') { UNARY } else { ATOM };
    Text { s, precedence, t: int(size, signed), exact: true, constant: Some(v & mask(size)), list: None }
}

/// The text that a number is, when code handles several letters at once.
fn letters(v: u64, size: u8) -> Option<String> {
    let bytes = v.to_le_bytes();
    let text = std::str::from_utf8(&bytes[..size.into()]).ok()?;
    let usual = |c: char| c.is_ascii_alphanumeric() || " _-./:,=".contains(c);
    (size > 1 && text.chars().all(usual) && text.chars().any(|c| c.is_ascii_alphabetic())).then(|| quote(text))
}

struct Printer<'a> {
    files: &'a Files<'a>,
    body: &'a Body,
    typed: &'a Typed,
    names: Vec<String>,
    object_names: Vec<String>,
    /// Values that take several variables, and their names.
    places: Places,
    set_names: Vec<String>,
    /// Variables that receive the results of calls after the first one.
    wanted: BTreeMap<(u64, usize), VarId>,
    unknown: RefCell<bool>,
    asm: RefCell<bool>,
    /// What the functions receive whose address is in a variable.
    received: BTreeMap<VarId, Vec<CType>>,
    /// Places inside a text, with the start of that text.
    inside: BTreeMap<u64, (u64, bool)>,
    /// The text being written is that of a comparison.
    comparing: Cell<bool>,
}

impl Printer<'_> {
    /// Size of an address in the program.
    fn word(&self) -> u8 {
        self.body.func.word
    }

    /// The integer that can hold an address.
    fn address_int(&self) -> CType {
        int(self.word(), true)
    }

    fn is_pointer(&self, e: &Expr) -> bool {
        match e {
            Expr::Var(v) => matches!(self.typed.vars[*v], CType::Pointer(_)),
            Expr::Load { size, float: false, addr } if *size == self.word() => {
                !matches!(**addr, Expr::Stack(_)) && matches!(self.expr(e).t, CType::Pointer(_))
            }
            Expr::Call(_) => matches!(self.expr(e).t, CType::Pointer(_)),
            _ => false,
        }
    }

    /// The base of an address: text, element type, and distance from its start.
    fn base(&self, e: &Expr) -> Option<Base> {
        match e {
            Expr::Stack(k) => {
                let i = self.body.object_index(*k)?;
                Some(self.object_base(i, *k))
            }
            Expr::Addr(a) => {
                let (start, g) = self.files.global_at(*a)?;
                Some(Base {
                    text: Text::new(g.name.clone(), ATOM, g.element.clone().pointer()),
                    element: g.element.clone(),
                    delta: (*a - start) as i64,
                    kind: if g.scalar { Kind::Scalar } else { Kind::Array },
                })
            }
            _ => {
                let text = self.expr(e);
                let CType::Pointer(element) = text.t.clone() else { return None };
                // The header declares the functions that make values as giving a number.
                let made = matches!(e, Expr::Call(c) if self.made(c));
                let text = if made { let t = text.t.clone(); text.cast(t) } else { text };
                Some(Base { text, element: *element, delta: 0, kind: Kind::Pointer })
            }
        }
    }

    /// If the function called is one of the runtime that makes a value of a type
    /// given as an argument.
    fn made(&self, c: &Call) -> bool {
        matches!(c.callee, Callee::Address(a) if self.files.cx.program.image.told.makers.contains_key(&a))
    }

    fn object_base(&self, i: usize, k: i64) -> Base {
        let element = self.typed.objects[i].clone();
        let o = &self.body.objects[i];
        let local = self.body.local_object(i);
        let array = local.is_some_and(|l| matches!(l.t, CType::Array(..)));
        let start = local.is_some_and(|l| l.end < o.end || matches!(l.t, CType::Record(_)));
        let scalar = start || !array && o.end - o.start == self.files.size(&element) as i64;
        Base {
            text: Text::new(self.object_names[i].clone(), ATOM, element.clone().pointer()),
            element,
            delta: k - o.start,
            kind: if scalar { Kind::Scalar } else { Kind::Array },
        }
    }

    /// An index expression. Extensions are implicit in C.
    fn index(&self, e: &Expr) -> Text {
        match e {
            Expr::Cast(Cast::Sext, from, to, x) if *to == self.word() => self.typed_int(x, *from, true),
            Expr::Cast(Cast::Zext, from, to, x) if *to == self.word() => self.typed_int(x, *from, false),
            _ => self.typed_int(e, self.word(), true),
        }
    }

    /// Sum of scaled terms and a constant, in units of `unit` bytes.
    fn offset(&self, terms: &[(&Expr, u64)], offset: i64, unit: u64) -> Option<Text> {
        let unit_signed = unit as i64;
        if unit == 0 || offset % unit_signed != 0 || terms.iter().any(|t| t.1 as i64 % unit_signed != 0) {
            return None;
        }
        let mut out: Option<Text> = None;
        for (e, scale) in terms {
            let factor = *scale as i64 / unit_signed;
            let mut t = self.index(e);
            if factor == -1 {
                t = Text::new(format!("-{}", t.at(UNARY)), UNARY, self.address_int());
            } else if factor != 1 {
                // Multiply in 64 bits, as the processor does.
                let wide = if t.t.size(self.word()) < self.word() { t.cast(self.address_int()) } else { t };
                t = Text::new(format!("{} * {factor}", wide.at(11)), 11, self.address_int());
            }
            out = Some(match out {
                None => t,
                Some(o) => {
                    let o = if o.t.size(self.word()) < self.word() && t.t.size(self.word()) < self.word() { o.cast(self.address_int()) } else { o };
                    Text::new(format!("{} + {}", o.at(10), t.at(11)), 10, self.address_int())
                }
            });
        }
        let constant = offset / unit_signed;
        Some(match out {
            None => literal(constant as u64, self.word(), true),
            Some(o) if constant == 0 => o,
            Some(o) => {
                let sign = if constant < 0 { '-' } else { '+' };
                // `i + 1` cannot wrap in the original, where the index was extended first.
                let t = o.t.clone();
                Text::new(format!("{} {sign} {}", o.at(10), constant.unsigned_abs()), 10, t)
            }
        })
    }

    /// Text for memory that the symbols describe as a value of this kind.
    fn known_place(&self, addr: &Expr, size: u8, float: bool) -> Option<Text> {
        self.known_part(addr, Part::Value(size, float))
    }

    fn known_part(&self, addr: &Expr, wanted: Part) -> Option<Text> {
        let parts = split(addr, &|e| self.is_pointer(e));
        let base = self.base(parts.base?)?;
        self.part(&base, &parts.terms, parts.offset.wrapping_add(base.delta), wanted)
    }

    /// The field of a few bits that a mask selects, with the position it has in
    /// the value read.
    fn bit_field(&self, e: &Expr, mask: u64) -> Option<(Text, u32)> {
        let (e, mut limit) = without_casts(e);
        let (load, moved) = match e {
            Expr::Bin(Bin::Shr | Bin::Sar, size, x, n) => {
                limit = limit.min(u32::from(*size) * 8);
                let (x, inner) = without_casts(x);
                let n = u32::try_from(n.as_const()?).ok()?;
                limit = limit.min(inner.checked_sub(n)?);
                (x, n)
            }
            _ => (e, 0),
        };
        let (low, count) = (mask.trailing_zeros(), mask.count_ones());
        if mask == 0 || mask >> low != u64::MAX >> (64 - count) || low + count > limit {
            return None;
        }
        Some((self.bits(load, low + moved, count)?, low))
    }

    fn bits(&self, load: &Expr, first: u32, count: u32) -> Option<Text> {
        let Expr::Load { addr, size, float: false } = load else { return None };
        if first + count > u32::from(*size) * 8 {
            return None;
        }
        self.known_part(addr, Part::Bits(first as u8, count as u8))
    }

    /// A signed field, which is moved to the top and back to repeat its sign.
    fn signed_bits(&self, size: u8, x: &Expr, back: &Expr) -> Option<Text> {
        let (x, limit) = without_casts(x);
        let Expr::Bin(Bin::Shl, _, x, up) = x else { return None };
        let (load, _) = without_casts(x);
        let (up, back, all) = (up.as_const()?, back.as_const()?, u64::from(size) * 8);
        if up > back || back >= all || u64::from(limit) < all {
            return None;
        }
        self.bits(load, (back - up) as u32, (all - back) as u32).filter(|t| t.t.is_signed())
    }

    /// A store that only changes one field of a few bits.
    fn bit_store(&self, addr: &Expr, size: u8, value: &Expr) -> Option<String> {
        if !self.files.cx.symbols() {
            return None;
        }
        let load = Expr::Load { addr: Box::new(addr.clone()), size, float: false };
        let old = |e: &Expr| *without_casts(e).0 == load;
        let all = u64::MAX >> (64 - u32::from(size) * 8);
        let field = |mask: u64| self.bit_field(&load, mask & all);
        let (value, limit) = without_casts(value);
        if limit < u32::from(size) * 8 {
            return None;
        }
        let Expr::Bin(op, _, a, b) = value else { return None };
        let c = b.as_const().map(|c| c & all);
        // Every bit of the field is set, or cleared.
        if old(a) && c.is_some() {
            return match op {
                Bin::Or => {
                    let (place, low) = field(c?)?;
                    let v = if place.t.is_signed() { "-1".to_string() } else { (c? >> low).to_string() };
                    let named = place.list.as_deref().and_then(|list| self.files.named_value(c? >> low, list, place.t.size(self.word())));
                    let v = named.map_or(v, |n| n.s);
                    Some(format!("{} = {v};", place.s))
                }
                Bin::And => Some(format!("{} = 0;", field(!c?)?.0.s)),
                _ => None,
            };
        }
        if *op != Bin::Or {
            return None;
        }
        let kept = |e: &Expr| match without_casts(e).0 {
            Expr::Bin(Bin::And, _, x, m) if old(x) => m.as_const().map(|m| !m & all),
            _ => None,
        };
        let (mask, new) = kept(a).map(|m| (m, b)).or_else(|| kept(b).map(|m| (m, a)))?;
        let (place, low) = field(mask)?;
        if let Some(c) = new.as_const().map(|c| c & all) {
            let count = mask.count_ones();
            let negative = place.t.is_signed() && c >> low >> (count - 1) == 1;
            let v = if negative { (c >> low) as i64 - (1 << count) } else { (c >> low) as i64 };
            let named = place.list.as_deref().and_then(|list| self.files.named_value(v as u64, list, place.t.size(self.word())));
            return (c & !mask == 0).then(|| format!("{} = {};", place.s, named.map_or(v.to_string(), |n| n.s)));
        }
        if possible_bits(new) & all & !mask != 0 {
            return None;
        }
        // The field drops the higher bits by itself.
        let mut x: &Expr = new;
        let mut moved = low == 0;
        loop {
            x = match x {
                Expr::Cast(Cast::Zext | Cast::Trunc, from, to, y) if u64::MAX >> (64 - u32::from(*from.min(to)) * 8) & mask == mask => y,
                Expr::Bin(Bin::And, _, y, m) if m.as_const().is_some_and(|m| m & mask == mask) => y,
                Expr::Bin(Bin::Shl, _, y, n) if !moved && n.is_const(low.into()) => {
                    moved = true;
                    y
                }
                Expr::Bin(Bin::Mul, _, y, n) if !moved && n.is_const(1 << low) => {
                    moved = true;
                    y
                }
                _ => break,
            };
            // After the move, the bits of the field start at zero.
            if moved && low > 0 {
                return Some(self.bit_assignment(&place, x, mask >> low));
            }
        }
        moved.then(|| self.bit_assignment(&place, x, mask))
    }

    fn bit_assignment(&self, place: &Text, mut x: &Expr, mask: u64) -> String {
        loop {
            x = match x {
                Expr::Cast(Cast::Zext | Cast::Trunc, from, to, y) if u64::MAX >> (64 - u32::from(*from.min(to)) * 8) & mask == mask => y,
                Expr::Bin(Bin::And, _, y, m) if m.as_const().is_some_and(|m| m & mask == mask) => y,
                _ => return format!("{} = {};", place.s, self.expr(x).s),
            }
        }
    }

    /// Text for the memory at an address.
    /// The number that has these bytes of a structure, and the first bit that the
    /// code reads there.
    fn around(&self, addr: &Expr, size: u8) -> Option<(Text, u32)> {
        let parts = split(addr, &|e| self.is_pointer(e));
        let base = self.base(parts.base?)?;
        let offset = parts.offset.wrapping_add(base.delta);
        let part = |offset, size| self.part(&base, &parts.terms, offset, Part::Value(size, false));
        if !matches!(base.element, CType::Record(_)) || offset < 0 || part(offset, size).is_some() {
            return None;
        }
        let sizes = [2u8, 4, 8].into_iter().filter(|s| *s > size);
        sizes.flat_map(|s| (0..s / size).map(move |n| (s, n * size))).find_map(|(wide, by)| {
            let whole = part(offset.checked_sub(by.into()).filter(|o| *o >= 0)?, wide)?;
            let number = matches!(whole.t, CType::Int(s, _) if s == wide);
            (number && whole.precedence == POSTFIX).then_some((whole, u32::from(by) * 8))
        })
    }

    /// The same for the test of some of its bits, which then have their place in
    /// the whole number.
    fn tested_bits(&self, e: &Expr, bits: u64) -> Option<Text> {
        let Expr::Load { addr, size, float: false } = without_casts(e).0 else { return None };
        let (whole, first) = self.around(addr, *size).filter(|_| bits <= mask(*size))?;
        let size = whole.t.size(self.word());
        let value = bits << first;
        let named = whole.list.as_deref().and_then(|list| self.named_bits(value, list, size));
        let number = || Text::new(if value > 9 { format!("0x{value:x}") } else { value.to_string() }, ATOM, int(size, false));
        let t = whole.t.clone();
        Some(self.binary("&", 7, whole, named.unwrap_or_else(number), t))
    }

    fn place(&self, addr: &Expr, size: u8, float: bool) -> Text {
        let wanted = if float { CType::Float(size) } else { int(size, true) };
        let parts = split(addr, &|e| self.is_pointer(e));
        if let Some(base) = parts.base.and_then(|b| self.base(b)) {
            let offset = parts.offset.wrapping_add(base.delta);
            // What follows a structure, in a larger one that nothing describes.
            if matches!((&base.kind, &base.element), (Kind::Scalar, CType::Record(_))) && parts.terms.is_empty() && offset >= self.files.size(&base.element) as i64 {
                let address = self.byte_address(&base, &parts.terms, offset);
                return Text::new(format!("*({} *){}", wanted.name(), address.at(UNARY)), UNARY, wanted);
            }
            if let Some(text) = self.part(&base, &parts.terms, offset, Part::Value(size, float)) {
                return text;
            }
            if let Some(name) = self.method_name(&base.element, offset).filter(|_| parts.terms.is_empty() && size == self.word()) {
                return Text::new(format!("{}->{name}", base.text.at(POSTFIX)), POSTFIX, wanted);
            }
            if let Some(text) = self.part(&base, &parts.terms, offset, Part::Address) {
                return Text::new(format!("*({}){}", wanted.clone().pointer().name(), text.at(UNARY)), UNARY, wanted);
            }
            if let Some(field) = self.field(&base, &parts.terms, offset) {
                let t = Some(field.t.clone()).filter(|t| (is_variant(t) || t.size(self.word()) == size) && t.is_float() == float);
                return Text { t: t.unwrap_or(wanted), ..field };
            }
            let same = base.element.size(self.word()) == size && base.element.is_float() == float;
            if same {
                if let Some(index) = self.offset(&parts.terms, offset, u64::from(size)) {
                    let first = index.constant == Some(0);
                    let s = match base.kind {
                        Kind::Scalar if first => base.text.s,
                        Kind::Scalar => format!("(&{})[{}]", base.text.s, index.s),
                        Kind::Pointer if first => {
                            return Text::new(format!("*{}", base.text.at(UNARY)), UNARY, base.element);
                        }
                        _ => format!("{}[{}]", base.text.at(POSTFIX), index.s),
                    };
                    return Text::new(s, POSTFIX, base.element);
                }
            }
            // Reinterpret the memory with another type.
            let address = self.byte_address(&base, &parts.terms, offset);
            return Text::new(format!("*({} *){}", wanted.name(), address.at(UNARY)), UNARY, wanted);
        }
        let address = self.typed_int(addr, self.word(), true);
        Text::new(format!("*({} *){}", wanted.name(), address.at(UNARY)), UNARY, wanted)
    }

    /// A value that an object keeps, at a fixed distance from its start.
    fn field(&self, base: &Base, terms: &[(&Expr, u64)], offset: i64) -> Option<Text> {
        let CType::Named(class) = &base.element else { return None };
        let objects = self.files.cx.objects()?;
        let index = objects.named(class).filter(|_| terms.is_empty() && offset > 0 && base.kind == Kind::Pointer)?;
        if let Some((name, t)) = objects.classes[index].fields.get(&offset) {
            return Some(Text::new(format!("{}->{name}", base.text.at(POSTFIX)), POSTFIX, t.clone()));
        }
        let t = self.files.shared.fields.get(&(class.clone(), offset)).cloned().unwrap_or(int(4, true));
        Some(Text::new(format!("{}->field_{offset:x}", base.text.at(POSTFIX)), POSTFIX, t))
    }

    /// Text for a part of a described structure or array: its value, or its
    /// address when no size is given.
    fn part(&self, base: &Base, terms: &[(&Expr, u64)], offset: i64, wanted: Part) -> Option<Text> {
        if !matches!(base.element, CType::Record(_) | CType::Array(..)) {
            return None;
        }
        if terms.is_empty() && self.files.cx.is_outside(&base.element, offset) {
            return None;
        }
        let unit = self.files.size(&base.element).max(1);
        // Terms that choose an element, and terms that lead inside it.
        // A structure that ends with an array without a length is alone.
        let open = self.files.cx.program.symbols.is_open(&base.element) && offset >= unit as i64;
        let (outer, inner): (Vec<(&Expr, u64)>, Vec<(&Expr, u64)>) =
            terms.iter().partition(|t| !open && t.1 as i64 % unit as i64 == 0);
        let whole = if open { 0 } else { offset.div_euclid(unit as i64) };
        let rest = offset.wrapping_sub(whole.wrapping_mul(unit as i64)) as u64;
        let index = self.offset(&outer, whole.checked_mul(unit as i64)?, unit)?;
        let first = index.constant == Some(0);
        if wanted == Part::Address && rest == 0 && inner.is_empty() {
            return None;
        }
        let scales: Vec<u64> = inner.iter().map(|t| t.1).collect();
        let (steps, t) = self.files.cx.program.symbols.path(&base.element, rest, &scales, wanted)?;
        let mut s = match base.kind {
            Kind::Scalar if first => base.text.s.clone(),
            Kind::Scalar => format!("(&{})[{}]", base.text.s, index.s),
            Kind::Pointer if first && matches!(base.element, CType::Array(..)) => format!("(*{})", base.text.at(UNARY)),
            Kind::Pointer if first => format!("{}->", base.text.at(POSTFIX)),
            _ => format!("{}[{}]", base.text.at(POSTFIX), index.s),
        };
        for step in &steps {
            match step {
                Step::Field(name) => {
                    if !s.ends_with("->") {
                        s.push('.');
                    }
                    s.push_str(name);
                }
                Step::Index(n, scaled) => {
                    let scaled: Vec<(&Expr, u64)> = scaled.iter().map(|&(i, factor)| (inner[i].0, factor)).collect();
                    let _ = write!(s, "[{}]", self.offset(&scaled, *n as i64, 1)?.s);
                }
            }
        }
        Some(match (wanted, t) {
            (Part::Address, CType::Array(t, _)) => Text::new(s, POSTFIX, t.pointer()),
            (Part::Value(..) | Part::Bits(..), t) => Text::new(s, POSTFIX, t),
            (Part::Address, t) => Text::new(format!("&{s}"), UNARY, t.pointer()),
        })
    }

    fn byte_address(&self, base: &Base, terms: &[(&Expr, u64)], offset: i64) -> Text {
        let start = match base.kind {
            Kind::Scalar => Text::new(format!("&{}", base.text.s), UNARY, base.text.t.clone()),
            _ => base.text.clone(),
        };
        if terms.is_empty() && offset == 0 {
            return start;
        }
        let start = if base.element.size(self.word()) == 1 { start } else { start.cast(CType::Char.pointer()) };
        let t = start.t.clone();
        match self.offset(terms, offset, 1) {
            Some(o) if o.s.starts_with('-') && o.constant.is_some() => {
                Text::new(format!("{} - {}", start.at(10), &o.s[1..]), 10, t)
            }
            Some(o) => Text::new(format!("{} + {}", start.at(10), o.at(11)), 10, t),
            None => start,
        }
    }

    /// An address used as a value.
    fn address(&self, e: &Expr) -> Option<Text> {
        let parts = split(e, &|e| self.is_pointer(e));
        let base = self.base(parts.base?)?;
        let offset = parts.offset.wrapping_add(base.delta);
        if let Some(text) = self.part(&base, &parts.terms, offset, Part::Address) {
            return Some(text);
        }
        if let Some(field) = self.field(&base, &parts.terms, offset) {
            return Some(Text::new(format!("&{}", field.s), UNARY, field.t.pointer()));
        }
        if parts.terms.is_empty() && offset != 0 && self.files.cx.is_outside(&base.element, offset) {
            return Some(self.byte_address(&base, &parts.terms, offset));
        }
        let unit = self.files.size(&base.element).max(1);
        let t = base.element.clone().pointer();
        if self.files.size(&base.element) == 0 && (offset != 0 || !parts.terms.is_empty()) {
            return Some(self.byte_address(&base, &parts.terms, offset));
        }
        let Some(index) = self.offset(&parts.terms, offset, unit) else {
            return Some(self.byte_address(&base, &parts.terms, offset));
        };
        let zero = index.constant == Some(0);
        Some(match base.kind {
            Kind::Scalar if zero => Text::new(format!("&{}", base.text.s), UNARY, t),
            Kind::Scalar => Text::new(format!("&{} + {}", base.text.s, index.at(11)), 10, t),
            _ if zero => Text { t, ..base.text },
            Kind::Array => Text::new(format!("&{}[{}]", base.text.s, index.s), UNARY, t),
            Kind::Pointer => match index.s.strip_prefix('-').filter(|_| index.constant.is_some()) {
                Some(n) => Text::new(format!("{} - {n}", base.text.at(10)), 10, t),
                None => Text::new(format!("{} + {}", base.text.at(10), index.at(11)), 10, t),
            },
        })
    }

    /// An integer of exactly this size and sign.
    fn typed_int(&self, e: &Expr, size: u8, signed: bool) -> Text {
        if let Expr::Const(v, _) = e {
            return literal(*v, size, signed);
        }
        let t = self.exact(e);
        self.to_int(t, size, signed)
    }

    fn to_int(&self, t: Text, size: u8, signed: bool) -> Text {
        if let Some(v) = t.constant {
            return literal(v, size, signed);
        }
        match &t.t {
            CType::Int(s, g) if *s == size && *g == signed => t,
            CType::Char if size == 1 && signed => t,
            // Small values become `int` without changing.
            _ => t.cast(int(size, signed)),
        }
    }

    /// An integer of this size, whatever its sign.
    fn sized_int(&self, e: &Expr, size: u8) -> Text {
        if let Expr::Const(v, _) = e {
            return literal(*v, size, true);
        }
        let t = self.exact(e);
        match &t.t {
            CType::Int(s, _) if *s == size => t,
            CType::Int(s, _) if *s < size && size <= 4 => t,
            CType::Char if size <= 4 => t,
            _ => t.cast(int(size, true)),
        }
    }

    /// The expression with the exact value for its size.
    fn exact(&self, e: &Expr) -> Text {
        let t = self.expr(e);
        if t.exact {
            return t;
        }
        let kind = t.t.clone();
        t.cast(kind)
    }

    /// The expression converted to a type, as in an assignment.
    fn assigned(&self, e: &Expr, target: &CType) -> Text {
        if let (CType::Truth(_), Some((value, _))) = (target, super::simplify::truth(e)) {
            return Text { t: target.clone(), ..self.condition(&value) };
        }
        if let (true, Expr::Select(c, a, b, _)) = (matches!(target, CType::Listed(..)) || target.is_handle(), e) {
            let (c, a, b) = (self.condition(c), self.assigned(a, target), self.assigned(b, target));
            return Text::new(format!("{} ? {} : {}", c.at(TERNARY + 1), a.at(TERNARY + 1), b.at(TERNARY)), TERNARY, target.clone());
        }
        let inner = match e {
            // Assignments extend and truncate by themselves.
            Expr::Cast(Cast::Sext, from, _, x) if !target.is_pointer() => self.typed_int(x, *from, true),
            Expr::Cast(Cast::Zext, from, _, x) if !target.is_pointer() => {
                if is_logical(x) { self.expr(x) } else { self.typed_int(x, *from, false) }
            }
            _ => self.expr(e),
        };
        self.convert(inner, target)
    }

    /// The address of the first field of a structure instead of its own, when
    /// that is the wanted type: `&list->end`.
    fn first_field(&self, t: &Text, target: &CType) -> Option<Text> {
        let (CType::Pointer(from), CType::Pointer(to)) = (&t.t, target) else { return None };
        if from == to || !matches!((&**from, &**to), (CType::Record(_), CType::Record(_))) {
            return None;
        }
        let (steps, found) = self.files.cx.program.symbols.path(from, 0, &[], Part::Address)?;
        let [Step::Field(name)] = &steps[..] else { return None };
        let place = match t.s.strip_prefix('&').filter(|s| is_path(s)) {
            Some(object) => format!("{object}."),
            None => format!("{}->", t.at(POSTFIX)),
        };
        (found == **to).then(|| Text::new(format!("&{place}{name}"), UNARY, target.clone()))
    }

    fn convert(&self, t: Text, target: &CType) -> Text {
        if let CType::Listed(list, size, signed) = target {
            let named = t.constant.and_then(|v| self.files.named_value(v, list, *size));
            return named.unwrap_or_else(|| self.convert(t, &int(*size, *signed)));
        }
        if t.t == *target {
            return t;
        }
        if let Some(t) = self.first_field(&t, target) {
            return t;
        }
        if let (Some(v), CType::Truth(_)) = (t.constant, target) {
            self.files.header("stdbool.h");
            return Text::new(if v == 0 { "false" } else { "true" }, ATOM, target.clone());
        }
        if let (Some(v), true) = (t.constant, is_variant(target)) {
            let name = match v & mask(4) {
                0 => "Empty",
                super::objects::MISSING => "Missing",
                _ => return Text { t: target.clone(), ..t },
            };
            return Text::new(name, ATOM, target.clone());
        }
        if let Some(v) = t.constant {
            match target {
                CType::Int(s, signed) => return literal(v, *s, *signed),
                CType::Char => {
                    return character(v).map_or_else(|| literal(v, 1, true), |c| Text::new(c, ATOM, CType::Char));
                }
                t if t.is_pointer() && v == 0 => {
                    self.files.header("stddef.h");
                    return Text::new("NULL", ATOM, target.clone());
                }
                t if t.is_handle() && v == mask(self.word()) => return Text::new(INVALID_HANDLE, ATOM, target.clone()),
                t if t.is_handle() => {
                    let program = self.files.cx.program;
                    if let Some(name) = program.pack.named_handle(v, &program.image) {
                        return Text::new(name, ATOM, target.clone());
                    }
                }
                _ => {}
            }
        }
        // Objects and variants become other types by themselves.
        if self.files.cx.objects().is_some() && t.t.is_float() == target.is_float() && !matches!(target, CType::Function) {
            return Text { t: target.clone(), ..t };
        }
        let void = CType::Void.pointer();
        match (&t.t, target) {
            (CType::Int(..) | CType::Char | CType::Float(_), CType::Int(..) | CType::Char) if t.t.is_float() => {
                t.cast(target.clone())
            }
            (CType::Int(..) | CType::Char, CType::Int(..) | CType::Char) => t,
            (CType::Float(_), CType::Float(_)) => t,
            (CType::Pointer(_), CType::Pointer(_)) if t.t == void || *target == void => t,
            (CType::Pointer(_), to) if to.is_handle() => t,
            (from, CType::Pointer(_)) if from.is_handle() => t,
            (_, CType::Void) => t,
            // C has no conversion between them: the bits are the same.
            (CType::Float(size), CType::Pointer(_)) => {
                let name = self.files.helper(if *size == 4 { "bgh_float_bits" } else { "bgh_double_bits" });
                Text::new(format!("{name}({})", t.s), POSTFIX, int(*size, false)).cast(target.clone())
            }
            (CType::Pointer(_), CType::Float(size)) => {
                let name = self.files.helper(if *size == 4 { "bgh_bits_float" } else { "bgh_bits_double" });
                Text::new(format!("{name}({})", t.cast(self.address_int()).s), POSTFIX, target.clone())
            }
            _ if t.t.is_pointer() && matches!(target, CType::Int(s, _) if *s != self.word()) => {
                t.cast(self.address_int()).cast(target.clone())
            }
            _ => {
                if matches!(target, CType::Function | CType::Method(_)) {
                    return Text::new(format!("(void *){}", t.at(UNARY)), UNARY, target.clone());
                }
                t.cast(target.clone())
            }
        }
    }

    fn float(&self, e: &Expr, size: u8) -> Text {
        let t = self.expr(e);
        if t.t == CType::Float(size) { t } else { t.cast(CType::Float(size)) }
    }

    fn condition(&self, e: &Expr) -> Text {
        match e {
            // `x != 0` on a value that is already a truth value.
            Expr::Bin(Bin::Ne, _, x, z) if z.is_const(0) && (self.is_pointer(x) || matches!(**x, Expr::Call(_))) => {
                self.exact(x)
            }
            Expr::Bin(op @ (Bin::Eq | Bin::Ne), _, x, z) if z.is_const(0) && self.is_truth(x) => {
                let x = self.exact(x);
                if *op == Bin::Ne { x } else { Text::new(format!("!{}", x.at(UNARY)), UNARY, int(4, true)) }
            }
            _ => self.exact(e),
        }
    }

    fn is_truth(&self, e: &Expr) -> bool {
        match e {
            Expr::Var(v) => matches!(self.typed.vars[*v], CType::Truth(_)),
            Expr::Call(c) => matches!(c.result, Some(CType::Truth(_))),
            Expr::Cast(Cast::Trunc | Cast::Sext, _, _, x) | Expr::Un(Un::Not, _, x) => self.is_truth(x),
            _ => false,
        }
    }

    fn binary(&self, op: &str, precedence: u8, a: Text, b: Text, t: CType) -> Text {
        // `&`, `|`, `^` and shifts mix badly with other operators without parentheses.
        let bitwise = (5..=7).contains(&precedence) || precedence == 9;
        let side = |x: &Text, min: u8| {
            let unclear = bitwise && x.precedence < UNARY && x.precedence != precedence;
            if unclear { format!("({})", x.s) } else { x.at(min) }
        };
        Text::new(format!("{} {op} {}", side(&a, precedence), side(&b, precedence + 1)), precedence, t)
    }

    fn expr(&self, e: &Expr) -> Text {
        match e {
            Expr::Const(v, 4) if self.body.func.loose && self.files.cx.program.image.texts.contains_key(v) => self.program_address(*v),
            Expr::Const(v, s) => self.with_letters(literal(*v, *s, true), if *s < 4 { 1 } else { *s }),
            Expr::Float(v, s) => {
                let text = self.files.float(*v, *s);
                let precedence = if text.starts_with('-') { UNARY } else { ATOM };
                Text::new(text, precedence, CType::Float(*s))
            }
            Expr::Var(v) => Text::new(self.names[*v].clone(), ATOM, self.typed.vars[*v].clone()),
            Expr::Addr(a) => self.program_address(*a),
            Expr::Stack(_) => self.address(e).unwrap_or_else(|| self.doubt(self.word())),
            Expr::Load { addr, size, float: false } if *size > LARGEST_NUMBER => self.object(addr, *size).unwrap_or_else(|| self.place(addr, self.word(), false)),
            Expr::Load { addr, size, float } => match self.around(addr, *size).filter(|_| !float) {
                Some((whole, 0)) => whole.cast(int(*size, true)),
                Some((whole, first)) => Text::new(format!("{} >> {first}", whole.at(9)), 9, whole.t).cast(int(*size, true)),
                None => self.place(addr, *size, *float),
            },
            Expr::Un(op, size, a) => self.unary(*op, *size, a),
            Expr::Bin(op, size, a, b) => {
                let compares = matches!(op, Bin::Eq | Bin::Ne | Bin::ULt | Bin::ULe | Bin::SLt | Bin::SLe | Bin::Sub);
                let before = self.comparing.replace(compares);
                let text = self.operation(e, *op, *size, a, b);
                self.comparing.set(before);
                text
            }
            Expr::Cast(Cast::BitsToFloat, _, size, x) if matches!(**x, Expr::Unknown(..)) => self.doubt(*size),
            Expr::Cast(kind, from, to, x) => self.conversion(*kind, *from, *to, x),
            Expr::Select(c, a, b, size) => {
                let c = self.condition(c);
                let (a, b) = if self.body.func_is_float(e) {
                    (self.float(a, *size), self.float(b, *size))
                } else {
                    let (x, y) = (self.exact(a), self.exact(b));
                    if x.t.is_pointer() && y.t == x.t { (x, y) } else { (self.typed_int(a, *size, true), self.typed_int(b, *size, true)) }
                };
                let t = a.t.clone();
                Text::new(format!("{} ? {} : {}", c.at(TERNARY + 1), a.at(TERNARY + 1), b.at(TERNARY)), TERNARY, t)
            }
            Expr::Call(c) => self.call(c),
            Expr::Unknown(size, _) => self.doubt(*size),
            Expr::Text(text) => Text::new(quote(text), ATOM, CType::Char.pointer()),
            Expr::Thread(_) => {
                let name = match self.files.cx.program.image.format {
                    Format::Pe => "NtCurrentTeb",
                    Format::Elf => "__builtin_thread_pointer",
                };
                if name == "NtCurrentTeb" {
                    self.mention_library(name);
                }
                Text::new(format!("{name}()"), POSTFIX, CType::Void.pointer())
            }
            Expr::Cond(..) | Expr::Flags { .. } => self.doubt(1),
        }
    }

    /// A value the analysis could not determine.
    fn doubt(&self, size: u8) -> Text {
        *self.unknown.borrow_mut() = true;
        Text::new("0 /* unknown value */", ATOM, int(size, true))
    }

    fn program_address(&self, a: u64) -> Text {
        let program = self.files.cx.program;
        if let Some((start, _)) = self.inside.get(&a).filter(|i| !i.1 || self.comparing.get()) {
            let text = string_at(&program.image, *start).unwrap_or_default();
            return Text::new(format!("{} + {}", quote(&text), a - start), 10, CType::Char.pointer());
        }
        let a = program.behind(a).unwrap_or(a);
        if let Some(f) = program.functions.get(&a) {
            self.mention(f);
            return Text::new(f.name.clone(), ATOM, CType::Function);
        }
        if let Some(import) = program.image.imports.get(&(a & !IMPORTED)).filter(|_| a & IMPORTED != 0) {
            if program.pack.library_object(&import.name).is_none() && !program.symbols.variables.contains_key(&a) {
                self.mention_library(&import.name);
                return Text::new(crate::model::shown(program.pack, &import.name), ATOM, CType::Function);
            }
        }
        if let Some(text) = program.image.texts.get(&a) {
            return Text::new(format!("L{}", quote(text)), ATOM, wide_text());
        }
        let named = program.object_containing(a).is_some();
        let binary = self.files.shared.globals.get(&a).is_some_and(|u| u.binary);
        if !named && !binary {
            if let Some(text) = string_at(&program.image, a) {
                return Text::new(quote(&text), ATOM, CType::Char.pointer());
            }
        }
        self.address(&Expr::Addr(a)).unwrap_or_else(|| literal(a, self.word(), true))
    }

    /// Makes sure a function that is used also has a declaration.
    fn mention(&self, f: &Function) {
        match &f.forwards {
            Some(name) => self.mention_library(name),
            None => {
                self.files.missing.borrow_mut().insert(f.addr);
            }
        }
    }

    fn mention_library(&self, name: &str) {
        self.files.mention_library(name);
    }

    /// The same for a function whose declaration has another name.
    fn mention_known(&self, symbol: &str, name: &str) {
        let same = crate::model::shown(self.files.cx.program.pack, symbol) == name;
        self.mention_library(if same { symbol } else { name });
    }

    fn unary(&self, op: Un, size: u8, a: &Expr) -> Text {
        let call = |name: &str, t: Text, result: CType| Text::new(format!("{name}({})", t.s), POSTFIX, result);
        match op {
            Un::Not if self.is_truth(a) => {
                let x = self.exact(a);
                Text::new(format!("!{}", x.at(UNARY)), UNARY, CType::Truth(size))
            }
            Un::Neg | Un::Not => {
                let x = self.sized_int(a, size);
                let sign = if op == Un::Neg { '-' } else { '~' };
                let t = if x.t.size(self.word()) < size { int(size, true) } else { x.t.clone() };
                let inner = if x.s.starts_with('-') { format!("({})", x.s) } else { x.at(UNARY) };
                Text { exact: size >= 4, ..Text::new(format!("{sign}{inner}"), UNARY, t) }
            }
            Un::LogNot => {
                let x = self.condition(a);
                Text::new(format!("!{}", x.at(UNARY)), UNARY, int(4, true))
            }
            Un::FNeg => {
                let x = self.float(a, size);
                Text::new(format!("-{}", x.at(POSTFIX)), UNARY, x.t)
            }
            Un::FSqrt | Un::FAbs | Un::FFloor | Un::FCeil | Un::FTrunc | Un::FRound | Un::FNearest => {
                self.files.header("math.h");
                let name = match op {
                    Un::FSqrt => "sqrt",
                    Un::FFloor => "floor",
                    Un::FCeil => "ceil",
                    Un::FTrunc => "trunc",
                    Un::FRound => "round",
                    Un::FNearest => "rint",
                    _ => "fabs",
                };
                call(&format!("{name}{}", if size == 4 { "f" } else { "" }), self.float(a, size), CType::Float(size))
            }
            Un::Bswap => call(&format!("__builtin_bswap{}", size * 8), self.typed_int(a, size, false), int(size, false)),
            Un::Popcount => call("__builtin_popcountll", self.typed_int(a, size, false), int(4, true)),
            Un::TrailingZeros => call("__builtin_ctzll", self.typed_int(a, size, false), int(4, true)),
            Un::LeadingZeros => match a {
                Expr::Un(Un::ReverseBits, _, x) => {
                    let name = self.files.helper(if size == 8 { "bgh_ctz64" } else { "bgh_ctz32" });
                    call(name, self.typed_int(x, size, false), int(4, true))
                }
                _ => {
                    let name = self.files.helper(if size == 8 { "bgh_clz64" } else { "bgh_clz32" });
                    call(name, self.typed_int(a, size, false), int(4, true))
                }
            },
            Un::ReverseBits => {
                let name = self.files.helper(if size == 8 { "bgh_reverse_bits64" } else { "bgh_reverse_bits32" });
                call(name, self.typed_int(a, size, false), int(size, false))
            }
            Un::HighestBit => {
                let x = call("__builtin_clzll", self.typed_int(a, size, false), int(4, true));
                Text::new(format!("63 - {}", x.s), 10, int(4, true))
            }
        }
    }

    /// Texts that have no zero at the end are often compared and copied as
    /// numbers.
    fn with_letters(&self, t: Text, size: u8) -> Text {
        let text = t.constant.filter(|_| !self.files.cx.program.image.told.lengths.is_empty()).and_then(|v| letters(v, size));
        match text {
            Some(text) => Text { s: format!("{} /* {text} */", t.s), ..t },
            None => t,
        }
    }

    fn operation(&self, e: &Expr, op: Bin, size: u8, a: &Expr, b: &Expr) -> Text {
        let truth = int(4, true);
        if let Some((low, high)) = (op == Bin::Or && matches!(size, 2 | 4)).then(|| sign_bits(e)).flatten() {
            let [low, high] = [low, high].map(|x| self.typed_int(x, 8, false).at(TERNARY));
            let signs = Text::new(format!("{}({low}, {high})", self.files.helper("bgh_signs")), POSTFIX, truth);
            return if size == 4 { signs } else { Text::new(format!("(int16_t){}", signs.s), UNARY, int(2, true)) };
        }
        if matches!(op, Bin::Add | Bin::Sub) && size == self.word() {
            if let Some(t) = self.address(e) {
                return t;
            }
        }
        // C compares and computes small integers as `int`.
        let arithmetic = |s: &str, p: u8, x: Text, y: Text| {
            let signed = match (&x.t, &y.t) {
                (CType::Int(m, false), _) if *m == size && size >= 4 => false,
                (_, CType::Int(n, false)) if *n == size && size >= 4 => false,
                _ => true,
            };
            let mut t = self.binary(s, p, x, y, int(size, signed));
            t.exact = size >= 4;
            t
        };
        // Bit operations on two values of the same type stay within that type.
        let bitwise = |s: &str, p: u8, x: Text, y: Text| {
            let y = match y.constant {
                Some(c) if size < 4 && !x.t.is_signed() => literal(c, size, false),
                _ => y,
            };
            let (kind, stays) = (x.t.clone(), x.t.is_signed() == y.t.is_signed());
            let list = x.list.clone().filter(|_| y.constant.is_some() || y.list == x.list);
            let t = Text { list, ..arithmetic(s, p, x, y) };
            if size < 4 && stays { Text { exact: true, t: kind, ..t } } else { t }
        };
        if let (Bin::And, true) = (op, self.files.cx.symbols()) {
            let field = b.as_const().and_then(|mask| self.bit_field(a, mask));
            if let Some((t, 0)) = field.filter(|f| !f.0.t.is_signed()) {
                return t;
            }
        }
        if let Some(t) = (op == Bin::Sar).then(|| self.signed_bits(size, a, b)).flatten() {
            return t;
        }
        if let (Bin::Eq | Bin::Ne, Expr::Bin(Bin::And, _, x, mask), Some(c)) = (op, a, b.as_const()) {
            let field = mask.as_const().filter(|m| c & !m == 0).and_then(|mask| self.bit_field(x, mask));
            if let Some((t, low)) = field.filter(|f| !f.0.t.is_signed()) {
                let s = if op == Bin::Eq { "==" } else { "!=" };
                let named = t.list.as_deref().and_then(|list| self.files.named_value(c >> low, list, t.t.size(self.word())));
                return self.binary(s, 7, t, named.unwrap_or_else(|| literal(c >> low, 4, true)), truth);
            }
        }
        if let (Bin::Eq | Bin::Ne, Expr::Bin(Bin::And, _, x, bits), Some(0)) = (op, a, b.as_const()) {
            if let Some(x) = bits.as_const().and_then(|bits| self.tested_bits(x, bits)) {
                let s = if op == Bin::Eq { "==" } else { "!=" };
                return self.binary(s, 8, x, literal(0, 4, true), truth).with_precedence(7);
            }
        }
        if let (Bin::Sub, Expr::Addr(a), Some(by)) = (op, a, b.as_const()) {
            // The start of a text, from a place inside it.
            if self.inside.get(a).is_some_and(|(start, _)| a - start >= by) {
                return self.sized_int(&Expr::Addr(a - by), size);
            }
        }
        match op {
            Bin::Add => arithmetic("+", 10, self.sized_int(a, size), self.sized_int(b, size)),
            Bin::Sub => arithmetic("-", 10, self.sized_int(a, size), self.sized_int(b, size)),
            Bin::Mul => arithmetic("*", 11, self.sized_int(a, size), self.sized_int(b, size)),
            Bin::And | Bin::Or | Bin::Xor => {
                let (s, p) = match op {
                    Bin::And => ("&", 7),
                    Bin::Or => ("|", 5),
                    _ => ("^", 6),
                };
                if size == 1 && is_logical(a) && is_logical(b) {
                    return self.binary(s, p, self.expr(a), self.expr(b), truth);
                }
                let y = match b {
                    // Masks read better in hexadecimal.
                    Expr::Const(c, _) if *c > 9 => {
                        let suffix = if size == 8 && *c > 0x7fff_ffff { "LL" } else { "" };
                        Text { constant: Some(*c), ..Text::new(format!("0x{c:x}{suffix}"), ATOM, int(size, *c <= mask(size) >> 1)) }
                    }
                    _ => self.sized_int(b, size),
                };
                let x = self.sized_int(a, size);
                let y = match (&x.list, y.constant) {
                    (Some(list), Some(c)) => self.named_bits(c, list, size).unwrap_or(y),
                    _ => y,
                };
                bitwise(s, p, x, y)
            }
            Bin::UDiv | Bin::URem | Bin::SDiv | Bin::SRem => {
                let signed = matches!(op, Bin::SDiv | Bin::SRem);
                let s = if matches!(op, Bin::UDiv | Bin::SDiv) { "/" } else { "%" };
                let (x, y) = (self.typed_int(a, size, signed), self.typed_int(b, size, signed));
                self.binary(s, 11, x, y, int(size, signed))
            }
            Bin::Shl | Bin::Shr | Bin::Sar => {
                let count = match b {
                    // The processor masks the count; C code never relies on it.
                    Expr::Bin(Bin::And, _, n, m) if m.is_const(u64::from(size.max(4)) * 8 - 1) => &**n,
                    _ => b,
                };
                let count = match count {
                    Expr::Cast(Cast::Zext | Cast::Trunc, _, _, n) => self.expr(n),
                    n => self.expr(n),
                };
                let count = if count.t.is_pointer() { count.cast(self.address_int()) } else { count };
                let x = match (op, a) {
                    (Bin::Shl, Expr::Const(..)) if size == 8 => self.typed_int(a, 8, true).cast(int(8, true)),
                    (Bin::Shl, _) => self.sized_int(a, size),
                    _ => self.typed_int(a, size, op == Bin::Sar),
                };
                let t = if x.t.size(self.word()) == size { x.t.clone() } else { int(size, true) };
                let s = if op == Bin::Shl { "<<" } else { ">>" };
                let mut out = self.binary(s, 9, x, count, t);
                out.exact = size >= 4 || op != Bin::Shl;
                out
            }
            Bin::Rol | Bin::Ror => {
                let i = size.trailing_zeros() as usize & 3;
                let names = if op == Bin::Rol {
                    ["bgh_rol8", "bgh_rol16", "bgh_rol32", "bgh_rol64"]
                } else {
                    ["bgh_ror8", "bgh_ror16", "bgh_ror32", "bgh_ror64"]
                };
                let (x, n) = (self.typed_int(a, size, false), self.sized_int(b, size));
                Text::new(format!("{}({}, {})", self.files.helper(names[i]), x.s, n.s), POSTFIX, int(size, false))
            }
            Bin::UMulHigh | Bin::SMulHigh => {
                let signed = op == Bin::SMulHigh;
                let (x, y) = (self.typed_int(a, size, signed), self.typed_int(b, size, signed));
                let wide = match (size, signed) {
                    (8, true) => "__int128".to_string(),
                    (8, false) => "unsigned __int128".to_string(),
                    _ => int(size * 2, signed).name(),
                };
                let t = int(size, signed);
                let s = format!("({})((({wide}){} * {}) >> {})", t.name(), x.at(UNARY), y.at(UNARY), size * 8);
                Text::new(s, UNARY, t)
            }
            Bin::Eq | Bin::Ne => {
                let (s, p) = if op == Bin::Eq { ("==", 7) } else { ("!=", 7) };
                let (mut x, mut y) = (self.exact(a), self.exact(b));
                x = self.first_field(&x, &y.t).unwrap_or(x);
                y = self.first_field(&y, &x.t).unwrap_or(y);
                let none = b.is_const(0) || x.t.is_handle() && b.is_const(mask(size));
                if x.t.is_pointer() && (none || y.t == x.t) {
                    if none {
                        y = self.convert(y, &x.t);
                    }
                } else if let (CType::Char, Some(c)) = (&x.t, y.constant) {
                    y = character(c).map_or_else(|| literal(c, 1, true), |c| Text::new(c, ATOM, CType::Char));
                } else if let Some(c) = y.constant {
                    let signed = x.t.is_signed();
                    if x.t.size(self.word()) != size || x.t.is_pointer() {
                        x = self.to_int(x, size, signed);
                    }
                    // No bit of a mask is not a value.
                    let list = x.list.as_deref().filter(|_| c != 0 || x.precedence != 7);
                    let named = list.and_then(|list| self.files.named_value(c, list, size));
                    y = named.unwrap_or_else(|| self.with_letters(literal(c, size, signed), size));
                } else {
                    // Values smaller than `int` compare after sign extension.
                    let signed = x.t.is_signed() || size >= 4;
                    x = if size >= 4 { self.sized_int(a, size) } else { self.typed_int(a, size, signed) };
                    y = if size >= 4 { self.sized_int(b, size) } else { self.typed_int(b, size, signed) };
                }
                self.binary(s, p + 1, x, y, truth).with_precedence(7)
            }
            Bin::ULt | Bin::ULe | Bin::SLt | Bin::SLe => {
                let signed = matches!(op, Bin::SLt | Bin::SLe);
                let strict = matches!(op, Bin::ULt | Bin::SLt);
                let (x, y) = (self.typed_int(a, size, signed), self.typed_int(b, size, signed));
                if let Some(c) = x.constant.filter(|_| y.constant.is_none()) {
                    // Write the variable first: `5 < x` is `x > 5`.
                    let x = if y.t == CType::Char { character(c).map_or(x, |c| Text::new(c, ATOM, CType::Char)) } else { x };
                    return self.binary(if strict { ">" } else { ">=" }, 8, y, x, truth);
                }
                let y = match (&x.t, y.constant) {
                    (CType::Char, Some(c)) => character(c).map_or(y, |c| Text::new(c, ATOM, CType::Char)),
                    (_, Some(c)) => x.list.as_deref().and_then(|list| self.files.named_value(c, list, size)).unwrap_or(y),
                    _ => y,
                };
                self.binary(if strict { "<" } else { "<=" }, 8, x, y, truth)
            }
            Bin::FAdd | Bin::FSub | Bin::FMul | Bin::FDiv => {
                let (s, p) = match op {
                    Bin::FAdd => ("+", 10),
                    Bin::FSub => ("-", 10),
                    Bin::FMul => ("*", 11),
                    _ => ("/", 11),
                };
                self.binary(s, p, self.float(a, size), self.float(b, size), CType::Float(size))
            }
            Bin::FMin | Bin::FMax => {
                let (x, y) = (self.float(a, size), self.float(b, size));
                let s = if op == Bin::FMin { "<" } else { ">" };
                let (x, y) = (x.at(UNARY), y.at(UNARY));
                Text::new(format!("{x} {s} {y} ? {x} : {y}"), TERNARY, CType::Float(size))
            }
            Bin::FMinNumber | Bin::FMaxNumber => {
                self.files.header("math.h");
                let name = if op == Bin::FMinNumber { "fmin" } else { "fmax" };
                let (x, y) = (self.float(a, size), self.float(b, size));
                let suffix = if size == 4 { "f" } else { "" };
                Text::new(format!("{name}{suffix}({}, {})", x.s, y.s), POSTFIX, CType::Float(size))
            }
            Bin::FEq | Bin::FNe | Bin::FLt | Bin::FLe => {
                let (s, p) = match op {
                    Bin::FEq => ("==", 7),
                    Bin::FNe => ("!=", 7),
                    Bin::FLt => ("<", 8),
                    _ => ("<=", 8),
                };
                let (x, y) = (self.float(a, size), self.float(b, size));
                if p == 8 && matches!(a, Expr::Float(..)) && !matches!(b, Expr::Float(..)) {
                    return self.binary(if op == Bin::FLt { ">" } else { ">=" }, 8, y, x, truth);
                }
                self.binary(s, p, x, y, truth)
            }
            Bin::FStatus => {
                let name = self.files.helper("bgh_fstatus");
                Text::new(format!("{name}({}, {})", self.float(a, size).s, self.float(b, size).s), POSTFIX, CType::Int(4, false))
            }
            Bin::FUnordered => {
                self.files.header("math.h");
                let (x, y) = (self.float(a, size), self.float(b, size));
                if x.s == y.s {
                    return Text::new(format!("isnan({})", x.s), POSTFIX, truth);
                }
                Text::new(format!("isunordered({}, {})", x.s, y.s), POSTFIX, truth)
            }
            Bin::LogAnd | Bin::LogOr => {
                let (s, p) = if op == Bin::LogAnd { ("&&", 4) } else { ("||", 3) };
                let (x, y) = (self.condition(a), self.condition(b));
                // Compilers warn about `a || b && c`.
                let side = |t: &Text| if p == 3 && t.precedence == 4 { format!("({})", t.s) } else { t.at(p) };
                Text::new(format!("{} {s} {}", side(&x), side(&y)), p, truth)
            }
        }
    }

    /// The names of the bits of a mask, or of those that it clears.
    fn named_bits(&self, c: u64, list: &str, size: u8) -> Option<Text> {
        let values = self.files.list(list)?;
        if values.bits(c & mask(size)).is_some() {
            return self.files.named_value(c, list, size);
        }
        values.bits(!c & mask(size))?;
        let cleared = self.files.named_value(!c, list, size)?;
        Some(Text { constant: Some(c & mask(size)), ..Text::new(format!("~{}", cleared.at(UNARY)), UNARY, int(size, true)) })
    }

    fn conversion(&self, kind: Cast, from: u8, to: u8, x: &Expr) -> Text {
        match kind {
            Cast::Boxed => Text { t: variant(), ..self.expr(x) },
            Cast::Zext if is_logical(x) => {
                let t = self.expr(x);
                if to == 8 { t.cast(int(8, true)) } else { Text { t: int(4, true), ..t } }
            }
            Cast::Zext | Cast::Sext => {
                let t = self.typed_int(x, from, kind == Cast::Sext);
                if to == 8 { t.cast(int(8, kind == Cast::Sext)) } else { Text { t: int(to, true), ..t } }
            }
            Cast::Trunc => {
                let t = self.expr(x);
                let t = if t.t.is_pointer() { t.cast(self.address_int()) } else { t };
                let signed = t.t.is_signed();
                Text { t: int(to, signed), exact: false, ..t }
            }
            Cast::SIntToFloat => self.typed_int(x, from, true).cast(CType::Float(to)),
            Cast::UIntToFloat => self.typed_int(x, from, false).cast(CType::Float(to)),
            Cast::FloatToInt => self.float(x, from).cast(int(to, true)),
            Cast::FloatToUInt => self.float(x, from).cast(int(to, false)),
            Cast::FloatRound => {
                self.files.header("math.h");
                let t = Text::new(format!("llrint({})", self.float(x, from).s), POSTFIX, int(8, true));
                if to == 8 { t } else { t.cast(int(to, true)) }
            }
            // The source of these programs does not write such conversions.
            Cast::FloatToFloat if self.body.func.loose => Text { t: CType::Float(to), ..self.float(x, from) },
            Cast::BitsToFloat if self.body.func.loose && self.expr(x).t == CType::Float(to) => self.expr(x),
            Cast::FloatToBits if self.body.func.loose => self.float(x, from),
            Cast::FloatToFloat => self.float(x, from).cast(CType::Float(to)),
            Cast::BitsToFloat => {
                let name = self.files.helper(if to == 4 { "bgh_bits_float" } else { "bgh_bits_double" });
                Text::new(format!("{name}({})", self.typed_int(x, from, false).s), POSTFIX, CType::Float(to))
            }
            Cast::FloatToBits => {
                let name = self.files.helper(if from == 4 { "bgh_float_bits" } else { "bgh_double_bits" });
                Text::new(format!("{name}({})", self.float(x, from).s), POSTFIX, int(to, false))
            }
        }
    }

    /// An argument with what its declaration tells.
    fn given(&self, c: &Call, i: usize) -> Text {
        match c.declared(i) {
            Some(t) => self.assigned(&c.args[i], t),
            None => self.exact(&c.args[i]),
        }
    }

    /// The class of an object, which a member of another one can give.
    fn class_of(&self, object: &Expr) -> Option<usize> {
        let objects = self.files.cx.objects()?;
        let member = match object {
            Expr::Call(c) => match c.callee {
                Callee::Member { number: Some(number), .. } => self.numbered(c, number),
                Callee::Member { .. } => self.at_place(c),
                _ => None,
            },
            _ => None,
        };
        let class = member.and_then(|m| objects.of_type(m.result.as_ref()?));
        class.or_else(|| objects.of_type(&self.exact(object).t))
    }

    /// The member that a call reaches by its number.
    fn numbered(&self, c: &Call, number: i32) -> Option<&crate::objects::Member> {
        self.files.cx.objects()?.classes[self.class_of(c.args.first()?)?].numbers.get(&number)
    }

    /// The member that a call reaches by its place, when only the source that
    /// comes out tells the class of the object.
    fn at_place(&self, c: &Call) -> Option<&crate::objects::Member> {
        let site = self.files.cx.calls.members.get(&c.site).filter(|s| s.member.is_none() && s.class.is_none())?;
        let member = self.files.cx.objects()?.classes[self.class_of(c.args.first()?)?].members.get(&site.place)?;
        (member.params.len() + 1 == c.args.len()).then_some(member)
    }

    /// A property or a method, the way that the source writes it.
    fn member(&self, c: &Call, name: &str, action: Action) -> Text {
        let object = !matches!(action, Action::Name | Action::Function | Action::New);
        let mut args: Vec<Text> = (0..c.args.len()).map(|i| self.given(c, i)).collect();
        let operands = if action == Action::Operator { std::mem::take(&mut args) } else { Vec::new() };
        let target = if object && !args.is_empty() { Some(args.remove(0)) } else { None };
        let value = if action == Action::Put { args.pop() } else { None };
        let list = args.iter().map(|a| a.at(TERNARY)).collect::<Vec<String>>().join(", ");
        let t = c.result.clone().unwrap_or(self.address_int());
        if action == Action::New {
            return Text::new(format!("new {name}"), UNARY, t);
        }
        if let (Action::Operator, [a, b]) = (action, &operands[..]) {
            return self.binary(name, operator_precedence(name), a.clone(), b.clone(), t);
        }
        if action == Action::Raise {
            let list = if list.is_empty() { list } else { format!(", {list}") };
            return Text::new(format!("RaiseEvent({name}{list})"), POSTFIX, t);
        }
        let base = match target {
            Some(o) if name.is_empty() => o.at(POSTFIX),
            Some(o) => format!("{}->{name}", o.at(POSTFIX)),
            None => name.to_string(),
        };
        if matches!(action, Action::Call | Action::Function) {
            return Text::new(format!("{base}({list})"), POSTFIX, t);
        }
        let place = if list.is_empty() { base } else { format!("{base}[{list}]") };
        match value {
            Some(v) => Text::new(format!("{place} = {}", v.s), 1, t),
            None => Text::new(place, POSTFIX, t),
        }
    }

    fn call(&self, c: &Call) -> Text {
        let program = self.files.cx.program;
        let library = |name: &str| self.files.cx.library(name).and_then(|s| s.prototype);
        let (callee, result, fixed) = match &c.callee {
            Callee::Member { number: Some(number), name, action, .. } => {
                let known = self.numbered(c, *number).map(|m| (m.name.as_str(), m.action == Action::Call));
                let shared = || self.files.cx.objects()?.shared.get(number).copied();
                return match known.or_else(shared) {
                    Some((name, false)) if *action == Action::Call => self.member(c, name, Action::Get),
                    Some((name, _)) => self.member(c, name, *action),
                    None => self.member(c, name, *action),
                };
            }
            Callee::Member { name, action, function, .. } => {
                if let Some(m) = self.at_place(c) {
                    return self.member(c, &m.name, m.action);
                }
                // The user can give another name to a function.
                let own = function.and_then(|a| Some((program.functions.get(&a)?, program.outline.as_ref()?.known(a)?)));
                let name = own.filter(|(f, k)| f.name != k.name).map_or(name, |(f, _)| &f.name);
                return self.member(c, name, *action);
            }
            Callee::Same => return Text { t: c.result.clone().unwrap_or(self.address_int()), ..self.exact(&c.args[0]) },
            Callee::Throw { what, maker } => return self.throw(c, what.as_deref(), maker.as_deref()),
            Callee::New(class) => return self.new_object(c, class),
            Callee::Delete => {
                self.files.helper("delete");
                return Text::new(format!("delete {}", self.exact(&c.args[0]).at(UNARY)), 0, CType::Void);
            }
            Callee::Start => return Text::new(format!("go {}", self.exact(&c.args[0]).s), 0, CType::Void),
            Callee::Later => return Text::new(format!("defer {}", self.exact(&c.args[0]).s), 0, CType::Void),
            // The call itself says where it goes.
            Callee::Result(_) => return Text::new("0 /* result of the call */", UNARY, self.address_int()),
            Callee::Caught(_) => return Text::new("0 /* what was caught */", UNARY, c.result.clone().unwrap_or(self.address_int())),
            Callee::Import(name) if self.told(name, c).is_some() => return Text::new(self.told(name, c).unwrap_or_default(), 0, CType::Void),
            Callee::Import(name) => {
                let constants: Option<Vec<u64>> = c.args.iter().map(Expr::as_const).collect();
                if let Some(short) = constants.and_then(|a| program.pack.rename_call(name, &a)) {
                    self.files.header("stdio.h");
                    return Text::new(short, ATOM, CType::Named("FILE".into()).pointer());
                }
                if let Some(&(helper, _)) = HELPERS.iter().find(|h| h.0 == name) {
                    self.files.helper(helper);
                    (name.clone(), CType::Void, c.args.len())
                } else {
                    match library(name) {
                        Some(p) => {
                            self.mention_known(name, &p.name);
                            let shown = program.pack.shown(&p.name).map(str::to_string);
                            (shown.unwrap_or(p.name), p.result, p.params.len())
                        }
                        None => {
                            self.mention_library(name);
                            let declared = Some(c.types.len()).filter(|n| *n == c.args.len());
                            (crate::model::shown(program.pack, name), self.address_int(), declared.unwrap_or(0))
                        }
                    }
                }
            }
            Callee::Address(a) => match program.functions.get(a) {
                Some(f) => {
                    let runtime = if program.pack.is_runtime(&f.name) { library(&f.name) } else { None };
                    match runtime {
                        Some(p) => {
                            self.mention_known(&f.name, &p.name);
                            (p.name, p.result, p.params.len())
                        }
                        None => {
                            self.mention(f);
                            let result = self.files.shared.results.get(a).cloned().unwrap_or(self.address_int());
                            (f.name.clone(), result, usize::MAX)
                        }
                    }
                }
                None => (format!("(({} (*)())0x{a:x})", self.address_int().name()), self.address_int(), 0),
            },
            Callee::Pointer(p) if self.files.cx.family(c.site).is_some() => {
                let (text, result) = self.method(c.site, p);
                (text, result, usize::MAX)
            }
            Callee::Pointer(p) => {
                let target = Some(self.exact(p)).filter(|t| matches!(t.t, CType::Method(_))).or_else(|| self.table_method(c, p));
                let target = target.unwrap_or_else(|| self.exact(p));
                match &target.t {
                    // Its result is not used.
                    CType::Function if c.size == 0 => (target.at(POSTFIX), CType::Void, 0),
                    CType::Method(result) if c.float && !result.is_float() => (target.at(POSTFIX), CType::Float(c.size), 0),
                    CType::Method(result) if **result != CType::Void || c.size == 0 => {
                        (target.at(POSTFIX), (**result).clone(), 0)
                    }
                    _ => {
                        let result = if c.float { CType::Float(c.size) } else { self.address_int() };
                        (format!("(({} (*)()){})", result.name(), target.at(UNARY)), result, 0)
                    }
                }
            }
        };
        let args = self.arguments(c, fixed);
        let first = if let Callee::Address(a) = c.callee { self.files.joined.first(a) } else { None };
        let part = first.filter(|_| c.size > 0).and_then(|g| whole(&program.symbols.records, &g.t)).map_or(String::new(), |p| format!(".{}", p[0]));
        let text = Text::new(format!("{callee}({}){part}", args.join(", ")), POSTFIX, result.clone());
        let (result, text) = match &c.result {
            Some(t) => (t.clone(), text.typed(t.clone())),
            None => (result, text),
        };
        // A result read with another size than declared.
        let natural = result.size(self.word());
        if c.size == 0 {
            return text;
        }
        if c.size < natural && natural <= 8 && !result.is_float() && !result.is_pointer() {
            return Text { t: int(c.size, result.is_signed()), exact: false, ..text };
        }
        if c.size < natural && result.is_pointer() {
            return Text { t: int(c.size, true), exact: false, ..text.cast(self.address_int()) };
        }
        text
    }

    /// The parameters of the functions that the variables of this one point to,
    /// where all the calls through a variable agree.
    fn received_through_pointers(&self) -> BTreeMap<VarId, Vec<CType>> {
        let mut out: BTreeMap<VarId, Option<Vec<Option<CType>>>> = BTreeMap::new();
        self.body.func.for_each_expr(&mut |e| {
            e.visit(&mut |e| {
                let Expr::Call(c) = e else { return };
                let Callee::Pointer(p) = &c.callee else { return };
                let Expr::Var(v) = **p else { return };
                let given = self.given_through(c);
                let known = match out.remove(&v) {
                    None => given,
                    Some(before) => before.zip(given).filter(|(a, b)| a.len() == b.len()).and_then(|(a, b)| a.into_iter().zip(b).map(|(a, b)| self.both(a, b)).collect()),
                };
                out.insert(v, known);
            })
        });
        let word = self.address_int();
        out.into_iter().filter_map(|(v, types)| Some((v, types?.into_iter().map(|t| t.unwrap_or_else(|| word.clone())).collect()))).collect()
    }

    /// The types of what a call through a pointer gives, and nothing for a
    /// constant, which can be of any type.
    fn given_through(&self, c: &Call) -> Option<Vec<Option<CType>>> {
        let plain = c.types.is_empty() && !c.args.is_empty() && self.files.cx.family(c.site).is_none() && self.other_results(c).is_empty();
        let known = |a: &Expr| match a {
            a if a.is_unset() => None,
            Expr::Const(..) => Some(None),
            a => Some(self.exact(a).t).filter(|t| matches!(t, CType::Int(..) | CType::Char | CType::Pointer(_) | CType::Value(_) | CType::Listed(..))).map(Some),
        };
        if plain { c.args.iter().map(known).collect() } else { None }
    }

    /// One type for what two calls give.
    fn both(&self, a: Option<CType>, b: Option<CType>) -> Option<Option<CType>> {
        Some(match (a, b) {
            (None, t) | (t, None) => t,
            (Some(a), Some(b)) if a == b => Some(a),
            (Some(a), Some(b)) if a.is_pointer() && b.is_pointer() => Some(CType::Void.pointer()),
            (Some(a), Some(b)) if a.is_pointer() == b.is_pointer() => Some(int(a.size(self.word()).max(b.size(self.word())), true)),
            _ => return None,
        })
    }

    /// The declaration of a variable, with what its function receives.
    fn declare(&self, v: Option<VarId>, t: &CType, name: &str) -> String {
        let text = t.declare(name);
        match (v.and_then(|v| self.received.get(&v)), text.strip_suffix("()")) {
            (Some(types), Some(start)) if matches!(t, CType::Function | CType::Method(_)) => {
                self.files.helper(POINTERS);
                format!("{start}({})", types.iter().map(CType::name).collect::<Vec<_>>().join(", "))
            }
            _ => text,
        }
    }

    /// What a call gives to its function. The first `fixed` have a declaration.
    fn arguments(&self, c: &Call, fixed: usize) -> Vec<String> {
        let mut args: Vec<String> = c
            .args
            .iter()
            .enumerate()
            .map(|(i, a)| {
                if a.is_unset() {
                    return "0 /* not set */".to_string();
                }
                let known = match (&c.callee, c.declared(i)) {
                    (_, Some(t)) => Some(t.clone()),
                    (Callee::Address(f), _) => self.files.shared.params.get(&(*f, i)).cloned(),
                    // The object has the type of the structure before the call.
                    (Callee::Pointer(_), _) if i == 0 && self.files.cx.family(c.site).is_some() => {
                        let object = matches!(self.expr(a).t, CType::Pointer(t) if matches!(&*t, CType::Record(n) if self.files.cx.is_object(n)));
                        (!object).then(|| CType::Void.pointer())
                    }
                    (Callee::Pointer(p), _) => match &**p {
                        Expr::Var(v) if self.received.contains_key(v) => return self.assigned(a, &self.received[v][i]).at(TERNARY),
                        _ => self.files.cx.virtual_parameter(c.site, i, &self.files.shared),
                    },
                    _ => None,
                };
                if let (Some(v), Callee::Import(name), true) = (a.as_const(), &c.callee, known.as_ref().is_some_and(CType::is_pointer)) {
                    let program = self.files.cx.program;
                    if let Some(name) = program.pack.named_address(name, i, v, &program.image) {
                        return name.to_string();
                    }
                }
                let text = match known {
                    Some(t) if i < fixed => self.assigned(a, &t),
                    // Arguments after `...` keep the size of their own type.
                    Some(CType::Float(_)) => match a {
                        Expr::Cast(Cast::FloatToFloat, 4, 8, x) => self.float(x, 4),
                        _ => self.float(a, 8),
                    },
                    Some(t @ (CType::Int(..) | CType::Char)) => {
                        let size = t.size(self.word()).max(4);
                        let text = self.sized_int(a, self.body.func.size_of(a).max(size));
                        match text.constant {
                            Some(v) if size == 8 => literal(v, 8, true).cast(int(8, true)),
                            _ => text,
                        }
                    }
                    Some(t) => self.assigned(a, &t),
                    None => {
                        let t = self.exact(a);
                        // Without a declaration, constants need their full size.
                        if t.constant.is_some() && fixed == 0 { t.cast(self.address_int()) } else { t }
                    }
                };
                text.at(TERNARY)
            })
            .collect();
        if let Callee::Address(f) = c.callee {
            for g in self.files.joined.params(f).iter().rev() {
                if let Some(values) = c.args.get(g.first..g.first + g.count) {
                    let values: Vec<&Expr> = values.iter().collect();
                    args.splice(g.first..g.first + g.count, [self.whole(&values)]);
                }
            }
        }
        args.extend(self.other_results(c));
        args
    }

    /// `new Dog(3)`, from the call of the constructor.
    fn new_object(&self, c: &Call, class: &str) -> Text {
        self.files.helper("new");
        self.files.thrown.borrow_mut().insert(class.to_string());
        let args = match c.args.first() {
            Some(Expr::Call(constructor)) => {
                let fixed = match &constructor.callee {
                    Callee::Import(name) => self.files.cx.library(name).and_then(|s| s.prototype).map_or(0, |p| p.params.len()),
                    _ => usize::MAX,
                };
                self.arguments(constructor, fixed).split_off(1)
            }
            _ => Vec::new(),
        };
        let t = c.result.clone().unwrap_or(CType::Void.pointer());
        Text::new(format!("new {class}({})", args.join(", ")), UNARY, t)
    }

    /// What the source writes for a call about errors.
    fn told(&self, name: &str, c: &Call) -> Option<&'static str> {
        let pack = self.files.cx.program.pack;
        pack.phrase(name).and_then(|p| pack.errors(p, c.args.first()?.as_const()? as u32 as i32))
    }

    /// The first line of a loop that the runtime counts.
    fn repeated(&self, c: &Call) -> String {
        let Callee::Import(name) = &c.callee else { return "while (1)".into() };
        let args = self.arguments(c, c.args.len());
        let text = |i: usize| args.get(i).cloned().unwrap_or_default();
        match self.files.cx.program.pack.phrase(name) {
            Some(Phrase::Each { item, list, address }) => {
                // The runtime writes each element there.
                let place = c.args.get(item).filter(|_| address).map(|a| self.exact(&Expr::Load { addr: Box::new(a.clone()), size: self.word(), float: false }).s);
                format!("for each ({} in {})", place.unwrap_or_else(|| text(item)), text(list))
            }
            Some(Phrase::Count { counter, first, last, step }) => {
                let (v, by) = (text(counter), text(step));
                let (sign, change) = match (by.as_str(), by.strip_prefix('-')) {
                    ("1", _) => ("<=", format!("{v}++")),
                    ("-1", _) => (">=", format!("{v}--")),
                    (_, Some(by)) => (">=", format!("{v} -= {by}")),
                    _ => ("<=", format!("{v} += {by}")),
                };
                format!("for ({v} = {}; {v} {sign} {}; {change})", text(first), text(last))
            }
            _ => "while (1)".into(),
        }
    }

    /// Where a call writes its results after the first one.
    fn other_results(&self, c: &Call) -> Vec<String> {
        let known = super::several::returned_in(self.files.cx, c);
        let is_known = known.is_some();
        let groups = if let Callee::Address(a) = c.callee { self.files.joined.results(a) } else { &[] };
        // Only those that the code uses are known.
        let registers = known.unwrap_or_else(|| super::signature::result_registers(&self.files.cx.program.image));
        let mut out: Vec<Option<String>> = Vec::new();
        let mut left = 0;
        for (n, register) in registers.iter().enumerate().map(|(n, r)| (n + 1, *r)) {
            if left > 0 {
                left -= 1;
                continue;
            }
            if let Some(g) = groups.iter().find(|g| g.first == n) {
                if let Some(text) = self.group_result(c, g, &registers) {
                    out.push(text);
                    left = g.count - 1;
                    continue;
                }
            }
            let own = groups.first().is_some_and(|g| g.first == 0 && n < g.count);
            match self.result_place((c.site, register)) {
                // The call gives it with the first one.
                _ if own && (self.places.targets.contains_key(&(c.site, 0)) || self.is_passed_whole(c)) => {}
                None if own || !is_known => {}
                place => out.push(place),
            }
        }
        // What a library returns and nobody reads only takes room.
        if c.size == 0 || !matches!(c.callee, Callee::Address(a) if self.files.cx.program.functions.get(&a).is_some_and(|f| !f.library)) {
            let used = out.iter().rposition(Option::is_some).map_or(0, |n| n + 1);
            out.truncate(used);
        }
        if let (true, Callee::Address(a)) = (self.files.cx.program.image.told.rare_pairs, &c.callee) {
            // The function writes it all the same.
            let first = self.files.cx.signatures.get(a).map_or(0, |s| s.params.len());
            let own = int(8, true).pointer();
            let place = |n: usize| match self.files.shared.params.get(&(*a, first + n)) {
                Some(t) if *t != own => format!("({})&{IGNORED}", t.name()),
                _ => format!("&{IGNORED}"),
            };
            return out.into_iter().enumerate().map(|(n, o)| o.unwrap_or_else(|| place(n))).collect();
        }
        if out.iter().any(Option::is_none) {
            self.files.header("stddef.h");
        }
        out.into_iter().map(|o| o.unwrap_or_else(|| "NULL".to_string())).collect()
    }

    /// The function returns all that the call gives, as one value.
    fn is_passed_whole(&self, c: &Call) -> bool {
        let first = self.places.first.as_ref();
        first.is_some_and(|f| self.body.func.passed.iter().any(|p| p.0 .0 == c.site && f.vars.contains(&Some(*p.1))))
    }

    /// The address where a call writes one result.
    fn result_place(&self, place: (u64, usize)) -> Option<String> {
        if let Some(v) = self.body.func.passed.get(&place) {
            return Some(match self.out_part(*v) {
                Some((name, part)) => format!("&{name}->{part}"),
                None => self.names[*v].clone(),
            });
        }
        self.wanted.get(&place).map(|v| format!("&{}", self.names[*v]))
    }

    /// Where a function writes a part of a result.
    fn out_part(&self, v: VarId) -> Option<(&str, &str)> {
        self.places.outs.values().find_map(|n| {
            let set = &self.places.sets[*n];
            let i = set.vars.iter().position(|x| *x == Some(v))?;
            Some((self.set_names[*n].as_str(), set.parts[i].as_str()))
        })
    }

    /// The address where a call writes a result that has several parts. The inner
    /// `None` is a result that nobody wants.
    fn group_result(&self, c: &Call, g: &Group, registers: &[usize]) -> Option<Option<String>> {
        let places: Vec<(u64, usize)> = registers.get(g.first - 1..g.first + g.count - 1)?.iter().map(|r| (c.site, *r)).collect();
        let passed: Vec<Option<VarId>> = places.iter().map(|p| self.body.func.passed.get(p).copied()).collect();
        if passed.iter().any(Option::is_some) {
            let set = self.places.outs.values().find(|n| self.places.sets[**n].vars == passed)?;
            return Some(Some(self.set_names[*set].clone()));
        }
        match self.places.targets.get(&(c.site, g.first)) {
            Some(Target::Set(n)) => Some(Some(format!("&{}", self.set_names[*n]))),
            _ => places.iter().all(|p| !self.wanted.contains_key(p)).then_some(None),
        }
    }

    /// A call whose first result has several parts, as a statement.
    fn whole_call(&self, c: &Call) -> Option<String> {
        let Callee::Address(f) = c.callee else { return None };
        self.files.joined.first(f)?;
        let target = self.places.targets.get(&(c.site, 0))?;
        let text = self.raw(c);
        Some(match target {
            Target::Set(n) => format!("{} = {text};", self.set_names[*n]),
            Target::Vars(vars) => {
                let group = self.files.joined.first(f)?;
                let parts = whole(&self.files.cx.program.symbols.records, &group.t)?;
                let used: Vec<(usize, VarId)> = vars.iter().enumerate().filter_map(|(i, v)| Some((i, (*v)?))).collect();
                match used[..] {
                    [] => format!("{text};"),
                    [(i, v)] => format!("{} = {text}.{};", self.names[v], parts[i]),
                    _ => {
                        let name = format!("{WHOLE}{:x}", c.site);
                        let each: String = used.iter().map(|(i, v)| format!(" {} = {name}.{};", self.names[*v], parts[*i])).collect();
                        format!("{} = {text};{each}", group.t.declare(&name))
                    }
                }
            }
        })
    }

    /// A call, without choosing a part of what it returns.
    fn raw(&self, c: &Call) -> String {
        self.call(&Call { size: 0, ..c.clone() }).s
    }

    /// A value in several parts, written as one.
    fn whole(&self, values: &[&Expr]) -> String {
        let cx = self.files.cx;
        let types = &cx.program.image.told.types;
        let zero = |e: &Expr| e.as_const() == Some(0);
        if let [Expr::Addr(a), length] = values {
            if let Some(text) = length.as_const().and_then(|n| text_of(&cx.program.image, *a, n)) {
                return quote(&text);
            }
        }
        if let [Expr::Select(c, a, b, _), others @ ..] = values {
            // One choice between two texts, not two choices between their parts.
            let parts: Option<Vec<(&Expr, &Expr)>> = others
                .iter()
                .map(|e| match e {
                    Expr::Select(d, x, y, _) if d == c => Some((&**x, &**y)),
                    _ => None,
                })
                .collect();
            if let Some(others) = parts {
                let (x, y): (Vec<&Expr>, Vec<&Expr>) = std::iter::once((&**a, &**b)).chain(others).unzip();
                return format!("{} ? {} : {}", self.condition(c).at(TERNARY + 1), self.whole(&x), self.whole(&y));
            }
        }
        if matches!(values, [Expr::Const(1, _), Expr::Const(0, _)]) {
            return "\"\"".into();
        }
        if values.iter().all(|e| zero(e)) {
            self.files.header("stddef.h");
            return if values.len() == 2 { "\"\"".into() } else { "NULL".into() };
        }
        let texts: Vec<Text> = values.iter().map(|e| self.exact(e)).collect();
        let t = if values.len() == 2 { &types.text } else { &types.list };
        let parts = t.as_ref().and_then(|t| whole(&cx.program.symbols.records, t)).unwrap_or_default();
        for (between, before) in [(".", ""), ("->", "*")] {
            let base = |(t, part): (&Text, &String)| Some(t.s.strip_suffix(part.as_str())?.strip_suffix(between)?.to_string());
            let bases: Vec<Option<String>> = texts.iter().zip(&parts).map(base).collect();
            if let Some(Some(base)) = bases.first().filter(|b| b.is_some() && bases.iter().all(|x| x == *b)) {
                return format!("{before}{base}");
            }
        }
        let name = t.as_ref().map_or(String::new(), CType::name);
        if self.is_one_place(values) {
            let address = address_of(&texts[0].s).unwrap_or_else(|| format!("&{}", texts[0].at(UNARY)));
            return format!("*({name} *){address}");
        }
        let texts: Vec<String> = texts.iter().map(|t| t.at(TERNARY)).collect();
        match &texts[..] {
            [p, n] => {
                self.files.helper("text");
                format!("text({p}, {n})")
            }
            [p, n, c] if n == c => {
                self.files.helper("list");
                format!("list({p}, {n})")
            }
            _ => format!("({name}){{{}}}", texts.join(", ")),
        }
    }

    /// Whether the parts follow each other in memory.
    fn is_one_place(&self, values: &[&Expr]) -> bool {
        let word = self.word();
        let addresses: Option<Vec<&Expr>> = values.iter().map(|e| if let Expr::Load { addr, size, float: false } = e { Some(&**addr).filter(|_| *size == word) } else { None }).collect();
        let Some(addresses) = addresses else { return false };
        if let Expr::Addr(first) = addresses[0] {
            return addresses.iter().zip(0..).all(|(a, n)| **a == Expr::Addr(first + n * u64::from(word)));
        }
        if let Expr::Stack(first) = addresses[0] {
            return addresses.iter().zip(0..).all(|(a, n)| **a == Expr::Stack(first + n * i64::from(word)));
        }
        let all: Vec<_> = addresses.iter().map(|a| split(a, &|e| self.is_pointer(e))).collect();
        all[0].base.is_some() && all.iter().zip(0..).all(|(p, n)| p.base == all[0].base && p.terms == all[0].terms && p.offset == all[0].offset.wrapping_add(n * i64::from(word)))
    }

    /// The results that a function writes one after the other, from the first of
    /// these nodes. Returns the text of each line, and how many nodes it took.
    fn written_results<'n>(&self, nodes: &'n [Node], first: &mut BTreeMap<usize, &'n Expr>) -> Option<(Vec<(String, &'n Origins)>, usize)> {
        if self.places.first.is_none() && self.places.outs.is_empty() {
            return None;
        }
        let store = |n: &'n Node| match n {
            Node::Stmt(Stmt::Store { addr: Expr::Var(v), value, from, .. }) => Some((*v, value, from)),
            _ => None,
        };
        let is_first = |v: VarId| self.places.first.as_ref().and_then(|f| f.vars.iter().position(|x| *x == Some(v)));
        let run: Vec<(VarId, &Expr, &Origins)> = nodes.iter().map_while(store).take_while(|s| is_first(s.0).is_some() || self.out_part(s.0).is_some()).collect();
        if run.is_empty() {
            return None;
        }
        let mut lines = Vec::new();
        let mut done: BTreeSet<VarId> = BTreeSet::new();
        for (v, value, from) in &run {
            if let Some(i) = is_first(*v) {
                first.insert(i, value);
                continue;
            }
            if done.contains(v) {
                continue;
            }
            let Some(n) = self.places.outs.values().find(|n| self.places.sets[**n].vars.contains(&Some(*v))) else { continue };
            let vars = &self.places.sets[*n].vars;
            let values: Option<Vec<&Expr>> = vars.iter().map(|x| run.iter().find(|r| Some(r.0) == *x).map(|r| r.1)).collect();
            if let Some(values) = values {
                lines.push((format!("*{} = {};", self.set_names[*n], self.whole(&values)), *from));
                done.extend(vars.iter().flatten());
            } else if let Some((name, part)) = self.out_part(*v) {
                lines.push((format!("{name}->{part} = {};", self.exact(value).s), *from));
            }
        }
        Some((lines, run.len()))
    }

    /// Parts of one value that the next lines set one after the other, written as
    /// one. Also returns the number of lines.
    fn set_together<'n>(&self, nodes: &'n [Node]) -> Option<(String, &'n Origins, usize)> {
        let part = |n: &'n Node| match n {
            Node::Stmt(Stmt::Assign(v, e, from)) => self.places.of.get(v).map(|p| (*p, *v, e, from)),
            _ => None,
        };
        let Some(((set, _), ..)) = part(nodes.first()?) else { return self.stored_together(nodes) };
        let count = self.places.sets[set].vars.len();
        let run: Vec<_> = nodes.iter().take(count).filter_map(part).filter(|p| p.0 .0 == set).collect();
        let values: Vec<&Expr> = (0..count).map(|i| run.iter().find(|r| r.0 .1 == i).map(|r| r.2)).collect::<Option<_>>()?;
        // They are all computed before any is set.
        let apart = run.iter().enumerate().all(|(i, r)| run[..i].iter().all(|before| !r.2.any(&mut |e| *e == Expr::Var(before.1))));
        let simple = values.iter().all(|e| !e.any(&mut |e| matches!(e, Expr::Call(_))));
        (apart && simple).then(|| (format!("{} = {};", self.set_names[set], self.whole(&values)), run[0].3, count))
    }

    /// The same for the parts of a value in memory.
    fn stored_together<'n>(&self, nodes: &'n [Node]) -> Option<(String, &'n Origins, usize)> {
        let types = &self.files.cx.program.image.told.types;
        let word = self.word();
        let store = |n: &'n Node| match n {
            Node::Stmt(Stmt::Store { addr, size, float: false, value, from, .. }) if *size == word => Some((self.place(addr, *size, false).s, value, from, addr)),
            _ => None,
        };
        // Other structures have parts with the same names.
        let starts = |addr: &Expr, t: &CType, part: &str| {
            let CType::Record(name) = t else { return false };
            let field = self.files.cx.program.symbols.records.get(name).and_then(|r| r.fields.iter().find(|f| f.name == part));
            let (base, distance) = super::copied::apart(addr);
            let at = distance.wrapping_sub(field.map_or(0, |f| f.offset as i64));
            let base = if let Expr::Stack(_) = base { Expr::Stack(at) } else { Expr::bin(Bin::Add, word, base, Expr::int(at as u64, word)) };
            !matches!(self.expr(&base).t, CType::Pointer(t) if matches!(&*t, CType::Record(r) if types.short.contains_key(r)) || !matches!(*t, CType::Record(_)))
        };
        let first = nodes.first().filter(|_| types.text.is_some()).and_then(store)?;
        for t in types.text.iter().chain(&types.list) {
            let parts = whole(&self.files.cx.program.symbols.records, t)?;
            let Some(base) = parts.iter().find_map(|p| first.0.strip_suffix(p.as_str())?.strip_suffix('.').filter(|_| starts(first.3, t, p))) else { continue };
            let run: Vec<_> = nodes.iter().take(parts.len()).filter_map(store).collect();
            let value = |p: &String| run.iter().find(|r| r.0.strip_prefix(base).and_then(|r| r.strip_prefix('.')) == Some(p)).map(|r| r.1);
            let Some(values) = parts.iter().map(value).collect::<Option<Vec<&Expr>>>() else { continue };
            // What they read could be what the first one changes.
            if values.iter().all(|v| !v.any(&mut |e| matches!(e, Expr::Load { .. } | Expr::Call(_)))) {
                return Some((format!("{base} = {};", self.whole(&values)), first.2, parts.len()));
            }
        }
        None
    }

    /// What `return` gives when the first result has several parts.
    fn whole_return(&self, e: &Expr, first: &BTreeMap<usize, &Expr>) -> Option<String> {
        let set = self.places.first.as_ref()?;
        if let Expr::Call(c) = e {
            return Some(self.raw(c)).filter(|_| first.is_empty());
        }
        let values: Option<Vec<&Expr>> = (0..set.vars.len()).map(|n| if n == 0 { Some(e) } else { first.get(&n).copied() }).collect();
        Some(self.whole(&values?))
    }

    /// The name of a method in the structure of a table.
    fn method_name(&self, table: &CType, offset: i64) -> Option<String> {
        let CType::Named(name) = table else { return None };
        let classes = &self.files.cx.program.classes;
        let (class, table) = *classes.shapes.tables.get(name)?;
        let word = i64::from(self.word());
        let position = usize::try_from(offset / word).ok().filter(|_| offset % word == 0)?;
        classes.labels(class, table).into_iter().nth(position)
    }

    /// A method that the code reads from a table and calls at once, when the
    /// object is next to the address of the table and goes to the method.
    fn table_method(&self, c: &Call, pointer: &Expr) -> Option<Text> {
        /// An address, without the constant that is added to it.
        fn apart(e: &Expr) -> (Option<&Expr>, i64) {
            match e {
                Expr::Stack(k) => (None, *k),
                Expr::Bin(Bin::Add, _, x, n) if n.as_const().is_some() => (Some(x), n.as_const().unwrap_or(0) as i64),
                e => (Some(e), 0),
            }
        }
        let name = self.files.cx.program.image.told.types.table.as_ref()?;
        let word = i64::from(self.word());
        let Expr::Load { addr, size, .. } = pointer else { return None };
        let (Some(table), at) = apart(addr) else { return None };
        let Expr::Load { addr: place, .. } = table else { return None };
        let (base, distance) = apart(place);
        let beside = |a: &Expr| matches!(a, Expr::Load { addr, .. } if apart(addr) == (base, distance - word));
        // The address where the result goes can come first.
        if i64::from(*size) != word || !c.args.iter().take(2).any(beside) {
            return None;
        }
        let fields = &self.files.cx.program.symbols.records.get(name)?.fields;
        let field = fields.iter().find(|f| f.offset as i64 == at && matches!(f.t, CType::Method(_)))?;
        let table = self.exact(table).cast(CType::Record(name.clone()).pointer());
        Some(Text::new(format!("{}->{}", table.at(POSTFIX), field.name), POSTFIX, field.t.clone()))
    }

    /// The method that a virtual call goes to: `shape->methods->area`.
    fn method(&self, site: u64, pointer: &Expr) -> (String, CType) {
        let cx = self.files.cx;
        let result = cx.virtual_result(site, &self.files.shared);
        let result = result.unwrap_or(self.address_int());
        let family = cx.family(site);
        let named = family.and_then(|(class, offset, position)| {
            let Expr::Load { addr, .. } = pointer else { return None };
            let distance = position as u64 * u64::from(self.word());
            let table = match &**addr {
                Expr::Bin(Bin::Add, _, table, by) if by.is_const(distance) => table,
                table if distance == 0 => table,
                _ => return None,
            };
            let classes = &cx.program.classes;
            let index = classes.list[class].tables.iter().position(|t| t.offset == offset)?;
            let name = classes.labels(class, index).swap_remove(position);
            let table = self.exact(table);
            // The object can be of a class based on this one.
            let known = if let CType::Pointer(t) = &table.t { self.method_name(t, distance as i64) } else { None };
            Some(match known {
                Some(name) => format!("{}->{name}", table.at(POSTFIX)),
                None => format!("{}->{name}", table.cast(classes.table_type(class, offset)).at(POSTFIX)),
            })
        });
        let text = named.unwrap_or_else(|| format!("(({} (*)()){})", result.name(), self.exact(pointer).at(UNARY)));
        (text, result)
    }

    fn statement(&self, s: &Stmt) -> String {
        if let Stmt::Assign(_, Expr::Call(c), _) | Stmt::Eval(Expr::Call(c), _) = s {
            if let Some(text) = self.whole_call(c) {
                return text;
            }
        }
        match s {
            Stmt::Assign(v, e, _) => self.assignment(*v, e),
            Stmt::Store { addr, size, value: Expr::Call(c), .. } if *size > LARGEST_NUMBER && matches!(c.callee, Callee::Same) => self.copy(addr, c),
            Stmt::Store { addr, size, float, value, .. } => {
                // A constant for a number of a structure, moved as raw bits.
                if let (Some(c), 4 | 8) = (value.as_const(), *size) {
                    let place = self.known_place(addr, *size, true);
                    if let Some(place) = place.filter(|_| self.known_place(addr, *size, false).is_none()) {
                        return format!("{} = {};", place.s, self.files.constant(c, &place.whole_type()));
                    }
                }
                if let Some(s) = self.bit_store(addr, *size, value) {
                    return s;
                }
                let float = *float || self.body.func_is_float(value);
                let place = self.place(addr, *size, float);
                let old = Expr::Load { addr: Box::new(addr.clone()), size: *size, float };
                self.update(&place, &old, value).unwrap_or_else(|| {
                    format!("{} = {};", place.s, self.assigned(value, &place.whole_type()).s)
                })
            }
            // Nothing uses the result.
            Stmt::Eval(Expr::Call(c), _) if matches!(c.callee, Callee::Pointer(_)) && self.files.cx.family(c.site).is_none() => {
                let call = Call { size: 0, ..(**c).clone() };
                format!("{};", self.expr(&Expr::Call(Box::new(call))).s)
            }
            Stmt::Eval(e, _) => format!("{};", self.expr(e).s),
            Stmt::Asm(addr, text) => {
                *self.asm.borrow_mut() = true;
                format!("/* 0x{addr:x}: {} */", text.replace("*/", "* /"))
            }
        }
    }

    /// The object at an address, when it has this size.
    fn object(&self, addr: &Expr, size: u8) -> Option<Text> {
        let place = self.expr(addr);
        let CType::Pointer(t) = &place.t else { return None };
        if !matches!(**t, CType::Record(_)) || self.files.size(t) != u64::from(size) {
            return None;
        }
        let is_name = |s: &&str| s.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.'));
        Some(match place.s.strip_prefix('&').filter(is_name) {
            Some(name) => Text::new(name.to_string(), POSTFIX, (**t).clone()),
            None => Text::new(format!("*{}", place.at(UNARY)), UNARY, (**t).clone()),
        })
    }

    /// Copies an object, whose type is that of the call.
    fn copy(&self, to: &Expr, c: &Call) -> String {
        let t = c.result.clone().unwrap_or(CType::Void);
        let shown = |addr: &Expr| match self.object(addr, c.size).filter(|k| k.t == t) {
            Some(k) => k.s,
            None => format!("*({}){}", t.clone().pointer().name(), self.expr(addr).at(UNARY)),
        };
        match &c.args[..] {
            [Expr::Load { addr, .. }] => format!("{} = {};", shown(to), shown(addr)),
            _ => format!("{} = {};", shown(to), self.doubt(c.size).s),
        }
    }

    fn assignment(&self, v: VarId, e: &Expr) -> String {
        let place = self.expr(&Expr::Var(v));
        self.update(&place, &Expr::Var(v), e)
            .unwrap_or_else(|| format!("{} = {};", place.s, self.assigned(e, &place.whole_type()).s))
    }

    /// The names of the bits that an assignment changes.
    fn update_bits(&self, place: &Text, b: &Expr, size: u8) -> Option<Text> {
        self.named_bits(b.as_const()?, place.list.as_deref()?, size)
    }

    /// `x = x + 1` as `x++`, and similar.
    fn update(&self, place: &Text, old: &Expr, value: &Expr) -> Option<String> {
        let Expr::Bin(op, size, a, b) = value else { return None };
        if **a != *old || place.t.size(self.word()) != *size {
            return None;
        }
        let float = place.t.is_float();
        if let CType::Pointer(element) = &place.t {
            let unit = self.files.size(element).max(1);
            let count = b.as_const().filter(|c| c % unit == 0)? / unit;
            return match (op, count) {
                (Bin::Add, 1) => Some(format!("{}++;", place.at(POSTFIX))),
                (Bin::Sub, 1) => Some(format!("{}--;", place.at(POSTFIX))),
                (Bin::Add, n) => Some(format!("{} += {n};", place.s)),
                (Bin::Sub, n) => Some(format!("{} -= {n};", place.s)),
                _ => None,
            };
        }
        let signed = place.t.is_signed();
        let s = match op {
            Bin::Add | Bin::Sub if b.is_const(1) => {
                let twice = if *op == Bin::Add { "++" } else { "--" };
                return Some(format!("{}{twice};", place.at(POSTFIX)));
            }
            Bin::Add | Bin::FAdd => "+=",
            Bin::Sub | Bin::FSub => "-=",
            Bin::Mul | Bin::FMul => "*=",
            Bin::FDiv => "/=",
            Bin::And => "&=",
            Bin::Or => "|=",
            Bin::Xor => "^=",
            Bin::SDiv if signed => "/=",
            Bin::SRem if signed => "%=",
            Bin::UDiv if !signed => "/=",
            Bin::URem if !signed => "%=",
            Bin::Shl => "<<=",
            Bin::Sar if signed => ">>=",
            Bin::Shr if !signed => ">>=",
            _ => return None,
        };
        let right = match op {
            _ if float => self.float(b, *size),
            Bin::And | Bin::Or | Bin::Xor if place.list.is_some() && self.update_bits(place, b, *size).is_some() => self.update_bits(place, b, *size)?,
            Bin::And | Bin::Or | Bin::Xor => match self.operation(value, *op, *size, a, b) {
                // Reuse the hexadecimal form of masks.
                _ if b.as_const().is_some_and(|c| c > 9) => {
                    let c = b.as_const().unwrap_or(0);
                    Text::new(format!("0x{c:x}{}", if c > 0x7fff_ffff { "LL" } else { "" }), ATOM, int(*size, true))
                }
                _ => self.sized_int(b, *size),
            },
            Bin::Shl | Bin::Shr | Bin::Sar => {
                let whole = self.operation(value, *op, *size, a, b).s;
                let count = whole.split_once(if *op == Bin::Shl { " << " } else { " >> " })?.1.to_string();
                Text::new(count, ATOM, int(4, true))
            }
            Bin::SDiv | Bin::SRem | Bin::UDiv | Bin::URem => self.typed_int(b, *size, signed),
            _ => self.assigned(b, &place.whole_type().plain()),
        };
        Some(format!("{} {s} {};", place.s, right.s))
    }

    /// Each line that comes from machine code starts with its addresses, which
    /// `take_links` removes from the finished text.
    fn nodes(&self, nodes: &[Node], depth: usize, out: &mut String) {
        let pad = "    ".repeat(depth);
        // Braces are left out around a single simple statement.
        let block = |body: &[Node], out: &mut String| {
            let mut inner = String::new();
            self.nodes(body, depth + 1, &mut inner);
            let one = body.iter().all(|n| matches!(n, Node::Stmt(s) if !matches!(s, Stmt::Asm(..)))) && !inner.contains(WHOLE);
            let simple = one || matches!(body, [.., Node::Return(..) | Node::Break | Node::Continue | Node::Goto(_)]);
            if simple && inner.lines().count() == 1 {
                let _ = write!(out, "\n{inner}");
                false
            } else {
                let _ = write!(out, " {{\n{inner}{pad}}}");
                true
            }
        };
        let mut skipped = 0;
        let mut first: BTreeMap<usize, &Expr> = BTreeMap::new();
        for (i, n) in nodes.iter().enumerate() {
            if skipped > 0 {
                skipped -= 1;
                continue;
            }
            if let Some((lines, count)) = self.written_results(&nodes[i..], &mut first) {
                lines.iter().for_each(|(text, from)| {
                    let _ = writeln!(out, "{}{pad}{text}", mark(from));
                });
                skipped = count - 1;
                continue;
            }
            if let Some((text, from, count)) = self.set_together(&nodes[i..]) {
                let _ = writeln!(out, "{}{pad}{text}", mark(from));
                skipped = count - 1;
                continue;
            }
            match n {
                // The call before has it.
                Node::Stmt(Stmt::Assign(_, Expr::Call(c), _)) if matches!(c.callee, Callee::Result(_)) => {}
                Node::Stmt(s) => {
                    let _ = writeln!(out, "{}{pad}{}", mark(&s.origins()), self.statement(s));
                }
                Node::If(_, _, _, from) => {
                    let _ = write!(out, "{}{pad}", mark(from));
                    self.branch(n, depth, out);
                }
                Node::While(c, body, from) => {
                    let at = mark(from);
                    if body.is_empty() {
                        let _ = writeln!(out, "{at}{pad}while ({})\n{pad}    ;", self.condition(c).s);
                        continue;
                    }
                    let _ = write!(out, "{at}{pad}while ({})", self.condition(c).s);
                    if block(body, out) {
                        out.push('\n');
                    }
                }
                Node::DoWhile(body, c, from) => {
                    let mut inner = String::new();
                    self.nodes(body, depth + 1, &mut inner);
                    let _ = writeln!(out, "{pad}do {{\n{inner}{}{pad}}} while ({});", mark(from), self.condition(c).s);
                }
                Node::For(init, c, step, body, from) => {
                    let first = init.as_ref().map(Stmt::origins).unwrap_or_default();
                    let at = mark(&first.with(from).with(&step.origins()));
                    let init = init.as_ref().map(|s| self.statement(s)).unwrap_or(";".to_string());
                    let step = self.statement(step);
                    let head = format!("for ({init} {}; {})", self.condition(c).s, step.trim_end_matches(';'));
                    if body.is_empty() {
                        let _ = writeln!(out, "{at}{pad}{head}\n{pad}    ;");
                        continue;
                    }
                    let _ = write!(out, "{at}{pad}{head}");
                    if block(body, out) {
                        out.push('\n');
                    }
                }
                Node::Loop(body) => {
                    let mut inner = String::new();
                    self.nodes(body, depth + 1, &mut inner);
                    let _ = writeln!(out, "{pad}while (1) {{\n{inner}{pad}}}");
                }
                Node::Switch(e, cases, from) => {
                    let subject = self.exact(e);
                    let size = self.body.func.size_of(e);
                    let listed = subject.t.size(self.word());
                    let letters = subject.t == CType::Char
                        || cases.iter().flat_map(|c| &c.values).all(|v| (0x20..0x7f).contains(v))
                            && cases.iter().flat_map(|c| &c.values).any(|v| (0x41..0x7b).contains(v));
                    let subject = if subject.t.is_pointer() { subject.cast(self.address_int()) } else { subject };
                    let _ = writeln!(out, "{}{pad}switch ({}) {{", mark(from), subject.s);
                    for c in cases {
                        for v in &c.values {
                            let named = subject.list.as_deref().and_then(|list| self.files.named_value(*v as u64, list, listed));
                            let text = named.map(|n| n.s).or_else(|| character(*v as u64).filter(|_| letters));
                            let text = text.unwrap_or_else(|| literal(*v as u64, size.max(4), true).s);
                            let _ = writeln!(out, "{pad}case {text}:");
                        }
                        if c.default {
                            let _ = writeln!(out, "{pad}default:");
                        }
                        self.nodes(&c.body, depth + 1, out);
                    }
                    let _ = writeln!(out, "{pad}}}");
                }
                Node::Repeat(start, body, from) => {
                    let _ = write!(out, "{}{pad}{}", mark(from), self.repeated(start));
                    if block(body, out) {
                        out.push('\n');
                    }
                }
                Node::Try(body, catches) => {
                    if catches.iter().all(|c| c.number != ERRORS) {
                        self.files.helper("try");
                    }
                    let mut inner = String::new();
                    self.nodes(body, depth + 1, &mut inner);
                    let _ = write!(out, "{pad}try {{\n{inner}{pad}}}");
                    for c in catches {
                        let mut inner = String::new();
                        self.nodes(&c.body, depth + 1, &mut inner);
                        let _ = write!(out, " catch ({}) {{\n{inner}{pad}}}", self.received(c));
                    }
                    out.push('\n');
                }
                Node::Break => {
                    let _ = writeln!(out, "{pad}break;");
                }
                Node::Continue => {
                    let _ = writeln!(out, "{pad}continue;");
                }
                Node::Return(None, from) => {
                    let _ = writeln!(out, "{}{pad}return;", mark(from));
                }
                Node::Return(Some(e), from) if self.places.first.is_some() => {
                    let text = self.whole_return(e, &std::mem::take(&mut first)).unwrap_or_else(|| self.exact(e).s);
                    let _ = writeln!(out, "{}{pad}return {text};", mark(from));
                }
                Node::Return(Some(e), from) => {
                    let _ = writeln!(out, "{}{pad}return {};", mark(from), self.assigned(&known_bits(e), &self.typed.result).s);
                }
                Node::Goto(b) => {
                    let _ = writeln!(out, "{pad}goto {};", self.label(*b));
                }
                Node::Stop => {}
                Node::Label(b) => {
                    let _ = writeln!(out, "{}{}:;", "    ".repeat(depth.saturating_sub(1)), self.label(*b));
                }
            }
        }
    }

    fn throw(&self, c: &Call, what: Option<&str>, maker: Option<&str>) -> Text {
        self.files.helper("throw");
        let Some(what) = what else { return Text::new("throw", ATOM, CType::Void) };
        // Damage can hide what the call receives.
        let given = c.args.first().unwrap_or(&Expr::Unknown(self.files.cx.program.image.abi.word(), 0)).clone();
        let value = match maker {
            // The object is somewhere in memory.
            Some("") => {
                let t = self.files.cx.caught(what).map_or(CType::Void.pointer(), |t| if what.ends_with('*') { t.pointer() } else { t });
                let object = self.assigned(&given, &t);
                if matches!(&object.t, CType::Pointer(t) if **t != CType::Void) { format!("*{}", object.at(UNARY)) } else { object.s }
            }
            Some(name) => {
                self.files.thrown.borrow_mut().insert(name.to_string());
                let args: Vec<String> = c.args.iter().map(|a| self.exact(a).at(TERNARY)).collect();
                format!("{name}({})", args.join(", "))
            }
            None => {
                // For an address, the type is the one of the value itself.
                let t = match self.files.cx.caught(what) {
                    Some(CType::Pointer(t)) if !what.ends_with('*') => *t,
                    Some(t) => t,
                    None => self.address_int(),
                };
                self.assigned(&given, &t).s
            }
        };
        Text::new(format!("throw {value}"), 0, CType::Void)
    }

    /// What is between the parentheses of a `catch`.
    fn received(&self, c: &Catch) -> String {
        if c.number == ERRORS {
            return "Err".into();
        }
        let Some(what) = &self.body.func.caught[c.number] else { return "...".into() };
        let t = self.files.cx.caught(what).unwrap_or(CType::Void.pointer());
        c.var.map_or_else(|| t.name(), |v| t.declare(&self.names[v]))
    }

    fn label(&self, b: BlockId) -> String {
        format!("block_{:x}_{b}", self.body.func.blocks[b].addr)
    }

    fn branch(&self, n: &Node, depth: usize, out: &mut String) {
        let Node::If(c, yes, no, _) = n else { return };
        let pad = "    ".repeat(depth);
        let _ = write!(out, "if ({})", self.condition(c).s);
        let single = |b: &[Node]| {
            matches!(b, [Node::Stmt(s)] if !matches!(s, Stmt::Asm(..)))
                || matches!(b, [Node::Return(..) | Node::Break | Node::Continue | Node::Goto(_)])
        };
        let braces = !single(yes) || !(no.is_empty() || single(no) || matches!(no[..], [Node::If(..)]));
        let mut inner = String::new();
        self.nodes(yes, depth + 1, &mut inner);
        if braces {
            let _ = write!(out, " {{\n{inner}{pad}}}");
        } else {
            let _ = write!(out, "\n{}", inner);
        }
        if no.is_empty() {
            if braces {
                out.push('\n');
            }
            return;
        }
        // The marks of `else if` come before the brace that closes the first part.
        if let ([Node::If(_, _, _, from)], true) = (&no[..], braces) {
            let line = out.rfind('\n').map_or(0, |i| i + 1);
            out.insert_str(line, &mark(from));
        }
        let at = if let ([Node::If(_, _, _, from)], false) = (&no[..], braces) { mark(from) } else { String::new() };
        let _ = write!(out, "{at}{}else", if braces { " ".to_string() } else { pad.clone() });
        if let [next @ Node::If(..)] = &no[..] {
            out.push(' ');
            self.branch(next, depth, out);
            return;
        }
        let mut inner = String::new();
        self.nodes(no, depth + 1, &mut inner);
        if braces || !single(no) {
            let _ = writeln!(out, " {{\n{inner}{pad}}}");
        } else {
            let _ = write!(out, "\n{inner}");
        }
    }
}

impl Text {
    fn with_precedence(self, precedence: u8) -> Text {
        Text { precedence, ..self }
    }
}

#[derive(PartialEq)]
enum Kind {
    Pointer,
    Array,
    Scalar,
}

struct Base {
    text: Text,
    element: CType,
    delta: i64,
    kind: Kind,
}

/// An expression without the conversions around it, and the number of low bits
/// that all of them keep.
fn without_casts(mut e: &Expr) -> (&Expr, u32) {
    let mut limit = 64;
    while let Expr::Cast(Cast::Zext | Cast::Trunc, from, to, x) = e {
        limit = limit.min(u32::from(*from.min(to)) * 8);
        e = x;
    }
    (e, limit)
}

/// Bits that can be set in the value of an expression.
fn possible_bits(e: &Expr) -> u64 {
    match e {
        Expr::Const(c, _) => *c,
        Expr::Cast(Cast::Zext | Cast::Trunc, from, to, x) => possible_bits(x) & u64::MAX >> (64 - u32::from(*from.min(to)) * 8),
        Expr::Bin(Bin::And, _, a, b) => possible_bits(a) & possible_bits(b),
        Expr::Bin(Bin::Or, _, a, b) => possible_bits(a) | possible_bits(b),
        Expr::Bin(Bin::Shl, _, a, n) if n.as_const().is_some_and(|n| n < 64) => possible_bits(a) << n.as_const().unwrap_or(0),
        Expr::Bin(Bin::Shr, _, a, n) if n.as_const().is_some_and(|n| n < 64) => possible_bits(a) >> n.as_const().unwrap_or(0),
        Expr::Bin(Bin::Mul, _, a, n) if n.as_const().is_some_and(u64::is_power_of_two) => {
            possible_bits(a) << n.as_const().unwrap_or(1).trailing_zeros()
        }
        _ => u64::MAX,
    }
}

fn is_logical(e: &Expr) -> bool {
    super::simplify::is_boolean(e)
}

/// Writes all the functions, or those of `alone` with all that they need.
pub fn write(cx: &Context, bodies: &[Body], failed: &BTreeSet<u64>, hidden: &[Hidden], alone: Option<&Alone>) -> Output {
    write_with(cx, bodies, &prepare(cx, bodies), failed, hidden, alone, false)
}

/// A `piece` only declares the data that it uses.
pub fn write_with(cx: &Context, bodies: &[Body], prepared: &Prepared, failed: &BTreeSet<u64>, hidden: &[Hidden], alone: Option<&Alone>, piece: bool) -> Output {
    let Prepared { typed, shared, globals, names, joined, prototypes: elsewhere } = prepared;
    let new_files = || Files {
        cx,
        hidden,
        shared,
        joined,
        headers: RefCell::new(BTreeSet::from(["stdint.h"])),
        helpers: RefCell::default(),
        unknown: RefCell::default(),
        thrown: RefCell::default(),
        missing: RefCell::default(),
        used: RefCell::default(),
        globals,
        names,
        refused: RefCell::default(),
    };
    let files = new_files();
    let mut functions: Vec<(u64, String, Summary)> = Vec::new();
    let mut prototypes: BTreeMap<u64, String> = BTreeMap::new();
    let known: BTreeMap<u64, usize> = bodies.iter().enumerate().map(|(i, b)| (b.addr, i)).collect();
    let mut data: BTreeMap<u64, (String, String)> = BTreeMap::new();
    // What is written can need more functions and more data.
    let mut done: BTreeSet<u64> = BTreeSet::new();
    let mut next: Vec<u64> = match alone {
        Some(chosen) => chosen.functions.iter().copied().collect(),
        None => known.keys().chain(failed).copied().collect(),
    };
    let mut left = alone.and_then(|a| a.depth);
    while !next.is_empty() {
        let now: Vec<u64> = std::mem::take(&mut next).into_iter().filter(|a| done.insert(*a)).collect();
        if !piece {
            progress::TEXT.start();
        }
        let write = |addr| {
            if !piece {
                progress::TEXT.step(now.len());
            }
            let &i = known.get(&addr)?;
            let own = new_files();
            Some((write_function(&own, &bodies[i], &typed[i]), own))
        };
        let written = if now.len() < 100 { super::one_by_one(&now, write) } else { super::in_parallel(&now, write) };
        for (addr, written) in now.into_iter().zip(written) {
            if let Some(((prototype, text, summary), own)) = written.flatten() {
                files.add(own);
                prototypes.insert(addr, prototype);
                functions.push((addr, text, summary));
            } else if known.contains_key(&addr) || failed.contains(&addr) {
                functions.push(not_decompiled(&files, addr));
            }
        }
        let called = files.missing.borrow().clone();
        loop {
            let used = || files.used.borrow().iter().copied().filter(|a| !data.contains_key(a)).collect::<Vec<u64>>();
            let wanted: Vec<u64> = if alone.is_some() { used() } else { files.globals.keys().copied().filter(|a| !data.contains_key(a)).collect() };
            if wanted.is_empty() {
                break;
            }
            for addr in wanted {
                data.insert(addr, write_global(&files, addr).unwrap_or_default());
            }
            // The definitions are elsewhere, with all that they need.
            if piece {
                files.missing.replace(called);
                break;
            }
        }
        if alone.is_some() && left != Some(0) {
            left = left.map(|n| n - 1);
            next.extend(files.missing.borrow().difference(&done));
        }
    }
    // Functions that are written elsewhere are declared as they are there.
    let others: Vec<u64> = files.missing.borrow().iter().copied().filter(|a| !prototypes.contains_key(a)).collect();
    for addr in others {
        let Some(&i) = known.get(&addr) else { continue };
        let seen = elsewhere.lock().unwrap_or_else(|e| e.into_inner()).get(&addr).cloned();
        let prototype = seen.or_else(|| super::guarded(|| write_function(&new_files(), &bodies[i], &typed[i]).0));
        if let Some(p) = prototype {
            elsewhere.lock().unwrap_or_else(|e| e.into_inner()).insert(addr, p.clone());
            prototypes.insert(addr, p);
        }
    }
    let data: Vec<(String, String)> = data.into_values().filter(|d| !d.0.is_empty()).collect();
    functions.sort_by_key(|f| f.0);

    let base = "program";
    let mut header = String::from("// Generated by BigGameHunter. Names without symbols are suggestions.\n#pragma once\n\n");
    let mut structures = String::new();
    if cx.symbols() {
        let text = functions.iter().map(|f| &f.1).chain(data.iter().map(|d| &d.0)).chain(prototypes.values());
        let mut text: Vec<&str> = text.map(String::as_str).collect();
        let types = &cx.program.image.told.types;
        let hidden: Vec<String> = types.text.iter().chain(&types.list).filter(|_| !files.helpers.borrow().is_empty()).map(CType::name).collect();
        text.extend(hidden.iter().map(String::as_str));
        let (definitions, needed) = super::records::define(cx, &files.shared, &text);
        structures = definitions;
        needed.into_iter().for_each(|h| files.header(h));
    }
    if matches!(cx.program.image.abi, crate::image::Abi::SysV | crate::image::Abi::Arm64) {
        header.push_str("#define _GNU_SOURCE\n");
    }
    // On Windows, the network is in other headers, which must come before
    // `windows.h`, and the others need it before them.
    let windows = cx.program.image.format == crate::image::Format::Pe;
    let place = |h: &&'static str| match *h {
        "sys/socket.h" if windows => (0, "winsock2.h"),
        "netdb.h" | "arpa/inet.h" if windows => (1, "ws2tcpip.h"),
        "winsock2.h" => (0, "winsock2.h"),
        "ws2tcpip.h" => (1, "ws2tcpip.h"),
        "windows.h" => (2, "windows.h"),
        h => (3, h),
    };
    let headers = files.headers.borrow();
    for (_, h) in headers.iter().map(|h| place(h)).collect::<BTreeSet<_>>() {
        let _ = writeln!(header, "#include <{h}>");
    }
    drop(headers);
    let mut helpers = files.helpers.borrow().clone();
    if helpers.remove(POINTERS) {
        let _ = write!(header, "\n// The pointers only say what their functions seem to receive.\n#pragma GCC diagnostic ignored \"-Wincompatible-pointer-types\"\n");
    }
    if !helpers.is_empty() {
        if helpers.iter().any(|h| h.contains("fill")) && !files.headers.borrow().contains("stddef.h") {
            header.push_str("#include <stddef.h>\n");
        }
        header.push_str("\n// Operations without a C operator.\n");
        for (name, text) in HELPERS {
            if helpers.contains(name) {
                let types = &cx.program.image.told.types;
                let text = types.text.as_ref().map_or(text.to_string(), |t| text.replace("struct string", &t.name()));
                let _ = writeln!(header, "{text}");
            }
        }
    }
    if !structures.is_empty() {
        let _ = write!(header, "\n// Structures\n{structures}");
    }
    let unknown = files.unknown.borrow();
    if !unknown.is_empty() {
        header.push_str("\n// Library functions whose declaration is not known.\n");
        let pack = cx.program.pack;
        // Several functions of one name can take different parameters.
        let mut declared: BTreeMap<String, (CType, Vec<String>)> = BTreeMap::new();
        for name in unknown.iter() {
            let result = pack.prototype(name, &cx.program.image).map_or(int(8, true), |p| p.result);
            let entry = declared.entry(crate::model::shown(pack, name)).or_insert((result, Vec::new()));
            entry.1.extend(pack.readable(name).map(|r| r.1));
        }
        for (name, (result, mut full)) in declared {
            let last = full.pop().map_or(String::new(), |f| format!(" // {f}"));
            for f in full {
                let _ = writeln!(header, "// {f}");
            }
            let _ = writeln!(header, "{};{last}", result.declare(&format!("{name}()")));
        }
    }
    let thrown = files.thrown.borrow();
    if !thrown.is_empty() {
        header.push_str("\n// Constructors after `new` and `throw`.\n");
        thrown.iter().for_each(|name| header.push_str(&format!("void *{name}();\n")));
    }
    let missing = files.missing.borrow();
    let hidden: Vec<u64> = missing.iter().copied().filter(|a| !prototypes.contains_key(a)).collect();
    if !hidden.is_empty() {
        header.push_str("\n// Functions that were not decompiled.\n");
        for a in hidden {
            let result = joined.first(a).map_or("int64_t".into(), |g| g.t.name());
            let _ = writeln!(header, "{result} {}(); // 0x{a:x}", cx.program.functions[&a].name);
        }
    }
    if !data.is_empty() {
        header.push_str("\n// Global data\n");
        for (declaration, _) in &data {
            let _ = writeln!(header, "extern {declaration};");
        }
    }
    header.push_str("\n// Functions\n");
    for (addr, p) in &prototypes {
        // The others are in the code, with their address.
        let place = if done.contains(addr) { String::new() } else { format!(" // 0x{addr:x}") };
        let _ = writeln!(header, "{p};{place}");
    }

    let mut refused = files.refused.take();
    if alone.is_none() && cx.program.own_functions().all(|f| functions.binary_search_by_key(&f.addr, |o| o.0).is_ok()) {
        let shown = |a: &u64| files.globals.contains_key(a) || cx.program.functions.values().any(|f| f.code.contains_key(a));
        let lost = cx.program.project.comments.keys().filter(|a| !shown(a));
        refused.extend(lost.map(|a| format!("0x{a:x}: this comment belongs to no function, instruction or variable of the C")));
    }
    refused.sort();
    let about: String = cx.program.pack.introduction().lines().map(|l| format!("// {l}\n")).collect();
    let start = format!("// Generated by BigGameHunter.\n{about}#include \"{base}.h\"\n");
    let size: usize = functions.iter().map(|f| f.1.len() + 1).chain(data.iter().map(|d| d.1.len() + 1)).sum();
    let mut rest = String::with_capacity(start.len() + 1 + size);
    rest.push_str(&start);
    if !data.is_empty() && !piece {
        rest.push('\n');
        for (_, definition) in &data {
            let _ = writeln!(rest, "{definition}");
        }
    }
    // What was asked for comes apart from what it needs.
    let mut chosen = start;
    for (addr, text, _) in &mut functions {
        let file = if alone.is_some_and(|a| a.functions.contains(addr)) { &mut chosen } else { &mut rest };
        file.push('\n');
        // All the code twice is too much for a large program.
        file.push_str(&std::mem::take(text));
    }
    let source = |name: &str, text: String| {
        let (text, links) = links::take(&text);
        SourceFile { name: name.to_string(), text, links }
    };
    let mut written = vec![SourceFile { name: format!("{base}.h"), text: header, links: Vec::new() }];
    if alone.is_some() {
        written.push(source("feature.c", chosen));
        written.push(source("needed.c", rest));
    } else {
        written.push(source(&format!("{base}.c"), rest));
    }
    let (mut calls, mut uses) = (BTreeSet::new(), BTreeSet::new());
    for body in bodies.iter().filter(|b| done.contains(&b.addr)) {
        links::references(cx.program, &body.func, &mut calls, &mut uses);
    }
    Output {
        places: BTreeMap::new(),
        pieces: BTreeMap::new(),
        types: Vec::new(),
        items: BTreeMap::new(),
        locals: BTreeMap::new(),
        files: written,
        functions: functions.into_iter().map(|f| f.2).collect(),
        refused,
        calls: calls.into_iter().collect(),
        uses: uses.into_iter().collect(),
        callbacks: bodies.iter().filter(|b| done.contains(&b.addr)).flat_map(|b| links::callbacks(cx.program, &b.func)).collect(),
        data: data.into_iter().map(|d| links::take(&d.1).0).collect(),
    }
}

/// Says that a function is there, although its C is not.
fn not_decompiled(files: &Files, addr: u64) -> (u64, String, Summary) {
    let name = files.cx.program.functions[&addr].name.clone();
    let note = "This version could not decompile it; `bgh disasm` shows its machine code".to_string();
    let text = format!("// {name}, at 0x{addr:x}\n// Incomplete: {note}\n");
    files.missing.borrow_mut().insert(addr);
    let size = text.len();
    (addr, text, Summary { addr, name, level: "L0", notes: vec![note], gotos: 0, size })
}

fn write_function(files: &Files, body: &Body, typed: &Typed) -> (String, String, Summary) {
    let source = &files.cx.program.functions[&body.addr];
    let mut nodes = structure(&body.func);
    super::phrases::find(files.cx, &body.func, &mut nodes);
    let places = Places::find(files.cx, files.joined, body, typed);
    let mut typed = typed.clone();
    let text = &files.cx.program.image.told.types.text;
    for set in &places.sets {
        for (i, v) in set.vars.iter().enumerate().filter_map(|(i, v)| Some((i, (*v)?))) {
            match i {
                0 if Some(&set.t) != text.as_ref() => {}
                0 => typed.vars[v] = CType::Int(1, true).pointer(),
                _ => typed.vars[v] = int(body.func.word, true),
            }
        }
    }
    let typed = &typed;
    let (mut names, object_names, unused) = choose_names(files, body, typed, &nodes, &places);
    let set_names = name_sets(&places, &mut names, &unused, body);
    let printer = Printer {
        files,
        body,
        typed,
        names,
        object_names,
        places,
        set_names,
        wanted: super::several::wanted(&body.func),
        unknown: RefCell::new(false),
        asm: RefCell::new(false),
        received: BTreeMap::new(),
        inside: super::ends::find(files.cx.program, &body.func),
        comparing: Cell::new(false),
    };
    let printer = Printer { received: printer.received_through_pointers(), ..printer };
    let params: Vec<String> = body
        .params
        .iter()
        .enumerate()
        .filter_map(|(i, _)| {
            let inside = |all: &BTreeMap<usize, usize>| all.iter().any(|(first, n)| i > *first && i < first + printer.places.sets[*n].vars.len());
            if inside(&printer.places.params) || inside(&printer.places.outs) {
                return None;
            }
            if let Some(n) = printer.places.params.get(&i) {
                return Some(printer.places.sets[*n].t.declare(&printer.set_names[*n]));
            }
            if let Some(n) = printer.places.outs.get(&i) {
                return Some(printer.places.sets[*n].t.clone().pointer().declare(&printer.set_names[*n]));
            }
            if body.param_vars[i].is_some() && printer.places.first.as_ref().is_some_and(|f| f.vars.contains(&body.param_vars[i])) {
                return None;
            }
            let t = files.shared.params.get(&(body.addr, i)).cloned().unwrap_or(int(body.func.word, true));
            let name = body.param_vars[i].map_or_else(|| unused[i].clone(), |v| printer.names[v].clone());
            Some(printer.declare(body.param_vars[i], &t, &name))
        })
        .collect();
    let list = if params.is_empty() { "void".to_string() } else { params.join(", ") };
    let list = if body.variadic { format!("{list}, ...") } else { list };
    let result = printer.places.first.as_ref().map_or(&typed.result, |f| &f.t);
    let prototype = result.declare(&format!("{}({list})", source.name));

    let mut code = String::new();
    printer.nodes(&nodes, 1, &mut code);
    // A final `return;` adds nothing.
    let last = code.trim_end().rfind('\n').map_or(0, |i| i + 1);
    if links::split(&code[last..]).1 == "    return;\n" && (last == 0 || code[..last].ends_with(";\n") || code[..last].ends_with("}\n")) {
        code.truncate(last);
    }
    let inside = files.cx.program.project.comments.iter().filter(|c| *c.0 != body.addr && source.code.contains_key(c.0));
    for (addr, text) in inside {
        links::comment(&mut code, *addr, &one_line(text));
    }
    for h in files.hidden.iter().filter(|h| h.function == body.addr) {
        links::comment(&mut code, h.at, &format!("text made here: {}", quote(&h.text)));
    }
    let mut used: BTreeSet<VarId> = BTreeSet::new();
    let mut objects: BTreeSet<usize> = BTreeSet::new();
    body.func.for_each_expr(&mut |e| {
        e.visit(&mut |e| match e {
            Expr::Var(v) => {
                used.insert(*v);
            }
            Expr::Stack(k) => {
                objects.extend(body.object_index(*k));
            }
            _ => {}
        })
    });
    for s in body.func.blocks.iter().flat_map(|b| &b.stmts) {
        if let Stmt::Assign(v, _, _) = s {
            used.insert(*v);
        }
    }
    let mut declarations = String::new();
    let mut by_type: Vec<(String, Vec<String>)> = Vec::new();
    // `return f();` no longer needs a variable, for example.
    let words: BTreeSet<&str> = code.split(|c: char| !c.is_alphanumeric() && c != '_').collect();
    for (n, set) in printer.places.sets.iter().enumerate() {
        let is_param = printer.places.params.values().chain(printer.places.outs.values()).any(|p| *p == n);
        if !is_param && words.contains(printer.set_names[n].as_str()) {
            match by_type.iter_mut().find(|x| x.0 == set.t.name()) {
                Some(x) => x.1.push(printer.set_names[n].clone()),
                None => by_type.push((set.t.name(), vec![printer.set_names[n].clone()])),
            }
        }
    }
    for v in used {
        if printer.places.of.contains_key(&v) {
            continue;
        }
        if !words.contains(printer.names[v].as_str()) || body.func.vars[v].param.is_some() && body.param_vars.contains(&Some(v)) {
            continue;
        }
        let t = &typed.vars[v];
        let name = printer.names[v].clone();
        if t.is_pointer() {
            by_type.push((printer.declare(Some(v), t, &name), Vec::new()));
            continue;
        }
        match by_type.iter_mut().find(|x| x.0 == t.name() && !x.1.is_empty()) {
            Some(x) => x.1.push(name),
            None => by_type.push((t.name(), vec![name])),
        }
    }
    if words.contains(IGNORED) {
        by_type.push((int(8, true).name(), vec![IGNORED.to_string()]));
    }
    for (t, names) in by_type {
        let _ = match names.is_empty() {
            true => writeln!(declarations, "    {t};"),
            false => writeln!(declarations, "    {t} {};", names.join(", ")),
        };
    }
    for i in objects {
        let o = &body.objects[i];
        let t = &typed.objects[i];
        let count = (o.end - o.start) / files.size(t).max(1) as i64;
        let name = &printer.object_names[i];
        let text = if let Some(l) = body.local_object(i) {
            l.t.declare(name)
        } else if count == 1 { t.declare(name) } else { t.declare(&format!("{name}[{count}]")) };
        let _ = writeln!(declarations, "    {text};");
    }

    let mut notes = Vec::new();
    if source.damaged {
        notes.push("some instructions could not be followed".to_string());
    }
    if *printer.asm.borrow() {
        notes.push("some instructions are shown as comments".to_string());
    }
    if *printer.unknown.borrow() {
        notes.push("some values could not be determined".to_string());
    }
    let gotos = code.lines().filter(|l| l.trim_start().starts_with("goto ")).count();
    let level = if notes.is_empty() { "L2" } else { "L1" };
    let mut text = format!("// 0x{:x}, found by {}\n", body.addr, source.found.describe());
    if let Some(title) = files.cx.program.titles.get(&body.addr) {
        text = format!("// {title}\n{text}");
    }
    if let Some(origin) = files.cx.program.image.told.origins.get(&body.addr) {
        let _ = writeln!(text, "// {}.", one_line(origin));
    }
    if let Some(known) = files.cx.program.outline.as_ref().and_then(|o| o.known(body.addr)).filter(|k| !k.role.is_empty()) {
        let _ = writeln!(text, "// {}.", one_line(&known.role));
    }
    if !notes.is_empty() {
        let _ = writeln!(text, "// Incomplete: {}.", notes.join("; "));
    }
    if let Some(part) = &body.part {
        let _ = writeln!(text, "// Only a part of it: {}.", one_line(part));
    }
    if gotos > 0 {
        let _ = writeln!(text, "// Uses goto: no loop or test expresses {gotos} of its jumps.");
    }
    if let Some(comment) = files.cx.program.project.comments.get(&body.addr) {
        let _ = writeln!(text, "// {}", one_line(comment));
    }
    let gap = if declarations.is_empty() || code.is_empty() { "" } else { "\n" };
    let _ = writeln!(text, "{}{prototype}\n{{\n{declarations}{gap}{code}}}", mark(&Origins::at(body.addr)));
    let summary = Summary { addr: body.addr, name: source.name.clone(), level, notes, gotos, size: links::take(&text).0.len() };
    (prototype, text, summary)
}

/// The address of a place, from how it is written, when this is simple.
fn address_of(place: &str) -> Option<String> {
    if let Some(array) = place.strip_suffix("[0]") {
        return Some(array.to_string()).filter(|a| is_path(a));
    }
    let pointer = place.strip_prefix('*')?;
    // `*(int64_t *)p`
    let bare = pointer.strip_prefix('(').and_then(|p| p.split_once(" *)")).filter(|p| is_path(p.0)).map(|p| p.1);
    Some(bare.unwrap_or(pointer).to_string()).filter(|p| is_path(p))
}

/// Whether a text of C only has names, and what leads from one to another.
fn is_path(text: &str) -> bool {
    text.replace("->", ".").chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.'))
}

/// Names the values that take several variables after their first part, and the
/// variables after them.
fn name_sets(places: &Places, names: &mut [String], unused: &[String], body: &Body) -> Vec<String> {
    let mut out = Vec::new();
    for (n, set) in places.sets.iter().enumerate() {
        let of_param = |all: &BTreeMap<usize, usize>| all.iter().find(|p| *p.1 == n).map(|p| *p.0);
        let is_out = of_param(&places.outs).is_some();
        let param = of_param(&places.params).or(of_param(&places.outs));
        let own = |i: usize| body.param_vars[i].map_or(unused[i].clone(), |v| names[v].clone());
        let name = match param {
            Some(i) => own(i),
            None => set.vars.iter().flatten().map(|v| names[*v].clone()).find(|n| !n.is_empty()).unwrap_or_default(),
        };
        for (v, part) in set.vars.iter().zip(&set.parts).filter(|_| !is_out) {
            if let Some(v) = v {
                names[*v] = format!("{name}.{part}");
            }
        }
        out.push(name);
    }
    out
}

/// A comment ends with its line, even after a `\\`.
fn one_line(comment: &str) -> String {
    let text: String = comment.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let end = if text.ends_with('\\') { "." } else { "" };
    text + end
}

/// Name of the variable for the results that the code does not use.
const IGNORED: &str = "not_used";

/// Start of the names of values that are only there to be cut into parts.
const WHOLE: &str = "whole_";

/// Name of the object that a function belongs to.
const OWN: &str = "Me";

fn parameter_name(files: &Files, source: &Function, i: usize) -> String {
    if let Some(p) = files.cx.program.described(source.addr).and_then(|f| f.params.get(i)).filter(|p| !p.name.is_empty()) {
        return p.name.clone();
    }
    if let Some(method) = files.cx.described_method(source.addr).filter(|m| m.class.is_some()) {
        return match i.checked_sub(1) {
            None => OWN.to_string(),
            Some(i) => method.params.get(i).map_or_else(|| format!("a{}", i + 1), |p| crate::model::identifier(&p.0)),
        };
    }
    let role = files.cx.program.pack.role(&source.name, &files.cx.program.image);
    match (role, i) {
        (Some(_), 0) if source.name == "main" => "argc".to_string(),
        (Some(_), 1) if source.name == "main" => "argv".to_string(),
        (Some(_), 2) if source.name == "main" => "envp".to_string(),
        _ => format!("a{}", i + 1),
    }
}

fn choose_names(files: &Files, body: &Body, typed: &Typed, nodes: &[Node], places: &Places) -> (Vec<String>, Vec<String>, Vec<String>) {
    let source = &files.cx.program.functions[&body.addr];
    let mut names = vec![String::new(); body.func.vars.len()];
    let mut taken = Taken { everywhere: Some(files.names), here: BTreeSet::new() };
    let mut used = vec![false; names.len()];
    body.func.for_each_expr(&mut |e| {
        e.visit(&mut |e| match e {
            Expr::Var(v) => used[*v] = true,
            // A variable with the name of a function would hide it.
            Expr::Call(c) => match &c.callee {
                Callee::Address(a) => {
                    taken.here.extend(files.cx.program.functions.get(a).map(|f| f.name.clone()));
                }
                Callee::Import(name) => {
                    taken.insert(crate::model::shown(files.cx.program.pack, name));
                }
                Callee::Pointer(_) | Callee::Member { .. } | Callee::Same | Callee::Result(_) | Callee::Caught(_) | Callee::Throw { .. } | Callee::New(_) | Callee::Delete | Callee::Start | Callee::Later => {}
            },
            _ => {}
        })
    });
    for s in body.func.blocks.iter().flat_map(|b| &b.stmts) {
        if let Stmt::Assign(v, _, _) = s {
            used[*v] = true;
        }
    }
    // Names of the parameters that the code does not use.
    let mut unused = vec![String::new(); body.param_vars.len()];
    let outer = files.cx.program.image.outer().map(Place::Register);
    let has_outer = body.params.first().is_some_and(|p| Some(p.place) == outer);
    let first_result = body.params.iter().take_while(|p| !matches!(p.place, Place::Result(_))).count();
    let program = files.cx.program;
    let parts = program.described(body.addr).and_then(|f| super::received::names(&program.symbols, &program.image, f, &body.params));
    for (i, v) in body.param_vars.iter().enumerate() {
        let own = files.cx.is_own(body.addr, body.params[i].place) && files.cx.program.described(body.addr).is_none();
        let name = match body.params[i].place {
            _ if own => "this".to_string(),
            Place::Result(_) => format!("result{}", i + 2 - first_result),
            place if Some(place) == outer => "outer".to_string(),
            _ => match parts.as_ref().map(|p| &p[i]) {
                Some(name) if name.is_empty() => format!("a{}", i + 1),
                Some(name) => name.clone(),
                None => parameter_name(files, source, i - usize::from(has_outer)),
            },
        };
        let name = unique(name, &mut taken);
        match v {
            Some(v) => names[*v] = name,
            None => unused[i] = name,
        }
    }
    // Names of the source, from the symbols.
    for (v, var) in body.func.vars.iter().enumerate() {
        let (Origin::StackSlot(k) | Origin::Named(k)) = var.origin else { continue };
        if let Some(l) = body.local_at(k).filter(|_| names[v].is_empty() && used[v]) {
            names[v] = unique(l.name.clone(), &mut taken);
        }
    }
    let symbols = files.cx.program.symbols.functions.get(&body.addr);
    for (v, var) in body.func.vars.iter().enumerate().filter(|(v, _)| used[*v]) {
        let source = var.source.and_then(|s| symbols?.moving.get(s.variable as usize));
        if let Some(m) = source.filter(|_| names[v].is_empty()) {
            names[v] = unique(m.name.clone(), &mut taken);
        }
    }
    let own_names: Vec<Option<String>> =
        (0..body.objects.len()).map(|i| body.local_object(i).map(|l| unique(l.name.clone(), &mut taken))).collect();
    // Loop counters get the traditional names.
    fn counters(nodes: &[Node], out: &mut Vec<VarId>) {
        for n in nodes {
            match n {
                Node::For(_, _, Stmt::Assign(v, _, _), body, _) => {
                    if !out.contains(v) {
                        out.push(*v);
                    }
                    counters(body, out);
                }
                Node::For(_, _, _, b, _) | Node::While(_, b, _) | Node::DoWhile(b, ..) | Node::Loop(b) | Node::Repeat(_, b, _) => counters(b, out),
                Node::If(_, a, b, _) => {
                    counters(a, out);
                    counters(b, out);
                }
                Node::Switch(_, cases, _) => cases.iter().for_each(|c| counters(&c.body, out)),
                Node::Try(a, list) => {
                    counters(a, out);
                    list.iter().for_each(|c| counters(&c.body, out));
                }
                _ => {}
            }
        }
    }
    let mut loops = Vec::new();
    counters(nodes, &mut loops);
    let mut letters = ["i", "j", "k", "l", "m", "n"].iter();
    for v in loops {
        if names[v].is_empty() && matches!(typed.vars[v], CType::Int(..)) {
            if let Some(name) = letters.find(|l| !taken.has(l)) {
                taken.insert(name.to_string());
                names[v] = name.to_string();
            }
        }
    }
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut fresh = |prefix: &'static str, taken: &mut Taken| loop {
        let n = counts.entry(prefix).or_default();
        *n += 1;
        let name = format!("{prefix}{n}");
        if taken.insert(name.clone()) {
            return name;
        }
    };
    // Number variables in the order they appear.
    let mut order: Vec<VarId> = Vec::new();
    let mut seen = vec![false; names.len()];
    let mut see = |v: VarId| {
        if !std::mem::replace(&mut seen[v], true) {
            order.push(v);
        }
    };
    for b in &body.func.blocks {
        for s in &b.stmts {
            if let Stmt::Assign(v, _, _) = s {
                see(*v);
            }
            for e in s.exprs() {
                e.visit(&mut |e| {
                    if let Expr::Var(v) = e {
                        see(*v);
                    }
                });
            }
        }
        for e in b.term.exprs() {
            e.visit(&mut |e| {
                if let Expr::Var(v) = e {
                    see(*v);
                }
            });
        }
    }
    for v in order {
        if let Some(set) = places.of.get(&v).map(|p| &places.sets[p.0]).filter(|_| names[v].is_empty()) {
            // A name for all of them.
            let known = set.vars.iter().flatten().map(|v| &names[*v]).find(|n| !n.is_empty()).cloned();
            names[v] = known.unwrap_or_else(|| fresh(if set.vars.len() == 2 { "str" } else { "list" }, &mut taken));
        }
        if names[v].is_empty() {
            let prefix = match &typed.vars[v] {
                CType::Pointer(t) if **t == CType::Char => "str",
                CType::Pointer(_) => "ptr",
                CType::Function | CType::Method(_) => "func",
                CType::Float(_) => "x",
                CType::Char => "c",
                _ => "v",
            };
            names[v] = fresh(prefix, &mut taken);
        }
    }
    let mut object_names: Vec<String> = body
        .objects
        .iter()
        .zip(&typed.objects)
        .zip(own_names)
        .map(|((o, t), name)| {
            if let Some(name) = name {
                return name;
            }
            let single = o.end - o.start == i64::from(t.size(body.func.word));
            fresh(if single { "local" } else if *t == CType::Char { "buffer" } else { "array" }, &mut taken)
        })
        .collect();
    // The names of the user replace these, all at once so that two can be exchanged.
    if let Some(chosen) = files.cx.program.project.locals.get(&body.addr) {
        let mut all: Vec<&mut String> = names.iter_mut().chain(&mut object_names).chain(&mut unused).filter(|n| !n.is_empty()).collect();
        let present: BTreeSet<String> = all.iter().map(|n| n.to_string()).collect();
        let mut apply: BTreeMap<&str, &str> = BTreeMap::new();
        let refuse = |text: String| files.refused.borrow_mut().push(format!("0x{:x}: {text}", body.addr));
        for (old, new) in chosen {
            if !present.contains(old) {
                refuse(format!("{} has no variable `{old}`", source.name));
            } else {
                apply.insert(old, new);
            }
        }
        // A new name must not hide something else.
        let left: BTreeSet<&str> = taken.names().filter(|n| !apply.contains_key(n)).collect();
        let mut given: BTreeSet<&str> = BTreeSet::new();
        apply.retain(|old, new| {
            let free = !left.contains(new) && given.insert(new);
            if !free {
                refuse(format!("`{old}` cannot be called `{new}`: {} already uses this name", source.name));
            }
            free
        });
        // A name that was refused is still there, and another one may want it.
        let kept = |apply: &BTreeMap<&str, &str>, new: &str| present.contains(new) && !apply.contains_key(new);
        while let Some((&old, &new)) = apply.iter().find(|n| kept(&apply, n.1)) {
            refuse(format!("`{old}` cannot be called `{new}`: {} already uses this name", source.name));
            apply.remove(old);
        }
        for n in &mut all {
            if let Some(new) = apply.get(n.as_str()) {
                **n = new.to_string();
            }
        }
    }
    (names, object_names, unused)
}

/// Names that something already has.
struct Taken<'a> {
    /// In the whole program. There can be many, so they are shared.
    everywhere: Option<&'a HashSet<String>>,
    here: BTreeSet<String>,
}

impl Taken<'_> {
    fn has(&self, name: &str) -> bool {
        self.here.contains(name) || self.everywhere.is_some_and(|all| all.contains(name))
    }

    /// Takes a name. Returns `false` when something already has it.
    fn insert(&mut self, name: String) -> bool {
        !self.has(&name) && self.here.insert(name)
    }

    fn names(&self) -> impl Iterator<Item = &str> {
        self.everywhere.into_iter().flatten().chain(&self.here).map(String::as_str)
    }
}

/// The name itself, or with a number when something else already has it.
fn unique(name: String, taken: &mut Taken) -> String {
    let mut out = name.clone();
    let mut n = 2;
    while !taken.insert(out.clone()) {
        out = format!("{name}_{n}");
        n += 1;
    }
    out
}

fn plan_globals(cx: &Context, shared: &Shared) -> BTreeMap<u64, Global> {
    let program = cx.program;
    let image = &program.image;
    let word = image.abi.word();
    let step = u64::from(word);
    let mut wanted: BTreeMap<u64, super::types::Usage> = shared
        .globals
        .iter()
        .filter(|(a, usage)| {
            let is_text = usage.sizes.is_empty() && !usage.binary && !program.objects.contains_key(a) && string_at(image, **a).is_some();
            let external = program.objects.get(a).filter(|_| **a & IMPORTED != 0);
            let variable = external.is_some_and(|o| program.pack.library_object(&o.0).is_some() || program.symbols.variables.contains_key(*a));
            variable || relative_table(**a).is_some() || image.section_at(**a).is_some_and(|s| !s.exec) && !is_text
        })
        .map(|(a, u)| (*a, u.clone()))
        .collect();
    let mut out: BTreeMap<u64, Global> = BTreeMap::new();
    let mut names = Taken { everywhere: None, here: program.functions.values().map(|f| f.name.clone()).collect() };
    // Data can hold the address of other data, which is then needed as well.
    while let Some((addr, usage)) = wanted.pop_first() {
        if out.contains_key(&addr) {
            continue;
        }
        if let Some(table) = relative_table(addr) {
            // The table ends where other data starts, or at the first entry
            // that leads nowhere. Real addresses were all handled before.
            let own = program.objects.get(&table);
            let ends = [
                own.map(|n| table + n.1).filter(|e| *e > table),
                program.objects.range(table + 1..).next().map(|x| *x.0),
                out.range(table + 1..).next().map(|x| *x.0),
            ];
            let end = ends.into_iter().flatten().min().unwrap_or(u64::MAX);
            let entries: Vec<u64> =
                (0..((end - table) / 4).min(4096)).map_while(|i| relative_entry(image, table, i)).collect();
            let text = entries.iter().all(|v| string_at(image, *v).is_some());
            let element = if text { CType::Char.pointer() } else { CType::Void.pointer() };
            let mut name = own.map_or_else(|| format!("g_{table:x}"), |n| n.0.clone());
            if !names.insert(name.clone()) {
                name = format!("{name}_table");
                names.insert(name.clone());
            }
            let count = entries.len().max(1) as u64;
            out.insert(addr, Global { name, element, count, scalar: false, library: false });
            continue;
        }
        if let Some(v) = program.symbols.variables.get(&addr) {
            let total = program.symbols.size(&v.t);
            let library = program.pack.library_object(&v.name);
            if let (true, None) = (total > 0, library) {
                let mut found = Vec::new();
                super::records::addresses(cx, addr, &v.t, &mut found, 0);
                for v in found {
                    let inside = program.object_containing(v).unwrap_or(v);
                    let known = program.functions.contains_key(&v) || out.contains_key(&inside) || string_at(image, v).is_some();
                    if !known && image.section_at(v).is_some_and(|s| !s.exec) {
                        wanted.entry(inside).or_default().indexed = true;
                    }
                }
                let element = element_of(&v.t).clone();
                let count = total / program.symbols.size(&element).max(1);
                let name = unique(program.objects.get(&addr).map_or(&v.name, |o| &o.0).clone(), &mut names);
                out.insert(addr, Global { name, element, count, scalar: !matches!(v.t, CType::Array(..)), library: false });
                continue;
            }
        }
        let named = program.objects.get(&addr);
        let section_end = image.section_at(addr).map_or(addr + step, |s| s.addr + s.size);
        let mut size = named.map(|n| n.1).unwrap_or(0);
        if size == 0 {
            let next = [
                wanted.keys().next().copied(),
                out.range(addr + 1..).next().map(|x| *x.0),
                program.objects.range(addr + 1..).next().map(|x| *x.0),
                image.told.starts.range(addr + 1..).next().copied(),
                Some(section_end),
                program.end_of_object(addr),
                // Texts are often right after data that only a copy reads.
                shared.globals.range(addr + 1..).map(|g| *g.0).filter(|_| usage.sizes.is_empty()).find(|a| string_at(image, *a).is_some()),
            ];
            let end = next.into_iter().flatten().filter(|&n| n > addr).min().unwrap_or(addr + step);
            let single = u64::from(usage.sizes.iter().map(|s| s.0).max().unwrap_or(word));
            size = if usage.indexed { end - addr } else { single.min(end - addr) };
        }
        let mut element = match (&usage.sizes[..], &usage.element) {
            (_, Some(t)) if t.size(word) > 0 && usage.sizes.iter().all(|s| s.0 == t.size(word) && s.1 == t.is_float()) => t.clone(),
            ([(s, float)], _) => super::types::element(*s, *float),
            // The same memory moved as raw bits and used as a number.
            ([(s, _), (z, _)], _) if s == z => super::types::element(*s, true),
            ([], _) if size == step || size == 4 => int(size as u8, true),
            ([], _) => CType::Char,
            _ => int(1, false),
        };
        if element == int(1, true) {
            element = CType::Char;
        }
        let class = program.classes.table(addr).is_some() && usage.sizes.iter().all(|s| s.0 == word);
        if class {
            element = int(word, true);
        }
        // Only the address of the table is known to be used.
        if element == CType::Char && usage.sizes.is_empty() && size >= step && size % step == 0 {
            let points = |i: u64| image.read_uint(addr + i * step, step).is_some_and(|v| image.is_address(addr + i * step, v));
            // The system writes some addresses when it loads the program.
            if (0..size / step).all(points) || (0..size / step).any(|i| image.pointers.contains(&(addr + i * step))) {
                element = int(word, true);
            }
        }
        // Texts and lists are an address and a length.
        if image.told.clears && element == CType::Char && size >= step && size % step == 0 && is_internal(image, addr).is_none() {
            let values: Vec<u64> = (0..(size / step).min(4096)).filter_map(|i| image.read_uint(addr + i * step, step)).collect();
            if values.iter().enumerate().any(|(i, v)| image.is_address(addr + i as u64 * step, *v)) {
                element = int(word, true);
                for (i, v) in values.iter().enumerate() {
                    let known = program.functions.contains_key(v) || out.contains_key(v) || string_at(image, *v).is_some();
                    let inside = program.object_containing(*v).unwrap_or(*v);
                    let data = image.is_address(addr + i as u64 * step, *v) && !image.is_code(*v);
                    if !known && data && !out.contains_key(&inside) {
                        wanted.entry(inside).or_default().indexed = true;
                    }
                }
            }
        }
        // A table of addresses.
        if element.size(word) == word && !element.is_float() && size % step == 0 {
            let values: Vec<u64> = (0..(size / step).min(4096)).filter_map(|i| image.read_uint(addr + i * step, step)).collect();
            let points = |(i, v): (usize, &u64)| image.is_address(addr + i as u64 * step, *v);
            if values.iter().enumerate().any(points) && values.iter().enumerate().all(|(i, v)| *v == 0 || points((i, v))) {
                let text = values.iter().filter(|v| **v != 0).all(|v| string_at(image, *v).is_some());
                if text || !matches!(element, CType::Method(_)) {
                    element = if text { CType::Char.pointer() } else { CType::Void.pointer() };
                }
                for v in values.iter().filter(|v| **v != 0 && !text) {
                    let known = program.functions.contains_key(v) || out.contains_key(v) || string_at(image, *v).is_some();
                    let inside = program.object_containing(*v).unwrap_or(*v);
                    if !known && image.section_at(*v).is_some_and(|s| !s.exec) && !out.contains_key(&inside) {
                        wanted.entry(inside).or_default().indexed = true;
                    }
                }
            }
        }
        if size % u64::from(element.size(word).max(1)) != 0 {
            element = int(1, false);
        }
        let library = named.and_then(|n| program.pack.library_object(&n.0)).map(|l| l.1);
        let instance = cx.instances.get(&addr).and_then(|c| Some((*c, cx.objects()?)));
        if let Some((class, objects)) = instance {
            element = objects.reference(class);
        }
        let mut name = named.map_or_else(|| format!("g_{addr:x}"), |n| n.0.clone());
        if let Some((class, objects)) = instance.filter(|i| cx.instances.values().filter(|c| **c == i.0).count() == 1) {
            name = objects.classes[class].name.clone();
        }
        if !names.insert(name.clone()) {
            name = format!("{name}_{addr:x}");
            names.insert(name.clone());
        }
        let mut count = (size / u64::from(element.size(word).max(1))).max(1);
        let is_library = library.is_some();
        if let Some(t) = library {
            (element, count) = (t, 1);
        }
        out.insert(addr, Global { name, element, count, scalar: count == 1 && !class, library: is_library });
    }
    out
}

/// Whether only the library reads what is at an address. The result is where
/// that ends.
fn is_internal(image: &crate::image::Image, addr: u64) -> Option<u64> {
    image.told.internal.iter().find(|r| (r.0..r.1).contains(&addr)).map(|r| r.1)
}

/// Declaration and definition of a global, unless a library has them.
fn write_global(files: &Files, addr: u64) -> Option<(String, String)> {
    let program = files.cx.program;
    let image = &program.image;
    let comment = program.project.comments.get(&addr).map(|c| format!("// {}\n", one_line(c))).unwrap_or_default();
    let g = files.globals.get(&addr)?;
    if g.library {
        if let Some((h, _)) = program.pack.library_object(&g.name) {
            files.header(h);
        }
        return None;
    }
    let declaration =
        if g.scalar { g.element.declare(&g.name) } else { g.element.declare(&format!("{}[{}]", g.name, g.count)) };
    if program.library.variables.contains(&addr) {
        let definition = format!("{comment}extern {declaration}; // of a library");
        return Some((declaration, definition));
    }
    if let Some(end) = is_internal(image, addr) {
        let declaration = format!("char {}[]", g.name);
        return Some((declaration.clone(), format!("{comment}extern {declaration}; // 0x{addr:x}, in what describes the types, up to 0x{end:x}")));
    }
    if program.symbols.variables.contains_key(&addr) {
        let t = if g.scalar { g.element.clone() } else { CType::Array(Box::new(g.element.clone()), g.count) };
        let scalar = |_, v, t: &CType| files.constant(v, t);
        let value = super::records::value(files.cx, addr, &t, &scalar).map(|v| format!(" = {v}")).unwrap_or_default();
        let note = if files.size(&t) > super::records::VALUE_LIMIT { ", too large to show" } else { "" };
        let definition = format!("{comment}{declaration}{value}; // 0x{addr:x}{note}");
        return Some((declaration, definition));
    }
    if let Some(t) = program.classes.table(addr).filter(|t| t.slots.len() as u64 == g.count && g.element == CType::Void.pointer()) {
        let value = list(&t.slots, &|s| slot(files, s));
        return Some((declaration.clone(), format!("{comment}{declaration} = {{{value}}}; // 0x{addr:x}")));
    }
    let size = u64::from(g.element.size(image.abi.word()));
    let values: Vec<u64> = match relative_table(addr) {
        Some(table) => (0..g.count).map_while(|i| relative_entry(image, table, i)).collect(),
        None => (0..g.count.min(1 << 16)).map(|i| image.read_uint(addr + i * size, size).unwrap_or(0)).collect(),
    };
    let last = values.iter().rposition(|v| *v != 0);
    // Lists of numbers and addresses.
    let mixed = image.told.clears && g.element == int(image.abi.word(), true);
    let one = |v: &u64| {
        if mixed && image.is_address(addr, *v) {
            let place = pointer_value(files, *v, &CType::Char.pointer());
            return format!("({}){}", g.element.name(), place.trim_start_matches("(void *)"));
        }
        files.constant(*v, &g.element)
    };
    let value = match last {
        None => String::new(),
        Some(_) if g.scalar => format!(" = {}", one(&values[0])),
        Some(last) if g.element == CType::Char => {
            let text: Vec<u8> = values[..=last].iter().map(|v| *v as u8).collect();
            let fits = (last as u64) + 1 < g.count;
            match String::from_utf8(text) {
                Ok(t) if fits && t.chars().all(|c| !c.is_control() || matches!(c, '\n' | '\t' | '\r')) => {
                    format!(" = {}", quote(&t))
                }
                _ => format!(" = {{{}}}", list(&values[..=last], &one)),
            }
        }
        Some(last) => format!(" = {{{}}}", list(&values[..=last], &one)),
    };
    let place = relative_table(addr).unwrap_or(addr);
    let definition = format!("{comment}{declaration}{value}; // 0x{place:x}");
    Some((declaration, definition))
}

/// One method of the table of a class.
fn slot(files: &Files, s: &Slot) -> String {
    match s {
        Slot::Code(a) => pointer_value(files, *a, &CType::Void.pointer()),
        Slot::Import(name) => {
            files.mention_library(name);
            format!("(void *){}", crate::model::shown(files.cx.program.pack, name))
        }
        Slot::Abstract => "NULL /* abstract */".into(),
        Slot::Empty => "NULL".into(),
    }
}

fn list<T>(values: &[T], one: &dyn Fn(&T) -> String) -> String {
    let items: Vec<String> = values.iter().map(one).collect();
    if items.len() <= 16 {
        return items.join(", ");
    }
    let lines: Vec<String> = items.chunks(16).map(|c| format!("    {},", c.join(", "))).collect();
    format!("\n{}\n", lines.join("\n"))
}

fn pointer_value(files: &Files, v: u64, element: &CType) -> String {
    let program = files.cx.program;
    let v = program.behind(v).unwrap_or(v);
    if let Some(f) = program.functions.get(&v) {
        match &f.forwards {
            None => {
                files.missing.borrow_mut().insert(v);
            }
            Some(name) => files.mention_library(name),
        }
        return format!("(void *){}", f.name);
    }
    let own = files.global_at(v);
    if own.is_none() || *element == CType::Char.pointer() {
        if let Some(text) = string_at(&program.image, v) {
            return quote(&text);
        }
    }
    match own {
        Some((start, g)) => {
            if let Some((steps, _)) = files.nested(start, g, v - start) {
                let t = if matches!(element, CType::Pointer(_)) { "" } else { "(void *)" };
                return format!("{t}{steps}");
            }
            let amp = if g.scalar { "&" } else { "" };
            if start == v {
                format!("(void *){amp}{}", g.name)
            } else {
                format!("(char *){amp}{} + {}", g.name, v - start)
            }
        }
        None => format!("(void *)0x{v:x}"),
    }
}
