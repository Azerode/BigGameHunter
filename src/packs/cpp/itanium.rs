//! Names as GCC and Clang encode them: `_ZNK6Circle4areaEv` is
//! `Circle::area() const`. The format is the one of the Itanium C++ ABI.

use super::names::{operator_word, Decoded, Node, Role};

/// A name can repeat its own parts, and become very long.
const LONGEST: usize = 20_000;
const DEEPEST: usize = 120;

struct Parser<'a> {
    text: &'a [u8],
    at: usize,
    /// Parts that the rest of the name can repeat by number.
    known: Vec<Node>,
    /// What the templates of the name receive.
    given: Vec<Node>,
    /// Whether the name of the function itself is being read, and not a type.
    naming: bool,
    /// The parameters of a lambda can have any type.
    in_lambda: bool,
    /// Which type of a pack is being written, and how many it has.
    chosen: Option<usize>,
    count: Option<usize>,
    depth: usize,
    /// All that was written, to stop before the memory is full.
    written: usize,
    /// The type of the result of the last function.
    result: Option<String>,
}

/// Decodes a name.
pub fn decode(name: &str) -> Option<Decoded> {
    let start = name.find("_Z").filter(|n| *n <= 1 && name[..*n].bytes().all(|b| b == b'_'))?;
    let (main, suffix) = match name[start..].find('.') {
        Some(dot) => name[start..].split_at(dot),
        None => (&name[start..], ""),
    };
    let main = main.split('@').next()?;
    let mut p = Parser::new(&main.as_bytes()[2..]);
    let (node, params) = p.encoding()?;
    if p.at != p.text.len() {
        return None;
    }
    let mut full = node.text();
    if !suffix.is_empty() {
        full.push_str(&format!(" ({suffix})"));
    }
    Some(Decoded { full, path: node.path, params, role: node.role, result: p.result, ..Decoded::default() })
}

/// Decodes the name of a type, as the description of a class has it.
pub fn decode_type(name: &str) -> Option<Decoded> {
    let mut p = Parser::new(name.trim_start_matches('*').as_bytes());
    let node = p.ty()?;
    (p.at == p.text.len()).then(|| Decoded { full: node.text(), path: node.path, ..Decoded::default() })
}

fn builtin(letter: u8) -> Option<&'static str> {
    Some(match letter {
        b'v' => "void",
        b'w' => "wchar_t",
        b'b' => "bool",
        b'c' => "char",
        b'a' => "signed char",
        b'h' => "unsigned char",
        b's' => "short",
        b't' => "unsigned short",
        b'i' => "int",
        b'j' => "unsigned int",
        b'l' => "long",
        b'm' => "unsigned long",
        b'x' => "long long",
        b'y' => "unsigned long long",
        b'n' => "__int128",
        b'o' => "unsigned __int128",
        b'f' => "float",
        b'd' => "double",
        b'e' => "long double",
        b'g' => "__float128",
        b'z' => "...",
        _ => return None,
    })
}

const OPERATORS: &[(&[u8; 2], &str)] = &[
    (b"nw", "new"), (b"na", "new[]"), (b"dl", "delete"), (b"da", "delete[]"), (b"aw", "co_await"), (b"ps", "+"), (b"ng", "-"), (b"ad", "&"), (b"de", "*"),
    (b"co", "~"), (b"pl", "+"), (b"mi", "-"), (b"ml", "*"), (b"dv", "/"), (b"rm", "%"), (b"an", "&"), (b"or", "|"), (b"eo", "^"), (b"aS", "="),
    (b"pL", "+="), (b"mI", "-="), (b"mL", "*="), (b"dV", "/="), (b"rM", "%="), (b"aN", "&="), (b"oR", "|="), (b"eO", "^="), (b"ls", "<<"), (b"rs", ">>"),
    (b"lS", "<<="), (b"rS", ">>="), (b"eq", "=="), (b"ne", "!="), (b"lt", "<"), (b"gt", ">"), (b"le", "<="), (b"ge", ">="), (b"ss", "<=>"), (b"nt", "!"),
    (b"aa", "&&"), (b"oo", "||"), (b"pp", "++"), (b"mm", "--"), (b"cm", ","), (b"pm", "->*"), (b"pt", "->"), (b"cl", "()"), (b"ix", "[]"), (b"qu", "?"),
];

