//! Reads the C declarations that a user writes.

use crate::ctype::{parse_type, CType};
use crate::image::{Abi, Format};
use crate::model::is_identifier;
use crate::symbols::{Field, Record, Symbols, Variable};

/// What the size of the types depends on.
#[derive(Debug, Clone, Copy)]
pub struct System {
    pub abi: Abi,
    pub format: Format,
}

impl System {
    /// Largest alignment of a number inside a structure.
    fn most_aligned(self) -> u64 {
        if self.abi == Abi::X86 && self.format == Format::Elf { 4 } else { 8 }
    }
}

/// Most dimensions of an array and stars of a pointer, and longest list.
const DEPTH: usize = 20;
const MOST: usize = 10_000;

#[derive(Debug, Clone, PartialEq)]
pub enum Declaration {
    Variable(Variable),
    Function { name: String, result: CType, params: Vec<Variable>, variadic: bool },
}

struct Reader<'a> {
    words: Vec<&'a str>,
    at: usize,
    system: System,
}

/// Names, numbers, `...` and single signs.
fn words(text: &str) -> Result<Vec<&str>, String> {
    let mut out = Vec::new();
    let mut rest = text.trim_start();
    while let Some(c) = rest.chars().next() {
        let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let length = if word(c) {
            rest.find(|c| !word(c)).unwrap_or(rest.len())
        } else if rest.starts_with("...") {
            3
        } else if "*()[]{};,:".contains(c) {
            1
        } else {
            return Err(format!("`{}` has no place in a declaration", c.escape_default()));
        };
        out.push(&rest[..length]);
        rest = rest[length..].trim_start();
    }
    Ok(out)
}

fn number(word: &str) -> Option<u64> {
    match word.strip_prefix("0x") {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => word.parse().ok(),
    }
}

const TYPE_WORDS: &[&str] = &["void", "char", "short", "int", "long", "float", "double", "signed", "unsigned"];

impl<'a> Reader<'a> {
    fn new(text: &'a str, system: System) -> Result<Reader<'a>, String> {
        Ok(Reader { words: words(text)?, at: 0, system })
    }

    fn peek(&self) -> &'a str {
        self.words.get(self.at).copied().unwrap_or("")
    }

