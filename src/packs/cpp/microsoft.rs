//! Names as Visual C++ encodes them: `?area@Circle@@UEBANXZ` is
//! `double Circle::area() const`. Microsoft does not document this format. It is
//! known from what compilers write.

use super::names::{operator_word, Decoded, Node, Role};

/// A name can repeat its own parts, and become very long.
const LONGEST: usize = 20_000;
const DEEPEST: usize = 100;
/// Names and types that can be repeated by one digit.
const REPEATED: usize = 10;

struct Parser<'a> {
    text: &'a [u8],
    at: usize,
    names: Vec<Node>,
    types: Vec<Node>,
    depth: usize,
    written: usize,
    /// What `Decoded` says about functions.
    result: Option<String>,
    has_object: Option<bool>,
    cleans: bool,
    enums: Vec<String>,
}

/// Decodes a name.
pub fn decode(name: &str) -> Option<Decoded> {
    let mut p = Parser::new(name);
    let (node, params) = p.symbol()?;
    (p.at == p.text.len()).then(|| Decoded {
        full: node.text(),
        path: node.path,
        params,
        role: node.role,
        result: p.result,
        has_object: p.has_object,
        cleans: p.cleans,
        enums: p.enums,
    })
}

/// Decodes the name of a type, as the description of a class has it:
/// `.?AVCircle@@`.
pub fn decode_type(name: &str) -> Option<Decoded> {
    let mut p = Parser::new(name.strip_prefix(".?A").or_else(|| name.strip_prefix('.'))?);
    let node = p.ty()?;
    (p.at == p.text.len()).then(|| Decoded { full: node.text(), path: node.path, ..Decoded::default() })
}

/// Operators by the character that follows `?`, and those that follow `?_`.
const OPERATORS: &[(u8, &str)] = &[
    (b'2', "new"), (b'3', "delete"), (b'4', "="), (b'5', ">>"), (b'6', "<<"), (b'7', "!"), (b'8', "=="), (b'9', "!="), (b'A', "[]"), (b'C', "->"), (b'D', "*"),
    (b'E', "++"), (b'F', "--"), (b'G', "-"), (b'H', "+"), (b'I', "&"), (b'J', "->*"), (b'K', "/"), (b'L', "%"), (b'M', "<"), (b'N', "<="), (b'O', ">"), (b'P', ">="),
    (b'Q', ","), (b'R', "()"), (b'S', "~"), (b'T', "^"), (b'U', "|"), (b'V', "&&"), (b'W', "||"), (b'X', "*="), (b'Y', "+="), (b'Z', "-="),
];
const MORE_OPERATORS: &[(u8, &str)] =
    &[(b'0', "/="), (b'1', "%="), (b'2', ">>="), (b'3', "<<="), (b'4', "&="), (b'5', "|="), (b'6', "^="), (b'U', "new[]"), (b'V', "delete[]")];

/// Functions and tables that the compiler makes, with their short name.
const SPECIAL: &[(&str, &str, &str, Role)] = &[
    ("_7", "`vftable'", "", Role::Table),
    ("_8", "`vbtable'", "bases", Role::Other),
    ("_9", "`vcall'", "vcall", Role::Other),
    ("_A", "`typeof'", "typeof", Role::Other),
    ("_B", "`local static guard'", "guard", Role::Other),
    ("_D", "`vbase dtor'", "destructor", Role::Destructor),
    ("_E", "`vector deleting dtor'", "delete", Role::Deleter),
    ("_F", "`default ctor closure'", "constructor", Role::Constructor),
    ("_G", "`scalar deleting dtor'", "delete", Role::Deleter),
    ("_H", "`vector ctor iterator'", "array_constructor", Role::Other),
    ("_I", "`vector dtor iterator'", "array_destructor", Role::Other),
    ("_J", "`vector vbase ctor iterator'", "array_constructor", Role::Other),
    ("_K", "`virtual displacement map'", "displacements", Role::Other),
    ("_L", "`eh vector ctor iterator'", "array_constructor", Role::Other),
    ("_M", "`eh vector dtor iterator'", "array_destructor", Role::Other),
    ("_N", "`eh vector vbase ctor iterator'", "array_constructor", Role::Other),
    ("_O", "`copy ctor closure'", "constructor", Role::Constructor),
    ("_R0", "`RTTI Type Descriptor'", "", Role::Description),
    ("_R2", "`RTTI Base Class Array'", "base_list", Role::Other),
    ("_R3", "`RTTI Class Hierarchy Descriptor'", "hierarchy", Role::Other),
    ("_R4", "`RTTI Complete Object Locator'", "locator", Role::Other),
    ("_S", "`local vftable'", "", Role::Table),
    ("__E", "`dynamic initializer'", "initializer", Role::Other),
    ("__F", "`dynamic atexit destructor'", "at_exit", Role::Other),
    ("__J", "`local static thread guard'", "guard", Role::Other),
    ("__L", "operator co_await", "operator_co_await", Role::Other),
    ("__M", "operator<=>", "operator_compare", Role::Other),
];

