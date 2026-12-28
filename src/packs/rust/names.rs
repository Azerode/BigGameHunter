//! Names that Rust encodes in symbols, in its two ways: `_ZN4core3fmt…17h…E`,
//! which looks like C++, and `_RNvNtC…`, which newer versions use.

use crate::model::identifier;
use crate::packs::Owner;

/// Longest name to write, and steps to read one: a short symbol can mean a huge
/// name.
const LONGEST: usize = 4000;
const STEPS: usize = 4000;
const DEEPEST: usize = 100;

/// Crates of the standard library.
pub const STANDARD: &[&str] = &["std", "core", "alloc", "proc_macro", "test", "panic_unwind", "panic_abort", "std_detect", "compiler_builtins", "unwind", "hashbrown", "__rustc"];

/// The name of a symbol as the author would write it, with its types.
pub fn decode(symbol: &str) -> Option<String> {
    // x86 on Windows adds a `_`.
    let symbol = symbol.strip_prefix('_').filter(|s| s.starts_with("_R") || s.starts_with("_ZN")).unwrap_or(symbol);
    // The optimiser adds what comes after a dot.
    if let Some(rest) = symbol.strip_prefix("_R") {
        return Reader { text: rest.split('.').next()?.as_bytes(), at: 0, steps: 0, depth: 0, bound: 0 }.symbol();
    }
    older(symbol.strip_prefix("_ZN")?)
}

/// `4core3fmt5write17h0123456789abcdefE`: the last part is always there.
fn older(mut rest: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    while !rest.starts_with('E') {
        let digits = rest.find(|c: char| !c.is_ascii_digit())?;
        let length: usize = rest[..digits].parse().ok()?;
        parts.push(rest.get(digits..digits + length)?);
        rest = &rest[digits + length..];
    }
    let hash = parts.pop()?.strip_prefix('h')?;
    if hash.len() != 16 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) || parts.is_empty() {
        return None;
    }
    let full = parts.into_iter().map(unescaped).collect::<Vec<_>>().join("::");
    // Only a damaged program has this many.
    (full.matches('<').count() <= DEEPEST).then_some(full)
}