impl<'a> Parser<'a> {
    fn new(text: &'a [u8]) -> Parser<'a> {
        Parser { text, at: 0, known: Vec::new(), given: Vec::new(), naming: false, in_lambda: false, chosen: None, count: None, depth: 0, written: 0, result: None }
    }

    fn peek(&self) -> u8 {
        self.text.get(self.at).copied().unwrap_or(0)
    }

    fn after(&self, count: usize) -> u8 {
        self.text.get(self.at + count).copied().unwrap_or(0)
    }

    fn eat(&mut self, start: &str) -> bool {
        let found = self.text[self.at.min(self.text.len())..].starts_with(start.as_bytes());
        if found {
            self.at += start.len();
        }
        found
    }

    fn expect(&mut self, start: &str) -> Option<()> {
        self.eat(start).then_some(())
    }

    fn number(&mut self) -> Option<usize> {
        let start = self.at;
        while self.peek().is_ascii_digit() {
            self.at += 1;
        }
        std::str::from_utf8(&self.text[start..self.at]).ok()?.parse().ok()
    }

    /// A number between two marks: `_` is 0, `0_` is 1.
    fn sequence(&mut self, base: u32) -> Option<usize> {
        let mut out: Option<usize> = None;
        loop {
            let c = char::from(self.peek());
            self.at += 1;
            match c {
                '_' => return Some(out.map_or(0, |n| n + 1)),
                c if c.is_digit(base) && !c.is_ascii_lowercase() => out = Some(out.unwrap_or(0).checked_mul(base as usize)?.checked_add(c.to_digit(base)? as usize)?).filter(|n| *n < 1 << 32),
                _ => return None,
            }
        }
    }

    /// Runs a part that can contain itself.
    fn deeper<T>(&mut self, part: impl FnOnce(&mut Self) -> Option<T>) -> Option<T> {
        self.depth += 1;
        let out = if self.depth > DEEPEST { None } else { part(self) };
        self.depth -= 1;
        out
    }

    /// Keeps a part that can be repeated.
    fn keep(&mut self, node: Node) -> Option<Node> {
        self.written += node.left.len() + node.right.len() + node.pack.iter().flatten().map(|n| n.left.len() + n.right.len()).sum::<usize>();
        if self.written > LONGEST {
            return None;
        }
        self.known.push(node.clone());
        Some(node)
    }

    /// A function with its parameters, or something else that has a name.
    fn encoding(&mut self) -> Option<(Node, Option<Vec<String>>)> {
        self.deeper(Self::encoding_here)
    }

    fn encoding_here(&mut self) -> Option<(Node, Option<Vec<String>>)> {
        if matches!(self.peek(), b'T' | b'G') {
            return Some((self.special()?, None));
        }
        let mut qualifiers = String::new();
        let outer = std::mem::replace(&mut self.naming, true);
        let name = self.name(&mut qualifiers);
        self.naming = outer;
        let mut name = name?;
        if matches!(self.peek(), 0 | b'E' | b'.') {
            return Some((name, None));
        }
        let mut result = Node::default();
        let mut told = None;
        if name.is_template && !matches!(name.role, Role::Constructor | Role::Destructor | Role::Conversion) {
            result = self.ty()?;
            told = Some(result.text());
            result.left.push(' ');
        }
        let params = self.params()?;
        // Names inside this one were read before.
        self.result = told;
        name.left = format!("{}{}({}){qualifiers}{}", result.left, name.left, params.join(", "), result.right);
        Some((name, Some(params)))
    }

    /// The types until the end of a function.
    fn params(&mut self) -> Option<Vec<String>> {
        let mut out = Vec::new();
        while !matches!(self.peek(), 0 | b'E' | b'.' | b'Q') && !(matches!(self.peek(), b'R' | b'O') && self.after(1) == b'E') {
            let t = self.ty()?;
            match t.pack {
                Some(all) => out.extend(all.iter().map(Node::text)),
                None => out.push(t.text()),
            }
        }
        if out == ["void"] {
            out.clear();
        }
        Some(out)
    }

    fn special(&mut self) -> Option<Node> {
        for (code, words, role) in [("TV", "vtable for ", Role::Table), ("TT", "VTT for ", Role::Other), ("TI", "typeinfo for ", Role::Description), ("TS", "typeinfo name for ", Role::Other)] {
            if self.eat(code) {
                let t = self.ty()?;
                return Some(Node { left: format!("{words}{}", t.text()), path: t.path, role, ..Node::default() });
            }
        }
        for (code, words) in [("GV", "guard variable for "), ("GR", "reference temporary for "), ("TW", "thread-local wrapper routine for "), ("TH", "thread-local initialization routine for ")] {
            if self.eat(code) {
                let mut unused = String::new();
                let name = self.name(&mut unused)?;
                if code == "GR" && self.peek() != 0 {
                    self.sequence(36)?;
                }
                return Some(Node { left: format!("{words}{}", name.text()), path: name.path, ..Node::default() });
            }
        }
        if self.eat("TC") {
            let derived = self.ty()?;
            self.number()?;
            self.expect("_")?;
            let base = self.ty()?;
            return Some(Node { left: format!("construction vtable for {}-in-{}", base.text(), derived.text()), path: derived.path, ..Node::default() });
        }
        self.expect("T")?;
        let words = match self.peek() {
            b'h' => "non-virtual thunk to ",
            b'v' => "virtual thunk to ",
            b'c' => "covariant return thunk to ",
            _ => return None,
        };
        let moves = if self.eat("c") { 2 } else { 1 };
        for _ in 0..moves {
            let is_virtual = self.peek() == b'v';
            self.at += 1;
            for _ in 0..if is_virtual { 2 } else { 1 } {
                self.eat("n");
                self.number()?;
                self.expect("_")?;
            }
        }
        let (target, _) = self.encoding()?;
        Some(Node { left: format!("{words}{}", target.text()), path: target.path, role: Role::Thunk, ..Node::default() })
    }

    fn name(&mut self, qualifiers: &mut String) -> Option<Node> {
        match self.peek() {
            b'N' => self.nested(qualifiers),
            b'Z' => self.local(qualifiers),
            b'S' if self.after(1) != b't' => {
                let base = self.repeated()?;
                if self.peek() == b'I' { self.with_arguments(base) } else { Some(base) }
            }
            _ => {
                let scope = self.eat("St").then(|| Node { left: "std".into(), path: vec!["std".into()], ..Node::default() });
                let base = self.unqualified(scope)?;
                if self.peek() != b'I' {
                    return Some(base);
                }
                let base = self.keep(base)?;
                self.with_arguments(base)
            }
        }
    }

    fn nested(&mut self, qualifiers: &mut String) -> Option<Node> {
        self.expect("N")?;
        *qualifiers = self.qualifiers();
        if self.eat("R") {
            qualifiers.push_str(" &");
        } else if self.eat("O") {
            qualifiers.push_str(" &&");
        }
        let mut whole: Option<Node> = None;
        while !self.eat("E") {
            let next = match (self.peek(), whole.take()) {
                (b'S', None) if self.after(1) != b't' => {
                    whole = Some(self.repeated()?);
                    continue;
                }
                (b'S', None) => {
                    self.at += 2;
                    whole = Some(Node { left: "std".into(), path: vec!["std".into()], ..Node::default() });
                    continue;
                }
                (b'T', None) => self.template_parameter()?,
                (b'D', None) if matches!(self.after(1), b't' | b'T') => self.ty_here()?,
                (b'I', Some(base)) => self.with_arguments(base)?,
                (b'M', base @ Some(_)) => {
                    self.at += 1;
                    whole = base;
                    continue;
                }
                (0, _) => return None,
                (_, scope) => self.unqualified(scope)?,
            };
            // The whole name is only kept when it is a type, by the caller.
            whole = Some(if self.peek() == b'E' { next } else { self.keep(next)? });
        }
        whole
    }

    fn qualifiers(&mut self) -> String {
        let mut out = String::new();
        let (r, v, k) = (self.eat("r"), self.eat("V"), self.eat("K"));
        for (has, word) in [(k, " const"), (v, " volatile"), (r, " restrict")] {
            if has {
                out.push_str(word);
            }
        }
        out
    }

    /// A name inside a function.
    fn local(&mut self, qualifiers: &mut String) -> Option<Node> {
        self.expect("Z")?;
        let (function, _) = self.encoding()?;
        self.expect("E")?;
        let mut out = if self.eat("s") {
            Node { left: "string literal".into(), path: vec!["text".into()], ..Node::default() }
        } else {
            if self.eat("d") {
                if self.peek().is_ascii_digit() {
                    self.number()?;
                }
                self.expect("_")?;
            }
            self.name(qualifiers)?
        };
        // Which one, when several have the same name.
        if self.eat("__") {
            self.number()?;
            self.expect("_")?;
        } else if self.peek() == b'_' && self.after(1).is_ascii_digit() {
            self.at += 2;
        }
        out.left = format!("{}::{}", function.text(), out.left);
        out.path.splice(0..0, function.path);
        Some(out)
    }

    /// One name, inside another one.
    fn unqualified(&mut self, scope: Option<Node>) -> Option<Node> {
        self.eat("L");
        let mut role = Role::Other;
        let inside = scope.as_ref().and_then(|s| s.path.last().cloned());
        let (text, short) = match self.peek() {
            b'0'..=b'9' => {
                let size = self.number()?;
                let name = self.text.get(self.at..self.at.checked_add(size)?)?;
                self.at += size;
                let name = String::from_utf8_lossy(name).into_owned();
                if name.starts_with("_GLOBAL__N") { ("(anonymous namespace)".to_string(), "anonymous".to_string()) } else { (name.clone(), name) }
            }
            b'C' if matches!(self.after(1), b'1'..=b'5' | b'I') => {
                self.at += 1;
                let inherited = self.eat("I");
                self.at += 1;
                if inherited {
                    self.ty()?;
                }
                role = Role::Constructor;
                (inside?, "constructor".into())
            }
            b'D' if matches!(self.after(1), b'0'..=b'5') => {
                role = if self.after(1) == b'0' { Role::Deleter } else { Role::Destructor };
                self.at += 2;
                (format!("~{}", inside?), if role == Role::Deleter { "delete" } else { "destructor" }.into())
            }
            b'D' if self.eat("DC") => {
                let mut names = Vec::new();
                while !self.eat("E") {
                    names.push(self.unqualified(None)?.left);
                }
                (format!("[{}]", names.join(", ")), names.join("_"))
            }
            b'U' if self.eat("Ut") => {
                let count = self.sequence(10)?;
                let mark = if count == 0 { String::new() } else { (count - 1).to_string() };
                (format!("'unnamed{mark}'"), format!("unnamed{mark}"))
            }
            b'U' if self.eat("Ul") => {
                let outer = std::mem::replace(&mut self.in_lambda, true);
                let params = self.params()?;
                self.in_lambda = outer;
                self.expect("E")?;
                let count = self.sequence(10)?;
                let mark = if count == 0 { String::new() } else { (count - 1).to_string() };
                (format!("'lambda{mark}'({})", params.join(", ")), format!("lambda{mark}"))
            }
            b'a'..=b'z' => {
                if self.eat("cv") {
                    role = Role::Conversion;
                    let t = self.ty()?;
                    (format!("operator {}", t.text()), format!("to_{}", t.path.last().cloned().unwrap_or(t.text())))
                } else if self.eat("li") {
                    let size = self.number()?;
                    let name = String::from_utf8_lossy(self.text.get(self.at..self.at.checked_add(size)?)?).into_owned();
                    self.at += size;
                    (format!("operator\"\" {name}"), format!("operator_{name}"))
                } else {
                    let code = [self.peek(), self.after(1)];
                    let symbol = OPERATORS.iter().find(|o| *o.0 == code)?.1;
                    self.at += 2;
                    let space = if symbol.starts_with(|c: char| c.is_alphabetic()) { " " } else { "" };
                    (format!("operator{space}{symbol}"), format!("operator_{}", operator_word(symbol)))
                }
            }
            _ => return None,
        };
        let mut text = text;
        while self.eat("B") {
            let size = self.number()?;
            let tag = String::from_utf8_lossy(self.text.get(self.at..self.at.checked_add(size)?)?).into_owned();
            self.at += size;
            text.push_str(&format!("[abi:{tag}]"));
        }
        let mut path = scope.as_ref().map_or(Vec::new(), |s| s.path.clone());
        path.push(short);
        let left = scope.map_or(text.clone(), |s| format!("{}::{text}", s.text()));
        Some(Node { left, path, role, ..Node::default() })
    }

    fn with_arguments(&mut self, base: Node) -> Option<Node> {
        self.expect("I")?;
        let mut given = Vec::new();
        // The parameters that a name uses are those of its last template.
        let naming = std::mem::replace(&mut self.naming, false);
        while !self.eat("E") {
            given.push(self.argument()?);
        }
        self.naming = naming;
        let texts: Vec<String> = given.iter().map(Node::text).filter(|t| !t.is_empty()).collect();
        if self.naming {
            self.given = given;
        }
        Some(Node { left: format!("{}<{}>", base.left, texts.join(", ")), is_template: true, ..base })
    }

    fn argument(&mut self) -> Option<Node> {
        match self.peek() {
            b'J' => {
                self.at += 1;
                let mut all = Vec::new();
                while !self.eat("E") {
                    all.push(self.argument()?);
                }
                Some(Node { pack: Some(all), ..Node::default() })
            }
            b'L' => self.literal(),
            b'X' => {
                self.at += 1;
                let out = self.expression()?;
                self.expect("E")?;
                Some(out)
            }
            // The kind of parameter that the template has.
            b'T' if matches!(self.after(1), b'n' | b'y') => {
                let is_value = self.after(1) == b'n';
                self.at += 2;
                if is_value {
                    self.ty()?;
                }
                self.argument()
            }
            _ => self.ty(),
        }
    }

    fn literal(&mut self) -> Option<Node> {
        self.expect("L")?;
        if self.eat("_Z") {
            let given = self.given.clone();
            let (name, _) = self.encoding()?;
            self.given = given;
            self.expect("E")?;
            return Some(Node::plain(&name.text()));
        }
        let kind = self.peek();
        let t = self.ty()?.text();
        let start = self.at;
        while !matches!(self.peek(), b'E' | 0) {
            self.at += 1;
        }
        let value = String::from_utf8_lossy(&self.text[start..self.at]).replace('n', "-");
        self.expect("E")?;
        Some(Node::plain(&match (kind, value.as_str()) {
            (b'b', "0") => "false".into(),
            (b'b', "1") => "true".into(),
            (b'D', _) => "nullptr".into(),
            (b'i', _) => value,
            (b'j', _) => value + "u",
            (b'l', _) => value + "l",
            (b'm', _) => value + "ul",
            (b'x', _) => value + "ll",
            (b'y', _) => value + "ull",
            _ => format!("({t}){value}"),
        }))
    }

    /// The most frequent expressions. The others make the whole name unknown.
    fn expression(&mut self) -> Option<Node> {
        self.deeper(|p| {
            if p.peek() == b'L' {
                return p.literal();
            }
            if p.peek() == b'T' {
                return p.template_parameter();
            }
            if p.eat("sr") {
                let t = if p.peek().is_ascii_digit() {
                    let mut scope = None;
                    while !p.eat("E") {
                        let name = p.unqualified(scope)?;
                        scope = Some(if p.peek() == b'I' { p.with_arguments(name)? } else { name });
                    }
                    scope?
                } else {
                    p.ty()?
                };
                let name = p.unqualified(Some(t))?;
                return if p.peek() == b'I' { p.with_arguments(name) } else { Some(name) };
            }
            if p.eat("sZ") {
                let t = p.expression()?;
                return Some(Node::plain(&t.pack.map_or(1, |all| all.len()).to_string()));
            }
            if p.eat("st") {
                return p.ty().map(|t| Node::plain(&format!("sizeof ({})", t.text())));
            }
            let code = [p.peek(), p.after(1)];
            let symbol = OPERATORS.iter().find(|o| *o.0 == code)?.1;
            p.at += 2;
            let first = p.expression()?.text();
            if matches!(symbol, "!" | "~") || matches!(&code, b"ng" | b"ad" | b"de" | b"ps") {
                return Some(Node::plain(&format!("{symbol}{first}")));
            }
            let second = p.expression()?.text();
            let side = |t: String| if t.chars().all(|c| c.is_alphanumeric()) { t } else { format!("({t})") };
            Some(Node::plain(&format!("{} {symbol} {}", side(first), side(second))))
        })
    }

    fn template_parameter(&mut self) -> Option<Node> {
        self.expect("T")?;
        let index = self.sequence(10)?;
        let Some(found) = self.given.get(index).cloned() else { return self.in_lambda.then(|| Node::plain("auto")) };
        Some(self.choose(found))
    }

    /// Takes the type of a pack that is being written.
    fn choose(&mut self, node: Node) -> Node {
        let (Some(i), Some(all)) = (self.chosen, &node.pack) else { return node };
        self.count = Some(all.len());
        all.get(i).cloned().unwrap_or(node)
    }

    /// A part that the name already had, or a usual one.
    fn repeated(&mut self) -> Option<Node> {
        self.expect("S")?;
        let usual = match self.peek() {
            b'a' => "allocator",
            b'b' => "basic_string",
            b's' => "string",
            b'i' => "istream",
            b'o' => "ostream",
            b'd' => "iostream",
            _ => {
                let index = self.sequence(36)?;
                let found = self.known.get(index)?.clone();
                self.written += found.left.len();
                if self.written > LONGEST {
                    return None;
                }
                return Some(self.choose(found));
            }
        };
        self.at += 1;
        Some(Node { left: format!("std::{usual}"), path: vec!["std".into(), usual.into()], ..Node::default() })
    }

    fn ty(&mut self) -> Option<Node> {
        let naming = std::mem::replace(&mut self.naming, false);
        let out = self.deeper(Self::ty_here);
        self.naming = naming;
        out
    }

    fn ty_here(&mut self) -> Option<Node> {
        let out = match self.peek() {
            b'r' | b'V' | b'K' => {
                let words = self.qualifiers();
                // Those of a method are a part of its type.
                if self.peek() == b'F' { self.function()?.qualified(&words) } else { self.ty()?.qualified(&words) }
            }
            b'P' => {
                self.at += 1;
                self.ty()?.pointed("*", 0)
            }
            b'R' => {
                self.at += 1;
                self.ty()?.pointed("&", 1)
            }
            b'O' => {
                self.at += 1;
                self.ty()?.pointed("&&", 2)
            }
            b'M' => {
                self.at += 1;
                let class = self.ty()?.text();
                self.ty()?.pointed(&format!("{class}::*"), 0)
            }
            b'F' => self.function()?,
            b'A' => {
                self.at += 1;
                let size = match self.peek() {
                    b'_' => String::new(),
                    b'0'..=b'9' => self.number()?.to_string(),
                    _ => self.expression()?.text(),
                };
                self.expect("_")?;
                let t = self.ty()?;
                Node { right: format!(" [{size}]{}", t.right.trim_start()), left: t.left, wraps: true, ..Node::default() }
            }
            b'T' if matches!(self.after(1), b's' | b'u' | b'e') => {
                self.at += 2;
                return self.ty();
            }
            b'T' => {
                let t = self.template_parameter()?;
                if self.peek() == b'I' {
                    let t = self.keep(t)?;
                    self.with_arguments(t)?
                } else {
                    t
                }
            }
            b'S' if self.after(1) != b't' => {
                let base = self.repeated()?;
                if self.peek() != b'I' {
                    return Some(base);
                }
                self.with_arguments(base)?
            }
            b'D' => match self.special_type()? {
                (t, true) => t,
                (t, false) => return Some(t),
            },
            b'U' if !matches!(self.after(1), b't' | b'l') => {
                self.at += 1;
                let word = self.unqualified(None)?;
                if self.peek() == b'I' {
                    self.with_arguments(word.clone())?;
                }
                self.ty()?.qualified(&format!(" {}", word.left))
            }
            b'u' => {
                self.at += 1;
                self.unqualified(None)?
            }
            b'C' => {
                self.at += 1;
                self.ty()?.qualified(" complex")
            }
            b'N' | b'Z' | b'S' | b'0'..=b'9' | b'U' => {
                let mut unused = String::new();
                self.name(&mut unused)?
            }
            c => {
                self.at += 1;
                return builtin(c).map(Node::plain);
            }
        };
        self.keep(out)
    }

    /// Types that start with `D`, and whether the name can repeat them.
    fn special_type(&mut self) -> Option<(Node, bool)> {
        self.expect("D")?;
        let letter = self.peek();
        self.at += 1;
        let simple = match letter {
            b'n' => "std::nullptr_t",
            b'i' => "char32_t",
            b's' => "char16_t",
            b'u' => "char8_t",
            b'a' => "auto",
            b'c' => "decltype(auto)",
            b'd' => "decimal64",
            b'e' => "decimal128",
            b'f' => "decimal32",
            b'h' => "half",
            b'F' => {
                let bits = self.number()?;
                if !self.eat("_") {
                    self.expect("x")?;
                }
                return Some((Node::plain(&format!("_Float{bits}")), false));
            }
            b'p' => return self.expanded().map(|n| (n, true)),
            b't' | b'T' => {
                let e = self.expression()?;
                self.expect("E")?;
                return Some((Node::plain(&format!("decltype({})", e.text())), true));
            }
            b'v' => {
                let count = self.number()?;
                self.expect("_")?;
                let t = self.ty()?;
                return Some((Node::plain(&format!("{} vector[{count}]", t.text())), true));
            }
            b'o' => {
                let mut f = self.function()?;
                f.right.push_str(" noexcept");
                return Some((f, true));
            }
            _ => return None,
        };
        Some((Node::plain(simple), false))
    }

    /// A type written once for each type of a pack.
    fn expanded(&mut self) -> Option<Node> {
        if self.chosen.is_some() {
            return self.ty();
        }
        const MOST: usize = 256;
        let (start, first) = (self.at, self.known.len());
        let mut all: Vec<Node> = Vec::new();
        let mut kept: Vec<Vec<Node>> = Vec::new();
        self.count = None;
        for i in 0..MOST {
            self.at = start;
            self.known.truncate(first);
            self.chosen = Some(i);
            let one = self.ty();
            self.chosen = None;
            let one = one?;
            let count = self.count.unwrap_or(1);
            if i < count {
                all.push(one);
                kept.push(self.known[first..].to_vec());
            }
            if i + 1 >= count {
                break;
            }
        }
        // What the name repeats later is the whole pack.
        if kept.len() != 1 {
            for place in first..self.known.len() {
                let same: Vec<Node> = kept.iter().filter_map(|k| k.get(place - first).cloned()).collect();
                self.known[place] = Node { pack: Some(same), ..Node::default() };
            }
        }
        Some(Node { pack: Some(all), ..Node::default() })
    }

    fn function(&mut self) -> Option<Node> {
        self.expect("F")?;
        self.eat("Y");
        let result = self.ty()?;
        let params = self.params()?;
        let reference = if self.eat("R") { " &" } else if self.eat("O") { " &&" } else { "" };
        self.expect("E")?;
        Some(Node { left: result.left, right: format!(" ({}){reference}{}", params.join(", "), result.right), wraps: true, ..Node::default() })
    }
}