/// Adds `const`, that a pointer to a constant pointer says twice.
fn constant(t: Node, words: &str) -> Node {
    if !words.is_empty() && t.left.ends_with(words) { t } else { t.qualified(words) }
}

impl<'a> Parser<'a> {
    fn new(name: &'a str) -> Parser<'a> {
        Parser { text: name.as_bytes(), at: 0, names: Vec::new(), types: Vec::new(), depth: 0, written: 0, result: None, has_object: None, cleans: false, enums: Vec::new() }
    }

    fn peek(&self) -> u8 {
        self.text.get(self.at).copied().unwrap_or(0)
    }

    fn next(&mut self) -> Option<u8> {
        let c = self.text.get(self.at).copied()?;
        self.at += 1;
        Some(c)
    }

    fn eat(&mut self, start: &str) -> bool {
        let found = self.text[self.at.min(self.text.len())..].starts_with(start.as_bytes());
        if found {
            self.at += start.len();
        }
        found
    }

    fn deeper<T>(&mut self, part: impl FnOnce(&mut Self) -> Option<T>) -> Option<T> {
        self.depth += 1;
        let out = if self.depth > DEEPEST { None } else { part(self) };
        self.depth -= 1;
        out
    }

    /// Counts what is written, to stop before the memory is full.
    fn count(&mut self, node: &Node) -> Option<()> {
        self.written += node.left.len() + node.right.len();
        (self.written < LONGEST).then_some(())
    }

    fn remember(&mut self, node: &Node) {
        if self.names.len() < REPEATED && !self.names.contains(node) {
            self.names.push(node.clone());
        }
    }

    fn number(&mut self) -> Option<i64> {
        let negative = self.eat("?");
        let value = match self.next()? {
            c @ b'0'..=b'9' => i64::from(c - b'0') + 1,
            c => {
                let mut c = c;
                let mut value: u64 = 0;
                while c != b'@' {
                    let digit = c.checked_sub(b'A').filter(|d| *d < 16)?;
                    value = value.checked_mul(16)? + u64::from(digit);
                    c = self.next()?;
                }
                value as i64
            }
        };
        Some(if negative { value.wrapping_neg() } else { value })
    }

    fn symbol(&mut self) -> Option<(Node, Option<Vec<String>>)> {
        self.deeper(Self::symbol_here)
    }

    fn symbol_here(&mut self) -> Option<(Node, Option<Vec<String>>)> {
        if !self.eat("?") {
            return None;
        }
        if self.eat("?_R0?A") || self.eat("?_R0") {
            let t = self.ty()?;
            self.eat("@8");
            let left = format!("{} `RTTI Type Descriptor'", t.text());
            return Some((Node { left, path: t.path, role: Role::Description, ..Node::default() }, None));
        }
        if self.eat("?_R1") {
            for _ in 0..4 {
                self.number()?;
            }
            let class = self.scopes(None)?;
            self.eat("8");
            let left = format!("{}::`RTTI Base Class Descriptor'", class.text());
            let mut path = class.path;
            path.push("base".into());
            return Some((Node { left, path, ..Node::default() }, None));
        }
        let name = self.qualified()?;
        self.encoding(name)
    }

    /// What a name is: a variable, a table or a function.
    fn encoding(&mut self, mut name: Node) -> Option<(Node, Option<Vec<String>>)> {
        let code = self.next()?;
        match code {
            b'0'..=b'4' => {
                let t = self.ty()?;
                let words = self.pointer_qualifiers();
                let t = if t.left.ends_with('*') { t } else { constant(t, &words) };
                name.left = format!("{} {}{}", t.left, name.left, t.right);
                Some((name, None))
            }
            b'5' => {
                self.number();
                Some((name, None))
            }
            b'6' | b'7' => {
                self.pointer_qualifiers();
                let mut inside = Vec::new();
                while !self.eat("@") {
                    inside.push(self.scopes(None)?.text());
                }
                if !inside.is_empty() {
                    name.left.push_str(&format!("{{for {}}}", inside.join(" for ").replace(" for ", "'s ")));
                }
                Some((name, None))
            }
            b'8' | b'9' => Some((name, None)),
            b'A'..=b'Z' => {
                let place = if code == b'Y' || code == b'Z' { 8 } else { (code - b'A') % 8 };
                // Static functions and those outside a class have no object.
                let has_object = !matches!(place, 2 | 3 | 8);
                if matches!(place, 6 | 7) {
                    self.number()?;
                    name.role = Role::Thunk;
                }
                self.function(name, has_object)
            }
            b'$' => {
                let kind = self.next()?;
                match kind {
                    b'0'..=b'5' => _ = (self.number()?, self.number()?),
                    b'B' => {
                        self.number()?;
                        self.next()?;
                        self.next()?;
                        name.role = Role::Thunk;
                        return Some((name, None));
                    }
                    b'R' => {
                        self.next()?;
                        for _ in 0..4 {
                            self.number()?;
                        }
                    }
                    _ => return None,
                }
                name.role = Role::Thunk;
                self.function(name, true)
            }
            _ => None,
        }
    }

    fn function(&mut self, mut name: Node, has_object: bool) -> Option<(Node, Option<Vec<String>>)> {
        let mut words = String::new();
        if has_object {
            words = self.pointer_qualifiers();
        }
        // `thiscall`, `stdcall` and `fastcall`.
        let cleans = matches!(self.peek(), b'E'..=b'J');
        let (result, params) = self.signature()?;
        self.result = result.as_ref().map(Node::text);
        self.has_object = Some(has_object);
        self.cleans = cleans;
        let (left, right) = match &result {
            // An operator that converts has its type in its name.
            Some(t) if name.role == Role::Conversion => {
                name.left.push_str(&t.text());
                (String::new(), String::new())
            }
            Some(t) => (format!("{} ", t.left), t.right.clone()),
            None => Default::default(),
        };
        name.left = format!("{left}{}({}){words}{right}", name.left, params.join(", "));
        self.count(&name)?;
        Some((name, Some(params)))
    }

    /// The convention, the result and the parameters.
    fn signature(&mut self) -> Option<(Option<Node>, Vec<String>)> {
        self.next().filter(|c| c.is_ascii_uppercase())?;
        let result = if self.eat("@") { None } else { Some(self.returned()?) };
        let mut params = self.params()?;
        if !self.eat("Z") && !self.eat("_E") {
            return None;
        }
        if params == ["void"] {
            params.clear();
        }
        Some((result, params))
    }

    fn returned(&mut self) -> Option<Node> {
        if self.eat("?") {
            let words = self.qualifiers()?;
            return Some(self.ty()?.qualified(words));
        }
        self.ty()
    }

    fn params(&mut self) -> Option<Vec<String>> {
        if self.eat("X") {
            return Some(vec!["void".into()]);
        }
        let mut out = Vec::new();
        loop {
            match self.peek() {
                b'@' => {
                    self.at += 1;
                    return Some(out);
                }
                b'Z' => {
                    self.at += 1;
                    out.push("...".into());
                    return Some(out);
                }
                _ => out.push(self.parameter()?.text()),
            }
        }
    }

    /// A type that one digit can repeat.
    fn parameter(&mut self) -> Option<Node> {
        if let c @ b'0'..=b'9' = self.peek() {
            self.at += 1;
            let t = self.types.get(usize::from(c - b'0'))?.clone();
            self.count(&t)?;
            return Some(t);
        }
        let start = self.at;
        let t = self.ty()?;
        if self.at - start > 1 && self.types.len() < REPEATED {
            self.types.push(t.clone());
        }
        Some(t)
    }

    /// ` const` and others, after what tells that a pointer has 64 bits.
    fn pointer_qualifiers(&mut self) -> String {
        let mut after = String::new();
        loop {
            match self.peek() {
                b'E' | b'F' => {}
                b'I' => after.push_str(" __restrict"),
                b'G' => after.push_str(" &"),
                b'H' => after.push_str(" &&"),
                _ => break,
            }
            self.at += 1;
        }
        format!("{}{after}", self.qualifiers().unwrap_or_default())
    }

    fn qualifiers(&mut self) -> Option<&'static str> {
        let words = match self.peek() {
            b'A' | b'Q' => "",
            b'B' | b'R' => " const",
            b'C' | b'S' => " volatile",
            b'D' | b'T' => " const volatile",
            _ => return None,
        };
        self.at += 1;
        Some(words)
    }