/// Symbols cannot have the signs of the types.
fn unescaped(part: &str) -> String {
    const SIGNS: &[(&str, &str)] = &[("$LT$", "<"), ("$GT$", ">"), ("$RF$", "&"), ("$BP$", "*"), ("$LP$", "("), ("$RP$", ")"), ("$C$", ","), ("$SP$", "@"), (".$GT$", "->"), ("..", "::")];
    let part = part.strip_prefix('_').filter(|p| p.starts_with('$')).unwrap_or(part);
    let mut out = String::new();
    let mut rest = part;
    while let Some(c) = rest.chars().next() {
        if let Some((sign, real)) = SIGNS.iter().find(|s| rest.starts_with(s.0)) {
            out.push_str(real);
            rest = &rest[sign.len()..];
        } else if let Some((code, after)) = rest.strip_prefix("$u").and_then(|r| r.split_once('$')) {
            out.extend(u32::from_str_radix(code, 16).ok().and_then(char::from_u32));
            rest = after;
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

/// Reads a name of the newer kind.
struct Reader<'a> {
    text: &'a [u8],
    at: usize,
    steps: usize,
    depth: usize,
    /// Lifetimes that the types around give a name to.
    bound: u64,
}

impl Reader<'_> {
    fn symbol(mut self) -> Option<String> {
        // A number would be the version of another encoding.
        if self.peek()?.is_ascii_digit() {
            return None;
        }
        self.path(true)
    }

    fn peek(&self) -> Option<u8> {
        self.text.get(self.at).copied()
    }

    fn next(&mut self) -> Option<u8> {
        self.at += 1;
        self.text.get(self.at - 1).copied()
    }

    fn eat(&mut self, c: u8) -> bool {
        let found = self.peek() == Some(c);
        self.at += usize::from(found);
        found
    }

    /// `_` is 0, `0_` is 1, and so on with 62 digits.
    fn number(&mut self) -> Option<u64> {
        let mut value: u64 = 0;
        if self.eat(b'_') {
            return Some(0);
        }
        loop {
            let digit = match self.next()? {
                b'_' => return value.checked_add(1),
                c @ b'0'..=b'9' => c - b'0',
                c @ b'a'..=b'z' => c - b'a' + 10,
                c @ b'A'..=b'Z' => c - b'A' + 36,
                _ => return None,
            };
            value = value.checked_mul(62)?.checked_add(digit.into())?;
        }
    }

    /// Tells apart what has the same name, from 0.
    fn disambiguator(&mut self) -> Option<u64> {
        if self.eat(b's') { self.number()?.checked_add(1) } else { Some(0) }
    }

    fn name(&mut self) -> Option<String> {
        let encoded = self.eat(b'u');
        let start = self.at;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) && (self.at == start || self.text[start] != b'0') {
            self.at += 1;
        }
        let length: usize = std::str::from_utf8(self.text.get(start..self.at)?).ok()?.parse().ok()?;
        self.eat(b'_');
        let text = std::str::from_utf8(self.text.get(self.at..self.at.checked_add(length)?)?).ok()?;
        self.at += length;
        if encoded { decoded(text) } else { Some(text.to_string()) }
    }

    /// Something that the same symbol already has, before.
    fn again<T>(&mut self, read: impl FnOnce(&mut Self) -> Option<T>) -> Option<T> {
        let start = self.at - 1;
        let place = usize::try_from(self.number()?).ok().filter(|p| *p < start)?;
        let back = std::mem::replace(&mut self.at, place);
        let out = read(self);
        self.at = back;
        out
    }

    /// Reads a part, unless there are too many.
    fn part(&mut self, read: impl FnOnce(&mut Self) -> Option<String>) -> Option<String> {
        self.steps += 1;
        if self.steps > STEPS || self.depth > DEEPEST {
            return None;
        }
        self.depth += 1;
        let out = read(self).filter(|t| t.len() <= LONGEST);
        self.depth -= 1;
        out
    }

    /// Parts until `E`.
    fn list(&mut self, read: impl Fn(&mut Self) -> Option<String>) -> Option<Vec<String>> {
        let mut out = Vec::new();
        while !self.eat(b'E') {
            out.push(self.part(&read)?);
        }
        Some(out)
    }

    /// `value` when the path is not inside a type: its types come after `::`.
    fn path(&mut self, value: bool) -> Option<String> {
        self.part(|r| match r.next()? {
            b'C' => {
                r.disambiguator()?;
                r.name()
            }
            b'M' => {
                r.disambiguator()?;
                r.path(false)?;
                Some(format!("<{}>", r.kind()?))
            }
            b'X' => {
                r.disambiguator()?;
                r.path(false)?;
                Some(format!("<{} as {}>", r.kind()?, r.path(false)?))
            }
            b'Y' => Some(format!("<{} as {}>", r.kind()?, r.path(false)?)),
            b'N' => {
                let space = r.next()?;
                let parent = r.path(value)?;
                let number = r.disambiguator()?;
                let name = r.name()?;
                let special = match space {
                    b'C' => "closure",
                    b'S' => "shim",
                    b'A'..=b'Z' => "part",
                    _ if name.is_empty() => return Some(parent),
                    _ => return Some(format!("{parent}::{name}")),
                };
                let colon = if name.is_empty() { "" } else { ":" };
                Some(format!("{parent}::{{{special}{colon}{name}#{number}}}"))
            }
            b'I' => {
                let path = r.path(value)?;
                let types = r.list(Self::argument)?.join(", ");
                Some(format!("{path}{}<{types}>", if value { "::" } else { "" }))
            }
            b'B' => r.again(|r| r.path(value)),
            _ => None,
        })
    }

    fn argument(&mut self) -> Option<String> {
        if self.eat(b'L') {
            return self.lifetime();
        }
        if self.eat(b'K') { self.constant() } else { self.kind() }
    }

    fn lifetime(&mut self) -> Option<String> {
        let n = self.number()?;
        if n == 0 {
            return Some("'_".into());
        }
        let position = self.bound.checked_sub(n)?;
        Some(u8::try_from(position).ok().filter(|p| *p < 26).map_or(format!("'_{position}"), |p| format!("'{}", char::from(b'a' + p))))
    }

    /// Lifetimes that a type names for itself: `for<'a>`.
    fn binder<T>(&mut self, read: impl FnOnce(&mut Self) -> Option<T>) -> Option<T> {
        let count = if self.eat(b'G') { self.number()?.checked_add(1)? } else { 0 };
        self.bound = self.bound.checked_add(count)?;
        let out = read(self);
        self.bound -= count;
        out
    }

    /// A type.
    fn kind(&mut self) -> Option<String> {
        self.part(|r| {
            let tag = r.next()?;
            if let Some(name) = basic(tag) {
                return Some(name.to_string());
            }
            match tag {
                b'A' => Some(format!("[{}; {}]", r.kind()?, r.constant()?)),
                b'S' => Some(format!("[{}]", r.kind()?)),
                b'T' => {
                    let all = r.list(Self::kind)?;
                    Some(format!("({}{})", all.join(", "), if all.len() == 1 { "," } else { "" }))
                }
                b'R' | b'Q' => {
                    // The names of the lifetimes say nothing to the reader.
                    if r.eat(b'L') {
                        r.number()?;
                    }
                    Some(format!("&{}{}", if tag == b'Q' { "mut " } else { "" }, r.kind()?))
                }
                b'P' => Some(format!("*const {}", r.kind()?)),
                b'O' => Some(format!("*mut {}", r.kind()?)),
                b'F' => r.binder(Self::function),
                b'D' => {
                    let traits = r.binder(|r| r.list(Self::object))?;
                    if !r.eat(b'L') {
                        return None;
                    }
                    r.number()?;
                    Some(format!("dyn {}", traits.join(" + ")))
                }
                b'B' => r.again(Self::kind),
                _ => {
                    r.at -= 1;
                    r.path(false)
                }
            }
        })
    }

    fn function(&mut self) -> Option<String> {
        let mut start = String::new();
        if self.eat(b'U') {
            start.push_str("unsafe ");
        }
        if self.eat(b'K') {
            let abi = if self.eat(b'C') { "C".to_string() } else { self.name()?.replace('_', "-") };
            start += &format!("extern \"{abi}\" ");
        }
        let params = self.list(Self::kind)?.join(", ");
        let result = self.kind()?;
        let result = if result == "()" { String::new() } else { format!(" -> {result}") };
        Some(format!("{start}fn({params}){result}"))
    }

    /// A trait, with the types that belong to it: `Iterator<Item = u8>`.
    fn object(&mut self) -> Option<String> {
        let mut name = self.path(false)?;
        while self.eat(b'p') {
            let own = format!("{} = {}", self.name()?, self.kind()?);
            name = match name.strip_suffix('>') {
                Some(before) => format!("{before}, {own}>"),
                None => format!("{name}<{own}>"),
            };
        }
        Some(name)
    }

    fn constant(&mut self) -> Option<String> {
        self.part(|r| match r.next()? {
            b'p' => Some("_".into()),
            b'B' => r.again(Self::constant),
            b'b' => Some(if r.digits()? == "0" { "false" } else { "true" }.into()),
            b'c' => {
                let code = u32::from_str_radix(&r.digits()?, 16).ok()?;
                Some(format!("{:?}", char::from_u32(code)?))
            }
            b'e' => {
                let digits = r.digits()?;
                let byte = |i: usize| u8::from_str_radix(digits.get(i..i + 2)?, 16).ok();
                let bytes: Option<Vec<u8>> = (0..digits.len()).step_by(2).map(byte).collect();
                Some(format!("{:?}", String::from_utf8(bytes?).ok()?))
            }
            tag @ (b'R' | b'Q') => Some(format!("&{}{}", if tag == b'Q' { "mut " } else { "" }, r.constant()?)),
            b'A' => Some(format!("[{}]", r.list(Self::constant)?.join(", "))),
            b'T' => Some(format!("({})", r.list(Self::constant)?.join(", "))),
            b'V' => {
                let name = r.path(true)?;
                match r.next()? {
                    b'U' => Some(name),
                    b'T' => Some(format!("{name}({})", r.list(Self::constant)?.join(", "))),
                    b'S' => Some(format!("{name} {{ {} }}", r.list(Self::field)?.join(", "))),
                    _ => None,
                }
            }
            tag if basic(tag).is_some() => {
                let sign = if r.eat(b'n') { "-" } else { "" };
                let digits = r.digits()?;
                Some(u64::from_str_radix(&digits, 16).map_or(format!("{sign}0x{digits}"), |v| format!("{sign}{v}")))
            }
            _ => None,
        })
    }

    fn field(&mut self) -> Option<String> {
        self.disambiguator()?;
        Some(format!("{}: {}", self.name()?, self.constant()?))
    }

    /// Digits of base 16, until `_`.
    fn digits(&mut self) -> Option<String> {
        let start = self.at;
        while self.next()? != b'_' {}
        let digits = std::str::from_utf8(&self.text[start..self.at - 1]).ok()?;
        let digits = if digits.is_empty() { "0" } else { digits };
        digits.bytes().all(|b| b.is_ascii_hexdigit()).then(|| digits.to_string())
    }
}