    fn next(&mut self) -> &'a str {
        let word = self.peek();
        self.at += 1;
        word
    }

    fn take(&mut self, word: &str) -> bool {
        let found = self.peek() == word;
        self.at += usize::from(found);
        found
    }

    fn expect(&mut self, word: &str) -> Result<(), String> {
        if self.take(word) {
            return Ok(());
        }
        Err(match self.peek() {
            "" => format!("`{word}` is missing at the end"),
            other => format!("`{word}` was expected instead of `{other}`"),
        })
    }

    fn name(&mut self) -> Result<String, String> {
        let word = self.next();
        if word == "{" {
            return Err("a structure inside another one needs its own line and a name".into());
        }
        if is_identifier(word) { Ok(word.to_string()) } else { Err(format!("`{word}` cannot be a name")) }
    }

    /// The type before the name: `unsigned int`, `struct packet`, `FILE`.
    fn base(&mut self) -> Result<CType, String> {
        let mut basic: Vec<&str> = Vec::new();
        let mut other: Option<CType> = None;
        loop {
            let word = self.peek();
            match word {
                "const" | "volatile" | "static" | "extern" | "register" | "restrict" => {}
                "enum" if basic.is_empty() && other.is_none() => {
                    self.at += 1;
                    other = Some(CType::Named(format!("enum {}", self.name()?)));
                    continue;
                }
                "struct" | "union" if basic.is_empty() && other.is_none() => {
                    self.at += 1;
                    let tag = self.name()?;
                    other = Some(CType::Record(format!("{word} {tag}")));
                    continue;
                }
                w if TYPE_WORDS.contains(&w) && other.is_none() => basic.push(w),
                w if basic.is_empty() && other.is_none() && is_identifier(w) => {
                    other = Some(self.named(w));
                }
                _ => break,
            }
            self.at += 1;
        }
        if let Some(t) = other {
            return Ok(t);
        }
        let count = |w: &str| basic.iter().filter(|b| **b == w).count();
        let unsigned = count("unsigned") > 0;
        if basic.is_empty() {
            return Err(match self.peek() {
                "" => "a type is missing".into(),
                w => format!("a type was expected instead of `{w}`"),
            });
        }
        let text = match (count("char"), count("short"), count("long")) {
            _ if count("signed") > 0 && unsigned => return Err("signed and unsigned at the same time".into()),
            (1, 0, 0) if count("signed") > 0 => return Ok(CType::Int(1, true)),
            (1, 0, 0) => "char",
            (0, 1, 0) => "short",
            (0, 0, 1) if count("double") == 0 => "long",
            (0, 0, 2) if count("double") == 0 => "long long",
            (0, 0, 0) if count("void") + count("float") + count("double") == 0 => "int",
            _ => &basic.join(" "),
        };
        let text = if unsigned && !text.contains("unsigned") { format!("unsigned {text}") } else { text.to_string() };
        match parse_type(&text, self.system.abi) {
            Some(CType::Named(n)) if n != "long double" => Err(format!("`{n}` is not a type")),
            Some(t) => Ok(t),
            None => Err(format!("`{text}` is not a type")),
        }
    }

    fn named(&self, word: &str) -> CType {
        let size = match word {
            "bool" | "_Bool" => return CType::Int(1, false),
            "intptr_t" => return CType::Int(self.system.abi.word(), true),
            "uintptr_t" => return CType::Int(self.system.abi.word(), false),
            _ => word.trim_start_matches("uint").trim_start_matches("int").strip_suffix("_t"),
        };
        if let Some(size @ ("8" | "16" | "32" | "64")) = size {
            return CType::Int(size.parse::<u8>().unwrap_or(8) / 8, !word.starts_with('u'));
        }
        parse_type(word, self.system.abi).unwrap_or_else(|| CType::Named(word.to_string()))
    }

    /// What surrounds the name: `*name[4]`, `(*name)(int)`. The name can be
    /// missing in a list of parameters.
    fn variable(&mut self, base: &CType, named: bool) -> Result<Variable, String> {
        let mut t = base.clone();
        let mut stars = 0;
        while self.take("*") {
            t = t.pointer();
            stars += 1;
            if stars > DEPTH {
                return Err("this pointer has too many stars".into());
            }
            while matches!(self.peek(), "const" | "volatile" | "restrict") {
                self.at += 1;
            }
        }
        if self.take("(") {
            self.expect("*")?;
            let name = if self.peek() == ")" && !named { String::new() } else { self.name()? };
            let sizes = self.sizes()?;
            self.expect(")")?;
            self.expect("(")?;
            let mut open = 1;
            while open > 0 {
                match self.next() {
                    "(" => open += 1,
                    ")" => open -= 1,
                    "" => return Err("`)` is missing at the end".into()),
                    _ => {}
                }
            }
            return Ok(Variable { name, t: array(CType::Function, &sizes) });
        }
        let name = if is_identifier(self.peek()) || named { self.name()? } else { String::new() };
        let sizes = self.sizes()?;
        if t == CType::Void && (named || !name.is_empty()) {
            return Err(format!("`{name}` cannot be void"));
        }
        Ok(Variable { name, t: array(t, &sizes) })
    }

    fn sizes(&mut self) -> Result<Vec<u64>, String> {
        let mut out = Vec::new();
        while self.take("[") {
            let size = if self.peek() == "]" { Some(0) } else { number(self.next()) };
            out.push(size.filter(|s| *s < 1 << 40).ok_or("the size of an array must be a number")?);
            self.expect("]")?;
            if out.len() > DEPTH {
                return Err("this array has too many dimensions".into());
            }
        }
        Ok(out)
    }

    fn end(&mut self) -> Result<(), String> {
        while self.take(";") {}
        match self.peek() {
            "" => Ok(()),
            w => Err(format!("`{w}` was not expected")),
        }
    }

    fn record(&mut self, symbols: &Symbols, union: bool) -> Result<Record, String> {
        let most = self.system.most_aligned();
        let mut out = Record { union, size: 0, fields: Vec::new() };
        let mut align = 1;
        while !self.take("}") {
            let base = self.base()?;
            loop {
                let mut field = self.variable(&base, true)?;
                settle(&mut field.t, symbols, &|_| true)?;
                let size = symbols.size(&field.t);
                let open = matches!(field.t, CType::Array(_, 0)) && self.words.get(self.at..self.at + 2) == Some(&[";", "}"][..]);
                if size == 0 && !open {
                    return Err(format!("the size of `{}` is not known: {}", field.name, field.t.name()));
                }
                if self.peek() == ":" {
                    return Err("fields of a few bits are not supported".into());
                }
                if out.fields.iter().any(|f| f.name == field.name) {
                    return Err(format!("two fields are called `{}`", field.name));
                }
                if out.fields.len() > MOST {
                    return Err("this structure has too many fields".into());
                }
                let own = symbols.alignment(&field.t, most).max(1);
                align = align.max(own);
                let offset = if union { 0 } else { out.size.next_multiple_of(own) };
                out.size = out.size.max(offset + size);
                if out.size > 1 << 40 {
                    return Err("this structure is too large".into());
                }
                out.fields.push(Field { name: field.name, offset, t: field.t, bits: None });
                if !self.take(",") {
                    break;
                }
            }
            self.expect(";")?;
        }
        if out.fields.is_empty() {
            return Err("this structure is empty".into());
        }
        out.size = out.size.next_multiple_of(align);
        Ok(out)
    }
}