    /// A name with all that contains it, from the inside to the outside.
    fn qualified(&mut self) -> Option<Node> {
        let mut own = self.unqualified(true)?;
        let scope = self.outer()?;
        if let Some(scope) = scope {
            let class = scope.path.last().cloned().unwrap_or_default();
            // Constructors and destructors have the name of their class.
            own.left = own.left.replace('\0', scope.text().rsplit("::").next().filter(|_| !scope.is_template).unwrap_or(&class));
            own.left = format!("{}::{}", scope.text(), own.left);
            own.path.splice(0..0, scope.path);
        }
        own.path.retain(|p| !p.is_empty());
        self.count(&own)?;
        Some(own)
    }

    /// The name of a class or of a namespace.
    fn scopes(&mut self, first: Option<Node>) -> Option<Node> {
        let mut own = match first {
            Some(n) => n,
            None => self.unqualified(false)?,
        };
        if let Some(scope) = self.outer()? {
            own.left = format!("{}::{}", scope.text(), own.left);
            own.path.splice(0..0, scope.path);
        }
        self.count(&own)?;
        Some(own)
    }

    /// What contains a name, until the `@` at its end.
    fn outer(&mut self) -> Option<Option<Node>> {
        let mut out: Option<Node> = None;
        while !self.eat("@") {
            let next = self.unqualified(false)?;
            out = Some(match out {
                None => next,
                Some(inside) => {
                    let path = next.path.iter().chain(&inside.path).cloned().collect();
                    Node { left: format!("{}::{}", next.text(), inside.left), path, ..inside }
                }
            });
        }
        Some(out)
    }