fn basic(tag: u8) -> Option<&'static str> {
    Some(match tag {
        b'a' => "i8",
        b'b' => "bool",
        b'c' => "char",
        b'd' => "f64",
        b'e' => "str",
        b'f' => "f32",
        b'h' => "u8",
        b'i' => "isize",
        b'j' => "usize",
        b'l' => "i32",
        b'm' => "u32",
        b'n' => "i128",
        b'o' => "u128",
        b'p' => "_",
        b's' => "i16",
        b't' => "u16",
        b'u' => "()",
        b'v' => "...",
        b'x' => "i64",
        b'y' => "u64",
        b'z' => "!",
        _ => return None,
    })
}

/// Names with other letters than those of English, in the form of the names of
/// sites (RFC 3492) with `_` for `-`.
fn decoded(text: &str) -> Option<String> {
    let (plain, rest) = text.rsplit_once('_').unwrap_or(("", text));
    let mut out: Vec<char> = plain.chars().collect();
    let (mut code, mut at, mut bias, mut first) = (128_usize, 0_usize, 72_usize, true);
    let mut letters = rest.bytes().peekable();
    while letters.peek().is_some() {
        let (before, mut weight) = (at, 1_usize);
        for k in (36..).step_by(36) {
            let digit = match letters.next()? {
                c @ b'a'..=b'z' => c - b'a',
                c @ b'0'..=b'9' => c - b'0' + 26,
                _ => return None,
            };
            let digit = usize::from(digit);
            at = at.checked_add(digit.checked_mul(weight)?)?;
            let limit = k.max(bias + 1).min(bias + 26) - bias;
            if digit < limit {
                break;
            }
            weight = weight.checked_mul(36 - limit)?;
        }
        let count = out.len() + 1;
        let mut delta = (at - before) / if first { 700 } else { 2 };
        delta += delta / count;
        let mut k = 0;
        while delta > 455 {
            delta /= 35;
            k += 36;
        }
        bias = k + 36 * delta / (delta + 38);
        first = false;
        code = code.checked_add(at / count)?;
        at %= count;
        out.insert(at, u32::try_from(code).ok().and_then(char::from_u32)?);
        at += 1;
    }
    Some(out.into_iter().collect())
}

