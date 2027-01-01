//! C types as they appear in the output.

use crate::image::Abi;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CType {
    Void,
    /// Size in bytes and whether it is signed.
    Int(u8, bool),
    Char,
    /// False is zero, and true has all its bits set. Size in bytes.
    Truth(u8),
    Float(u8),
    Pointer(Box<CType>),
    /// A type known only by name, such as `FILE`.
    Named(String),
    /// The same for a value that takes the size of an address, or that is only
    /// followed as a whole.
    Value(String),
    /// Pointer to a function.
    Function,
    /// The address of a function that gives this, for a method that a table lists.
    Method(Box<CType>),
    /// A structure or union described by the symbols of the program.
    Record(String),
    /// A number of a list that gives names to its values: the name of the list,
    /// the size in bytes, and whether it is signed.
    Listed(String, u8, bool),
    /// Elements and their number, inside a structure or as a variable.
    Array(Box<CType>, u64),
}

/// An address that only the system follows.
pub const HANDLE: &str = "HANDLE";

/// The one that functions give back when they fail.
pub const INVALID_HANDLE: &str = "INVALID_HANDLE_VALUE";

impl CType {
    pub fn pointer(self) -> CType {
        CType::Pointer(Box::new(self))
    }

    /// Size in bytes, given the size of an address.
    pub fn size(&self, word: u8) -> u8 {
        match self {
            CType::Void => 0,
            CType::Int(s, _) | CType::Float(s) | CType::Truth(s) | CType::Listed(_, s, _) => *s,
            CType::Char => 1,
            CType::Pointer(_) | CType::Function | CType::Method(_) | CType::Value(_) => word,
            // `Symbols::size` knows these.
            CType::Named(_) | CType::Record(_) | CType::Array(..) => 0,
        }
    }

    pub fn is_pointer(&self) -> bool {
        matches!(self, CType::Pointer(_) | CType::Function | CType::Method(_)) || self.is_handle()
    }

    pub fn is_handle(&self) -> bool {
        matches!(self, CType::Value(n) if n == HANDLE)
    }

    pub fn is_float(&self) -> bool {
        matches!(self, CType::Float(_))
    }

    pub fn is_signed(&self) -> bool {
        matches!(self, CType::Int(_, true) | CType::Char | CType::Listed(_, _, true))
    }

    /// The same number without the names of its values.
    pub fn plain(&self) -> CType {
        match self {
            CType::Listed(_, size, signed) => CType::Int(*size, *signed),
            t => t.clone(),
        }
    }

    /// Writes a declaration of `name`, or the bare type when `name` is empty.
    pub fn declare(&self, name: &str) -> String {
        if let CType::Array(t, n) = self {
            return t.declare(&format!("{name}[{n}]"));
        }
        if let CType::Pointer(t) = self {
            if t.is_array() {
                let star = if matches!(**t, CType::Array(..)) { format!("(*{name})") } else { format!("*{name}") };
                return t.declare(&star);
            }
        }
        let (base, mut stars) = self.split();
        if matches!(self, CType::Function) {
            return format!("void (*{name})()");
        }
        if let CType::Method(result) = self {
            return result.declare(&format!("(*{name})()"));
        }
        if !name.is_empty() || !stars.is_empty() {
            stars.insert(0, ' ');
        }
        format!("{base}{stars}{name}")
    }

    /// An array, or a pointer that leads to one.
    fn is_array(&self) -> bool {
        match self {
            CType::Array(..) => true,
            CType::Pointer(t) => t.is_array(),
            _ => false,
        }
    }

    fn split(&self) -> (String, String) {
        let simple = |s: &str| (s.to_string(), String::new());
        match self {
            CType::Void => simple("void"),
            CType::Char => simple("char"),
            CType::Truth(_) => simple("bool"),
            CType::Int(4, true) => simple("int"),
            CType::Int(4, false) => simple("unsigned int"),
            CType::Int(s, true) => (format!("int{}_t", u32::from(*s) * 8), String::new()),
            CType::Int(s, false) => (format!("uint{}_t", u32::from(*s) * 8), String::new()),
            CType::Float(4) => simple("float"),
            CType::Float(_) => simple("double"),
            CType::Named(n) | CType::Value(n) | CType::Record(n) => simple(n),
            // What comes after this sign tells which list of a library it is.
            CType::Listed(n, ..) => simple(n.split(':').next().unwrap_or(n)),
            CType::Function | CType::Method(_) => ("void".to_string(), "*".to_string()),
            CType::Array(t, _) => t.clone().pointer().split(),
            CType::Pointer(inner) => {
                let (base, stars) = inner.split();
                (base, stars + "*")
            }
        }
    }

    pub fn name(&self) -> String {
        self.declare("")
    }
}

/// A function declaration known in advance.
#[derive(Debug, Clone, PartialEq)]
pub struct Prototype {
    pub name: String,
    pub result: CType,
    pub params: Vec<CType>,
    pub variadic: bool,
}

/// Parses a simple C declaration such as `int puts(const char *)`.
pub fn parse_prototype(text: &str, abi: Abi) -> Option<Prototype> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    let head = text[..open].trim();
    let split = head.rfind(|c: char| !(c.is_alphanumeric() || c == '_')).map(|i| i + 1)?;
    let mut params = Vec::new();
    let mut variadic = false;
    let list = text[open + 1..close].trim();
    if list != "void" && !list.is_empty() {
        for part in list.split(',') {
            match part.trim() {
                "..." => variadic = true,
                p => params.push(parse_type(p, abi)?),
            }
        }
    }
    Some(Prototype { name: head[split..].to_string(), result: parse_type(&head[..split], abi)?, params, variadic })
}

pub(crate) fn parse_type(text: &str, abi: Abi) -> Option<CType> {
    let stars = text.matches('*').count();
    let long = abi.long();
    let base = text.replace('*', " ").replace("const ", " ");
    let words: Vec<&str> = base.split_whitespace().collect();
    let mut t = match words.join(" ").as_str() {
        "void" => CType::Void,
        "char" => CType::Char,
        "unsigned char" => CType::Int(1, false),
        "short" => CType::Int(2, true),
        "unsigned short" => CType::Int(2, false),
        "int" => CType::Int(4, true),
        "unsigned" | "unsigned int" => CType::Int(4, false),
        "long" => CType::Int(long, true),
        "unsigned long" => CType::Int(long, false),
        "ssize_t" | "ptrdiff_t" => CType::Int(abi.word(), true),
        "size_t" => CType::Int(abi.word(), false),
        "clock_t" => CType::Int(long, true),
        "time_t" if abi == Abi::X86 => CType::Int(4, true),
        "long long" | "time_t" | "off64_t" => CType::Int(8, true),
        "unsigned long long" => CType::Int(8, false),
        "float" => CType::Float(4),
        "double" => CType::Float(8),
        "off_t" => CType::Int(abi.word(), true),
        "pid_t" | "BOOL" => CType::Int(4, true),
        "mode_t" | "uid_t" | "gid_t" | "socklen_t" | "DWORD" => CType::Int(4, false),
        "wchar_t" if abi.is_win64() => CType::Int(2, false),
        "wchar_t" => CType::Int(4, true),
        HANDLE => CType::Value(HANDLE.to_string()),
        "callback" => CType::Function,
        other => CType::Named(other.to_string()),
    };
    for _ in 0..stars {
        t = t.pointer();
    }
    Some(t)
}