    fn piece(&mut self) -> Option<String> {
        let start = self.at;
        while self.peek() != b'@' {
            self.next()?;
        }
        let text = String::from_utf8_lossy(&self.text[start..self.at]).into_owned();
        self.at += 1;
        (!text.is_empty()).then_some(text)
    }

    /// One name. The first one of a symbol can be an operator.
    fn unqualified(&mut self, first: bool) -> Option<Node> {
        let named = |text: String| Node { path: vec![text.clone()], left: text, ..Node::default() };
        match self.peek() {
            c @ b'0'..=b'9' => {
                self.at += 1;
                self.names.get(usize::from(c - b'0')).cloned()
            }
            b'?' => {
                self.at += 1;
                match self.peek() {
                    b'$' => {
                        self.at += 1;
                        self.template(first)
                    }
                    b'A' if !first => {
                        self.piece()?;
                        let out = Node { left: "`anonymous namespace'".into(), path: vec!["anonymous".into()], ..Node::default() };
                        self.remember(&out);
                        Some(out)
                    }
                    _ if first => self.operator(),
                    // Inside a function, or a block of it.
                    _ => {
                        let block = self.number()?;
                        if self.peek() != b'?' {
                            return None;
                        }
                        self.at += 1;
                        // What the function repeats is counted apart.
                        let (function, _) = self.symbol()?;
                        Some(Node { left: format!("`{}'::`{block}'", function.text()), path: function.path, ..Node::default() })
                    }
                }
            }
            _ => {
                let out = named(self.piece()?);
                self.remember(&out);
                Some(out)
            }
        }
    }