/// Where the bracket at the start of a text closes. The arrow of a function type
/// has no bracket.
fn closing(text: &str) -> Option<usize> {
    let mut depth = 0;
    let mut before = b' ';
    for (i, b) in text.bytes().enumerate() {
        match b {
            b'<' | b'(' | b'[' | b'{' => depth += 1,
            b'>' if before == b'-' => {}
            b'>' | b')' | b']' | b'}' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return Some(i);
        }
        before = b;
    }
    None
}

/// Cuts a text at each mark that no bracket contains.
fn cut<'a>(text: &'a str, mark: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let (mut start, mut at) = (0, 0);
    while at < text.len() {
        if text[at..].starts_with(mark) {
            out.push(&text[start..at]);
            at += mark.len();
            start = at;
        } else if matches!(text.as_bytes()[at], b'<' | b'(' | b'[' | b'{') {
            at += closing(&text[at..]).unwrap_or(0) + 1;
        } else {
            at += text[at..].chars().next().map_or(1, char::len_utf8);
        }
    }
    out.push(&text[start..]);
    out
}

/// The parts of a path, without the types that it is for.
pub fn parts(full: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (n, part) in cut(full, "::").into_iter().enumerate() {
        if n == 0 && part.starts_with('<') {
            let inside = &part[1..closing(part).unwrap_or(part.len())];
            out.extend(parts_of_type(cut(inside, " as ")[0]));
        } else if let Some(special) = part.strip_prefix('{') {
            // `{closure#0}`, `{{closure}}`, `{shim:vtable#0}`.
            let words = special.trim_matches(['{', '}']);
            let (name, number) = words.split_once('#').map_or((words, None), |w| (w.0, w.1.parse::<u32>().ok()));
            out.push(format!("{}{}", name.replace(':', "_"), number.map_or(String::new(), |n| (n + 1).to_string())));
        } else {
            let name = part.split('<').next().unwrap_or_default();
            out.extend((!name.is_empty()).then(|| name.to_string()));
        }
    }
    out
}