fn array(t: CType, sizes: &[u64]) -> CType {
    sizes.iter().rev().fold(t, |t, n| CType::Array(Box::new(t), *n))
}

/// Uses the names that the symbols give to structures, and refuses the types
/// that nothing describes.
fn settle(t: &mut CType, symbols: &Symbols, known: &dyn Fn(&str) -> bool) -> Result<(), String> {
    match t {
        CType::Pointer(t) | CType::Array(t, _) => settle(t, symbols, known),
        CType::Named(n) if symbols.records.contains_key(n) => {
            *t = CType::Record(n.clone());
            Ok(())
        }
        CType::Named(n) if symbols.lists.contains_key(n) => {
            let (size, signed) = symbols.lists[n].number;
            *t = CType::Listed(n.clone(), size, signed);
            Ok(())
        }
        CType::Named(n) | CType::Record(n) if symbols.records.contains_key(n) || known(n) => Ok(()),
        CType::Named(n) | CType::Record(n) => Err(format!("`{n}` is not a known type")),
        _ => Ok(()),
    }
}

/// Reads the declaration of a function or of a variable.
pub fn declaration(text: &str, system: System, symbols: &Symbols, known: &dyn Fn(&str) -> bool) -> Result<Declaration, String> {
    let mut r = Reader::new(text, system)?;
    let base = r.base()?;
    // A function when a parenthesis follows its name.
    let mut at = r.at;
    while matches!(r.words.get(at), Some(&("*" | "const"))) {
        at += 1;
    }
    let function = r.words.get(at).is_some_and(|w| is_identifier(w)) && r.words.get(at + 1) == Some(&"(");
    if !function {
        let mut v = r.variable(&base, true)?;
        r.end()?;
        settle(&mut v.t, symbols, known)?;
        return Ok(Declaration::Variable(v));
    }
    let mut result = base;
    while r.at < at {
        if r.next() == "*" {
            result = result.pointer();
        }
        if r.at > DEPTH * 2 {
            return Err("this pointer has too many stars".into());
        }
    }
    let name = r.name()?;
    r.expect("(")?;
    let mut params: Vec<Variable> = Vec::new();
    let mut variadic = false;
    if r.peek() == "void" && r.words.get(r.at + 1) == Some(&")") {
        r.at += 1;
    }
    while !r.take(")") {
        if !params.is_empty() || variadic {
            r.expect(",")?;
        }
        if r.take("...") {
            variadic = true;
            r.expect(")")?;
            break;
        }
        let base = r.base()?;
        let mut p = r.variable(&base, false)?;
        // An array given to a function is a pointer.
        if let CType::Array(t, _) = p.t {
            p.t = CType::Pointer(t);
        }
        settle(&mut p.t, symbols, known)?;
        if p.t == CType::Void {
            return Err("a parameter cannot be void".into());
        }
        if !p.name.is_empty() && params.iter().any(|o| o.name == p.name) {
            return Err(format!("two parameters are called `{}`", p.name));
        }
        if params.len() > 200 {
            return Err("this function has too many parameters".into());
        }
        params.push(p);
    }
    r.end()?;
    settle(&mut result, symbols, known)?;
    let whole = |t: &CType| !matches!(t, CType::Record(_) | CType::Named(_));
    if !whole(&result) || !params.iter().all(|p| whole(&p.t)) {
        return Err("structures given or returned whole are not supported; use a pointer".into());
    }
    Ok(Declaration::Function { name, result, params, variadic })
}

/// Reads `struct name { ... };`. Its own name can appear inside, in pointers.
pub fn structure(text: &str, system: System, symbols: &Symbols, known: &dyn Fn(&str) -> bool) -> Result<(String, Record), String> {
    let mut r = Reader::new(text, system)?;
    let kind = r.next();
    if !matches!(kind, "struct" | "union") {
        return Err("a structure starts with `struct` or `union`".into());
    }
    let name = format!("{kind} {}", r.name()?);
    r.expect("{")?;
    let mut record = r.record(symbols, kind == "union")?;
    r.end()?;
    for f in &mut record.fields {
        settle(&mut f.t, symbols, &|n| n == name || known(n))?;
    }
    Ok((name, record))
}

/// Name and tag at the start of a structure, without reading the rest.
pub fn tag(text: &str) -> Option<String> {
    let mut words = text.split(|c: char| c.is_whitespace() || c == '{').filter(|w| !w.is_empty());
    let kind = words.next().filter(|k| matches!(*k, "struct" | "union"))?;
    Some(format!("{kind} {}", words.next().filter(|n| is_identifier(n))?))
}