    fn operator(&mut self) -> Option<Node> {
        let made = |left: String, short: String, role: Role| Some(Node { left, path: vec![short], role, ..Node::default() });
        let symbol = |list: &[(u8, &'static str)], c: u8| list.iter().find(|o| o.0 == c).map(|o| o.1);
        for (code, text, short, role) in SPECIAL {
            if self.eat(code) {
                if matches!(*code, "__E" | "__F") {
                    // The variable that the function prepares.
                    let target = if self.peek() == b'?' { self.symbol()?.0 } else { self.scopes(None)? };
                    self.eat("@");
                    return Some(Node { left: format!("{text} for '{}'", target.text()), path: target.path.into_iter().chain([short.to_string()]).collect(), ..Node::default() });
                }
                return made(text.to_string(), short.to_string(), *role);
            }
        }
        if self.eat("__K") {
            let name = self.piece()?;
            return made(format!("operator \"\"{name}"), format!("operator_{name}"), Role::Other);
        }
        let c = self.next()?;
        let found = match c {
            // The name of the class is only known later.
            b'0' => return made("\0".into(), "constructor".into(), Role::Constructor),
            b'1' => return made("~\0".into(), "destructor".into(), Role::Destructor),
            b'B' => return made("operator ".into(), "convert".into(), Role::Conversion),
            b'_' => {
                let c = self.next()?;
                symbol(MORE_OPERATORS, c)?
            }
            c => symbol(OPERATORS, c)?,
        };
        let space = if found.starts_with(|c: char| c.is_alphabetic()) { " " } else { "" };
        made(format!("operator{space}{found}"), format!("operator_{}", operator_word(found)), Role::Other)
    }

    fn template(&mut self, first: bool) -> Option<Node> {
        // Names and types inside are counted apart.
        let (names, types) = (std::mem::take(&mut self.names), std::mem::take(&mut self.types));
        let out = self.deeper(|p| p.template_here(first));
        (self.names, self.types) = (names, types);
        let out = out?;
        // The name of a function is not repeated in this way.
        if !first {
            self.remember(&out);
        }
        Some(out)
    }

    fn template_here(&mut self, first: bool) -> Option<Node> {
        let base = if self.eat("?") {
            if !first {
                return None;
            }
            self.operator()?
        } else {
            let name = self.piece()?;
            let node = Node { path: vec![name.clone()], left: name, ..Node::default() };
            self.remember(&node);
            node
        };
        let mut given = Vec::new();
        while !self.eat("@") {
            given.extend(self.argument()?);
        }
        let space = if base.left.ends_with('<') { " " } else { "" };
        let left = format!("{}{space}<{}>", base.left, given.join(", "));
        Some(Node { left, is_template: true, ..base })
    }

    /// One argument of a template. Some say nothing.
    fn argument(&mut self) -> Option<Option<String>> {
        for empty in ["$$V", "$$$V", "$$Z", "$S"] {
            if self.eat(empty) {
                return Some(None);
            }
        }
        if self.peek() != b'$' || self.text.get(self.at + 1) == Some(&b'$') {
            return self.parameter().map(|t| Some(t.text()));
        }
        self.at += 1;
        // The type comes first when the template takes any type.
        if self.eat("M") {
            self.ty()?;
        }
        Some(Some(match self.next()? {
            b'0' => self.number()?.to_string(),
            b'1' => {
                if self.eat("@") {
                    "nullptr".into()
                } else {
                    format!("&{}", self.symbol()?.0.text())
                }
            }
            b'E' => self.symbol()?.0.text(),
            b'H' | b'I' | b'J' => {
                let (target, _) = self.symbol()?;
                while matches!(self.peek(), b'0'..=b'9' | b'A'..=b'P' | b'?') {
                    self.number()?;
                }
                format!("{{{}, 0}}", target.text())
            }
            b'F' => format!("{{{}, {}}}", self.number()?, self.number()?),
            b'G' => format!("{{{}, {}, {}}}", self.number()?, self.number()?, self.number()?),
            b'D' | b'Q' => format!("`template-parameter-{}'", self.number()?),
            _ => return None,
        }))
    }

    fn ty(&mut self) -> Option<Node> {
        self.deeper(Self::ty_here)
    }

    fn ty_here(&mut self) -> Option<Node> {
        let c = self.next()?;
        let simple = match c {
            b'C' => "signed char",
            b'D' => "char",
            b'E' => "unsigned char",
            b'F' => "short",
            b'G' => "unsigned short",
            b'H' => "int",
            b'I' => "unsigned int",
            b'J' => "long",
            b'K' => "unsigned long",
            b'M' => "float",
            b'N' => "double",
            b'O' => "long double",
            b'X' => "void",
            b'_' => match self.next()? {
                b'D' => "__int8",
                b'E' => "unsigned __int8",
                b'F' => "__int16",
                b'G' => "unsigned __int16",
                b'H' => "__int32",
                b'I' => "unsigned __int32",
                b'J' => "__int64",
                b'K' => "unsigned __int64",
                b'L' => "__int128",
                b'M' => "unsigned __int128",
                b'N' => "bool",
                b'P' => "auto",
                b'Q' => "char8_t",
                b'S' => "char16_t",
                b'T' => "decltype(auto)",
                b'U' => "char32_t",
                b'W' => "wchar_t",
                _ => return None,
            },
            b'T' | b'U' | b'V' => return self.scopes(None),
            b'W' => {
                // The number tells the size of the enumeration.
                self.next()?;
                let name = self.scopes(None)?;
                if self.enums.len() < REPEATED {
                    self.enums.push(name.text());
                }
                return Some(name);
            }
            b'Y' => {
                let count = self.number().filter(|n| (1..=16).contains(n))?;
                let sizes: Option<String> = (0..count).map(|_| self.number().map(|n| format!("[{n}]"))).collect();
                let words = if self.eat("$$C") { self.qualifiers()? } else { "" };
                let t = self.ty()?.qualified(words);
                return Some(Node { left: t.left, right: format!(" {}{}", sizes?, t.right), wraps: true, ..Node::default() });
            }
            b'P' => return self.pointer("*", 0, ""),
            b'Q' => return self.pointer("*", 0, " const"),
            b'R' => return self.pointer("*", 0, " volatile"),
            b'S' => return self.pointer("*", 0, " const volatile"),
            b'A' => return self.pointer("&", 1, ""),
            b'B' => return self.pointer("&", 1, " volatile"),
            b'?' => {
                let words = self.qualifiers()?;
                return Some(self.ty()?.qualified(words));
            }
            b'$' if self.eat("$") => match self.next()? {
                b'Q' => return self.pointer("&&", 2, ""),
                b'R' => return self.pointer("&&", 2, " volatile"),
                b'T' => "std::nullptr_t",
                b'B' => return self.ty(),
                b'C' => {
                    let words = self.qualifiers()?;
                    return Some(self.ty()?.qualified(words));
                }
                b'A' => {
                    let has_object = self.eat("8@@");
                    if !has_object {
                        self.next()?;
                    }
                    return self.bare_function(has_object);
                }
                _ => return None,
            },
            _ => return None,
        };
        Some(Node::plain(simple))
    }

    fn pointer(&mut self, mark: &str, reference: u8, own: &str) -> Option<Node> {
        let made = |t: Node, mark: &str| {
            let mut t = t.pointed(mark, reference);
            t.left.push_str(own);
            t
        };
        if matches!(self.peek(), b'6' | b'7') {
            self.at += 1;
            return Some(made(self.bare_function(false)?, mark));
        }
        if matches!(self.peek(), b'8' | b'9') {
            self.at += 1;
            let class = self.scopes(None)?.text();
            return Some(made(self.bare_function(true)?, &format!("{class}::{mark}")));
        }
        while matches!(self.peek(), b'E' | b'F' | b'I') {
            self.at += 1;
        }
        let in_class = matches!(self.peek(), b'Q'..=b'T');
        let words = self.qualifiers()?;
        if in_class {
            let class = self.scopes(None)?.text();
            return Some(made(self.ty()?.qualified(words), &format!("{class}::{mark}")));
        }
        Some(made(constant(self.ty()?, words), mark))
    }

    /// The type of a function.
    fn bare_function(&mut self, has_object: bool) -> Option<Node> {
        let words = if has_object { self.pointer_qualifiers() } else { String::new() };
        let (result, params) = self.signature()?;
        let result = result.unwrap_or_default();
        Some(Node { left: result.left, right: format!(" ({}){words}{}", params.join(", "), result.right), wraps: true, ..Node::default() })
    }
}