/// The path of a type, or a word for those that have none.
fn parts_of_type(t: &str) -> Vec<String> {
    let mut t = t.trim();
    while let Some(inside) = ["&", "mut ", "*const ", "*mut ", "dyn "].iter().find_map(|sign| t.strip_prefix(sign)) {
        t = inside;
    }
    match t.as_bytes().first() {
        Some(b'[') => vec![if cut(&t[1..t.len().saturating_sub(1).max(1)], ";").len() > 1 { "array" } else { "slice" }.into()],
        Some(b'(') => vec![if t == "()" { "unit" } else { "tuple" }.into()],
        _ if t.starts_with("fn(") || t.contains(" fn(") => vec!["fn".into()],
        _ => parts(cut(t, " + ")[0]),
    }
}

/// The trait of a method, such as `shop_Shape` for
/// `<shop::Square as shop::Shape>::area` and for `shop::Shape::name`, which a trait
/// gives to all its types.
pub fn trait_name(full: &str) -> Option<String> {
    let path = match trait_of(full) {
        Some((of, _)) => parts_of_type(of),
        None if full.starts_with('<') || full.contains('{') || dropped(full).is_some() => return None,
        None => {
            let mut path = parts(full);
            path.pop();
            path
        }
    };
    let is_type = path.last()?.starts_with(|c: char| c.is_ascii_uppercase());
    // The last two parts are enough to know a trait.
    is_type.then(|| identifier(&path[path.len().saturating_sub(2)..].join("_")))
}

/// The type of a method of a trait, such as `shop_Square`.
pub fn own_type(full: &str) -> Option<String> {
    trait_of(full)?;
    let own = cut(&full[1..closing(full)?], " as ")[0];
    (!is_any(own)).then(|| identifier(&parts_of_type(own).join("_")))
}

/// The type that has a method, or the trait for a method that it gives to all
/// its types: `shop::Square` for `<shop::Square as shop::Shape>::area`.
pub fn owner(full: &str) -> Option<Owner> {
    let is_type = |p: &str| p.starts_with(|c: char| c.is_ascii_uppercase());
    let path = if full.starts_with('<') {
        let path = parts_of_type(cut(&full[1..closing(full)?], " as ")[0]);
        path.last().filter(|p| is_type(p))?;
        path
    } else {
        // What is inside a method is at the same place.
        let mut path = parts(full);
        let of = path.iter().position(|p| is_type(p)).filter(|i| i + 1 < path.len())?;
        path.truncate(of + 1);
        path
    };
    // A type alone is a letter that stands for any other.
    (path.len() > 1).then(|| Owner { name: path.join("::"), short: identifier(&path.join("_")), sure: true })
}

/// The type of what a function gives back.
pub fn dropped_type(full: &str) -> Option<String> {
    Some(identifier(&title(dropped(full)?)))
}

/// The trait of a method as the author wrote it, and the name of the method.
pub fn trait_of(full: &str) -> Option<(&str, &str)> {
    let end = closing(full).filter(|_| full.starts_with('<'))?;
    let [_, of] = cut(&full[1..end], " as ")[..] else { return None };
    Some((of, full[end + 1..].strip_prefix("::")?))
}

/// The crate of a function.
pub fn krate(full: &str) -> Option<String> {
    parts(full).into_iter().next()
}

/// What gives back the memory and the other things that a value holds.
fn dropped(full: &str) -> Option<&str> {
    let types = ["core::ptr::drop_glue::<", "core::ptr::drop_in_place::<", "core::ptr::drop_in_place<"].iter().find_map(|p| full.strip_prefix(p))?;
    types.strip_suffix('>')
}

/// A short name for a type, with the types inside: `Vec_Item`.
fn title(t: &str) -> String {
    let own = parts_of_type(t).pop().unwrap_or_default();
    let plain = !t.starts_with(['[', '(']) && !t.contains("fn(");
    let inside = plain.then(|| t.split_once('<')).flatten().and_then(|(_, types)| types.strip_suffix('>'));
    let types = inside.map_or(Vec::new(), |types| cut(types, ", "));
    std::iter::once(own).chain(types.into_iter().filter(|t| !t.starts_with('\'')).map(title)).collect::<Vec<_>>().join("_")
}

/// Whether a function is not the author's: the standard library, and what the
/// compiler makes from it for the types of the author.
pub fn is_included(full: &str) -> bool {
    if dropped(full).is_some() {
        return true;
    }
    let shim = parts(full).last().is_some_and(|p| p.starts_with("shim"));
    // The methods that the author gives to a type of the library are the author's.
    let own = |t: &str| krate(t).is_some_and(|c| !STANDARD.contains(&c.as_str()) && basic_name(&c).is_none() && !is_any(&c));
    let theirs = full.starts_with('<') && closing(full).is_some_and(|end| cut(&full[1..end], " as ").get(1).is_some_and(|t| own(t)));
    shim || !own(full) && !theirs
}

/// Whether a type is one that the function does not know, such as `T` in the
/// older names.
fn is_any(name: &str) -> bool {
    name.len() <= 2 && name.starts_with(|c: char| c.is_ascii_uppercase())
}

/// Types that belong to no crate.
fn basic_name(name: &str) -> Option<()> {
    let special = ["array", "slice", "unit", "tuple", "fn"].contains(&name);
    (special || (b'a'..=b'z').filter_map(basic).any(|b| b == name)).then_some(())
}

/// Longest name for C, which can have the types of a function that gives back
/// memory.
const LONGEST_SHORT: usize = 70;

/// A name for C, and the name as the author wrote it.
pub fn readable(symbol: &str) -> Option<(String, String)> {
    let full = decode(symbol)?;
    // The functions that give memory have a crate of their own.
    let plain = full.strip_prefix("__rustc::").unwrap_or(&full).trim_start_matches("__");
    let mut short = match dropped(&full) {
        Some(t) => identifier(&format!("drop_{}", title(t))),
        None => identifier(&parts(plain).join("_")),
    };
    if short.len() > LONGEST_SHORT {
        short.truncate((0..=LONGEST_SHORT).rev().find(|i| short.is_char_boundary(*i)).unwrap_or(0));
    }
    Some((short, full))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn both(symbol: &str) -> (String, String) {
        readable(symbol).unwrap_or_else(|| panic!("cannot read {symbol}"))
    }

    #[test]
    fn methods_belong_to_their_type() {
        let of = |n: &str| owner(n).map(|o| o.name);
        for name in ["<shop::Square as shop::Shape>::area", "shop::Square::new", "<shop::Square>::new", "<&shop::Square as core::fmt::Debug>::fmt", "shop::Square::new::{closure#0}", "<shop::Square<u32>>::new"] {
            assert_eq!(of(name).as_deref(), Some("shop::Square"), "{name}");
        }
        for name in ["shop::main", "shop::store::find", "<T as shop::Shape>::area", "core::ptr::drop_glue::<shop::Item>", "<[u8] as shop::Shape>::area"] {
            assert_eq!(of(name), None, "{name}");
        }
    }

    #[test]
    fn older_names() {
        assert_eq!(both("_ZN4shop5store4find17h0123456789abcdefE").1, "shop::store::find");
        let (short, full) = both("_ZN44_$LT$shop..Square$u20$as$u20$shop..Shape$GT$4area17h0123456789abcdefE");
        assert_eq!((short.as_str(), full.as_str()), ("shop_Square_area", "<shop::Square as shop::Shape>::area"));
        let (short, _) = both("_ZN4shop4main28_$u7b$$u7b$closure$u7d$$u7d$17h0123456789abcdefE");
        assert_eq!(short, "shop_main_closure");
        // Names of C++.
        assert_eq!(decode("_ZNSt6vectorIiE4pushEv"), None);
        assert_eq!(decode("_ZN4shop5storeE"), None);
    }

    #[test]
    fn newer_names() {
        assert_eq!(both("_RNvNtCs1qV0NazSqIj_4shop5store4find"), ("shop_store_find".into(), "shop::store::find".into()));
        let (short, full) = both("_RNvXs_Cs1qV0NazSqIj_4shopNtB4_6SquareNtB4_5Shape4area");
        assert_eq!((short.as_str(), full.as_str()), ("shop_Square_area", "<shop::Square as shop::Shape>::area"));
        let (short, full) = both("_RINvNtCscI6d9CVNmLh_4core3ptr9drop_glueINtNtCs40k4W9msRzi_5alloc3vec3VecNtCs1qV0NazSqIj_4shop4ItemEEB1c_");
        assert_eq!((short.as_str(), full.as_str()), ("drop_Vec_Item", "core::ptr::drop_glue::<alloc::vec::Vec<shop::Item>>"));
        assert_eq!(both("_RNCNvC4shop4main0").0, "shop_main_closure1");
        assert_eq!(both("_RINvC4shop4callFUKCmEuE").1, "shop::call::<unsafe extern \"C\" fn(u32)>");
        assert_eq!(both("_RINvC4shop4callAhj4_E").1, "shop::call::<[u8; 4]>");
        assert_eq!(both("_RNvC4shopu8gdel_5qa").1, "shop::gödel");
    }

    #[test]
    fn whose_function_it_is() {
        for own in ["shop::main", "<shop::Item as core::fmt::Debug>::fmt", "<u32 as shop::Shape>::area", "regex::Regex::new", "<T as shop::Shape>::area"] {
            assert!(!is_included(own), "{own}");
        }
        for library in ["core::fmt::write", "<alloc::vec::Vec<shop::Item> as core::ops::drop::Drop>::drop", "<&str as core::fmt::Debug>::fmt", "core::ptr::drop_glue::<shop::Item>", "<&T as core::fmt::Debug>::fmt"] {
            assert!(is_included(library), "{library}");
        }
    }

    #[test]
    fn traits_and_their_types() {
        let method = "<shop::Square as shop::Shape>::area";
        assert_eq!(trait_of(method), Some(("shop::Shape", "area")));
        assert_eq!(trait_name(method).as_deref(), Some("shop_Shape"));
        assert_eq!(own_type(method).as_deref(), Some("shop_Square"));
        assert_eq!(dropped_type("core::ptr::drop_glue::<shop::Square>").as_deref(), Some("Square"));
        assert_eq!(trait_name("shop::store::find"), None);
        assert_eq!(dropped_type("shop::store::find"), None);
    }

    /// Symbols of damaged programs.
    #[test]
    fn wrong_names_are_refused() {
        let symbol = "_RINvNtCscI6d9CVNmLh_4core3ptr9drop_glueINtNtCs40k4W9msRzi_5alloc3vec3VecNtCs1qV0NazSqIj_4shop4ItemEEB1c_";
        for end in 2..symbol.len() {
            decode(&symbol[..end]);
            for c in ["B", "I", "T", "9", "E", "s", "_", "u", "D", "F", "K"] {
                readable(&format!("{}{c}{}", &symbol[..end], &symbol[end + 1..]));
            }
        }
        assert_eq!(decode("_RB_"), None);
        assert_eq!(decode(&format!("_R{}", "NvMC1a".repeat(300))), None);
        for t in ["<", "<a as", "<>::", "a::<", "&", "[", "(", "{", "::", "é::<é>"] {
            let _ = (parts(t), title(t), is_included(t));
        }
    }
}
