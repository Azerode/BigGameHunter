//! What a decoded name says, whatever the compiler that encoded it.

/// What a name is for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Role {
    #[default]
    Other,
    Constructor,
    Destructor,
    /// A destructor that also frees the memory of the object.
    Deleter,
    /// An operator that converts to another type.
    Conversion,
    /// The table of the virtual methods of a class.
    Table,
    /// The description of a type.
    Description,
    /// Corrects the address of the object, then calls the method.
    Thunk,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Decoded {
    /// `Circle::area() const`
    pub full: String,
    /// Names of the namespaces and classes, then its own, without arguments
    /// between `<` and `>`.
    pub path: Vec<String>,
    /// Types of the parameters of a function.
    pub params: Option<Vec<String>>,
    pub role: Role,
    /// The type of the result, when the name has it.
    pub result: Option<String>,
    /// Whether the function receives an object, when the name tells.
    pub has_object: Option<bool>,
    /// The called function takes its parameters off the stack.
    pub cleans: bool,
    /// Enumerations that the name mentions.
    pub enums: Vec<String>,
}

/// A type or a name.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Node {
    /// What is before and after the place of a variable of this type.
    pub left: String,
    pub right: String,
    /// A function or an array: a pointer to it needs parentheses.
    pub wraps: bool,
    /// 1 for `&`, 2 for `&&`.
    pub reference: u8,
    /// Several types that stand for one.
    pub pack: Option<Vec<Node>>,
    /// Names of the namespaces and classes, without what is between `<` and `>`.
    pub path: Vec<String>,
    pub role: Role,
    /// The name ends with arguments between `<` and `>`.
    pub is_template: bool,
}

impl Node {
    pub fn plain(text: &str) -> Node {
        Node { left: text.to_string(), ..Node::default() }
    }

    pub fn text(&self) -> String {
        match &self.pack {
            Some(all) => all.iter().map(Node::text).collect::<Vec<_>>().join(", "),
            None => format!("{}{}", self.left, self.right),
        }
    }

    /// Changes each type of a pack, or the only one.
    pub fn map(self, change: &dyn Fn(Node) -> Node) -> Node {
        match self.pack {
            Some(all) => Node { pack: Some(all.into_iter().map(|n| n.map(change)).collect()), ..Node::default() },
            None => change(self),
        }
    }

    pub fn qualified(self, word: &str) -> Node {
        self.map(&|mut n| {
            if n.right.starts_with(" (") { n.right.push_str(word) } else { n.left.push_str(word) }
            Node { path: Vec::new(), ..n }
        })
    }

    /// `mark` is `*`, `&`, `&&` or `Class::*`.
    pub fn pointed(self, mark: &str, reference: u8) -> Node {
        self.map(&|mut n| {
            let mut mark = mark;
            let mut reference = reference;
            if n.reference != 0 && reference != 0 {
                // A reference to a reference is one of the two.
                n.left.truncate(n.left.len() - usize::from(n.reference));
                reference = n.reference.min(reference);
                mark = if reference == 1 { "&" } else { "&&" };
                return Node { left: n.left + mark, right: n.right, reference, ..Node::default() };
            }
            // `void (*)(int)`, but `int (*) [3]`.
            let after = if n.right.starts_with(" (") { n.right.trim_start() } else { &n.right };
            let (left, right) = if n.wraps { (format!("{} (", n.left), format!("){after}")) } else { (n.left, n.right) };
            let space = if mark.ends_with("::*") && !n.wraps { " " } else { "" };
            Node { left: format!("{left}{space}{mark}"), right, reference, ..Node::default() }
        })
    }
}

/// Decodes the name of a function or of a variable.
pub fn decode(name: &str) -> Option<Decoded> {
    if name.starts_with('?') { super::microsoft::decode(name) } else { super::itanium::decode(name) }
}

/// Namespaces that libraries only add to tell their versions apart.
pub const HIDDEN: &[&str] = &["__cxx11", "__1", "__debug", "_V2", "__ndk1"];

/// Classes that programs know under a shorter name.
pub const SHORTER: &[(&str, &str)] = &[
    ("basic_string", "string"), ("basic_string_view", "string_view"), ("basic_ostream", "ostream"), ("basic_istream", "istream"), ("basic_iostream", "iostream"),
    ("basic_ios", "ios"), ("basic_filebuf", "filebuf"), ("basic_streambuf", "streambuf"), ("basic_ofstream", "ofstream"), ("basic_ifstream", "ifstream"),
    ("basic_fstream", "fstream"), ("basic_ostringstream", "ostringstream"), ("basic_istringstream", "istringstream"), ("basic_stringstream", "stringstream"),
    ("basic_stringbuf", "stringbuf"),
];

/// Names of namespaces and classes as one word for C.
fn joined(path: &[String]) -> String {
    let words = path.iter().filter(|w| !HIDDEN.contains(&w.as_str()));
    let words = words.map(|w| SHORTER.iter().find(|s| s.0 == w).map_or(w.as_str(), |s| s.1));
    crate::model::identifier(&words.collect::<Vec<&str>>().join("_"))
}

impl Decoded {
    /// The class or the namespace that has a function, with what is between
    /// `<` and `>`.
    pub fn class(&self) -> Option<String> {
        let start = self.result.as_ref().map(|r| format!("{r} "));
        let name = start.and_then(|s| self.full.strip_prefix(&s)).unwrap_or(&self.full);
        let (mut depth, mut class) = (0, None);
        for (i, c) in name.char_indices() {
            match c {
                '<' => depth += 1,
                '>' => depth -= 1,
                '(' if depth == 0 && !name[i..].starts_with("(anonymous") => break,
                ':' if depth == 0 && name[i..].starts_with("::") => class = Some(name[..i].to_string()),
                _ => {}
            }
        }
        class
    }

    /// Whether the name can only be that of a function of a class. A namespace
    /// looks the same as a class.
    pub fn is_method(&self) -> bool {
        let own = matches!(self.role, Role::Constructor | Role::Destructor | Role::Deleter | Role::Conversion);
        own || self.has_object == Some(true) || self.params.is_some() && self.full.ends_with(") const")
    }

    /// What the names of the functions of the same class start with in C.
    pub fn owner_identifier(&self) -> String {
        joined(&self.path[..self.path.len().saturating_sub(1)])
    }

    /// A short name that is valid in C: `Circle_area`.
    pub fn identifier(&self) -> String {
        let name = joined(&self.path);
        match self.role {
            Role::Table => format!("{name}_methods"),
            Role::Description => format!("{name}_type"),
            Role::Thunk => format!("{name}_step"),
            _ => name,
        }
    }
}

/// Reads a name that is not encoded, as some symbols have it:
/// `Circle::~Circle`.
pub fn plain(name: &str) -> Option<Decoded> {
    let mut path = vec![String::new()];
    let mut depth = 0;
    let mut rest = name.chars().peekable();
    while let Some(c) = rest.next() {
        let operator = path.last().is_some_and(|p| p.starts_with("operator"));
        match c {
            _ if operator => path.last_mut()?.push(c),
            '<' => depth += 1,
            '>' => depth -= 1,
            _ if depth > 0 => {}
            ':' if rest.peek() == Some(&':') => {
                rest.next();
                path.push(String::new());
            }
            c if c.is_alphanumeric() || "_~$`'- ".contains(c) => path.last_mut()?.push(c),
            _ => return None,
        }
    }
    if path.len() < 2 || depth != 0 || path.iter().any(String::is_empty) {
        return None;
    }
    let class = path[path.len() - 2].clone();
    let last = path.last_mut()?;
    let role = match last.strip_prefix('~') {
        Some(n) if n == class => Role::Destructor,
        None if *last == class => Role::Constructor,
        _ if last.contains("deleting d") => Role::Deleter,
        _ => Role::Other,
    };
    let symbol = last.strip_prefix("operator").filter(|s| s.starts_with(|c: char| !c.is_alphanumeric() && c != '_'));
    let word = symbol.map(|s| match operator_word(s.trim()) {
        "other" => "convert".to_string(),
        w => format!("operator_{w}"),
    });
    *last = match role {
        Role::Destructor => "destructor".into(),
        Role::Constructor => "constructor".into(),
        Role::Deleter => "delete".into(),
        _ => word.unwrap_or(last.clone()),
    };
    Some(Decoded { full: name.to_string(), path, role, ..Decoded::default() })
}

/// An operator in words, for names in C.
pub fn operator_word(symbol: &str) -> &'static str {
    match symbol {
        "new" => "new",
        "new[]" => "new_array",
        "delete" => "delete",
        "delete[]" => "delete_array",
        "co_await" => "co_await",
        "+" => "add",
        "-" => "subtract",
        "*" => "multiply",
        "/" => "divide",
        "%" => "modulo",
        "&" => "and",
        "|" => "or",
        "^" => "xor",
        "~" => "invert",
        "=" => "assign",
        "+=" => "add_to",
        "-=" => "subtract_from",
        "*=" => "multiply_by",
        "/=" => "divide_by",
        "%=" => "modulo_by",
        "&=" => "and_with",
        "|=" => "or_with",
        "^=" => "xor_with",
        "<<" => "shift_left",
        ">>" => "shift_right",
        "<<=" => "shift_left_by",
        ">>=" => "shift_right_by",
        "==" => "equal",
        "!=" => "not_equal",
        "<" => "less",
        ">" => "greater",
        "<=" => "less_or_equal",
        ">=" => "greater_or_equal",
        "<=>" => "compare",
        "!" => "not",
        "&&" => "and_also",
        "||" => "or_else",
        "++" => "increment",
        "--" => "decrement",
        "," => "comma",
        "->*" => "member_pointer",
        "->" => "arrow",
        "()" => "call",
        "[]" => "at",
        _ => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(symbol: &str, full: &str, short: &str) {
        let d = decode(symbol).unwrap_or_else(|| panic!("{symbol} is not decoded"));
        assert_eq!((d.full.as_str(), d.identifier().as_str()), (full, short), "{symbol}");
    }

    #[test]
    fn names_of_gcc_and_clang() {
        check("_ZNK6Circle4areaEv", "Circle::area() const", "Circle_area");
        check("_ZN6CircleC2Eid", "Circle::Circle(int, double)", "Circle_constructor");
        check("_ZN6CircleD0Ev", "Circle::~Circle()", "Circle_delete");
        check("_ZTV6Circle", "vtable for Circle", "Circle_methods");
        check("_ZTI6Circle", "typeinfo for Circle", "Circle_type");
        check("_ZNSt6vectorIiSaIiEE9push_backERKi", "std::vector<int, std::allocator<int>>::push_back(int const&)", "std_vector_push_back");
        check("_ZlsRSoRK5Point", "operator<<(std::ostream&, Point const&)", "operator_shift_left");
        check("_Z4sortPiiPFbiiE", "sort(int*, int, bool (*)(int, int))", "sort");
    }

    #[test]
    fn names_of_visual_c() {
        check("?area@Circle@@UEBANXZ", "double Circle::area() const", "Circle_area");
        check("??0Circle@@QEAA@HN@Z", "Circle::Circle(int, double)", "Circle_constructor");
        check("??1Circle@@UEAA@XZ", "Circle::~Circle()", "Circle_destructor");
        check("??_GCircle@@UEAAPEAXI@Z", "void* Circle::`scalar deleting dtor'(unsigned int)", "Circle_delete");
        check("??_7Circle@@6B@", "Circle::`vftable'", "Circle_methods");
        check("??_R0?AVCircle@@@8", "Circle `RTTI Type Descriptor'", "Circle_type");
        check("??2@YAPEAX_K@Z", "void* operator new(unsigned __int64)", "operator_new");
        check("?push_back@?$vector@HV?$allocator@H@std@@@std@@QEAAXAEBH@Z", "void std::vector<int, std::allocator<int>>::push_back(int const&)", "std_vector_push_back");
        check("?sort@@YAXPEAHHP6A_NHH@Z@Z", "void sort(int*, int, bool (*)(int, int))", "sort");
        check("?area@Circle@@UBENXZ", "double Circle::area() const", "Circle_area");
    }

    #[test]
    fn names_that_are_not_encoded() {
        let short = |name: &str| plain(name).map(|d| d.identifier());
        let expected = [
            ("draw::Circle::area", "draw_Circle_area"),
            ("std::vector<int,std::allocator<int> >::push_back", "std_vector_push_back"),
            ("Circle::Circle", "Circle_constructor"),
            ("Circle::~Circle", "Circle_destructor"),
            ("Circle::`scalar deleting destructor'", "Circle_delete"),
            ("Point::operator+=", "Point_operator_add_to"),
            ("Point::operator bool", "Point_convert"),
            ("Point::operator<", "Point_operator_less"),
        ];
        for (name, wanted) in expected {
            assert_eq!(short(name).as_deref(), Some(wanted), "{name}");
        }
        assert!(["main", "a.b::c", "a::", "::", "a<b::c"].iter().all(|n| plain(n).is_none()));
    }

    #[test]
    fn damaged_names_are_refused() {
        for name in ["_Z", "_ZN", "_ZNK6Circle4are", "_ZN9999999999999999999AEv", "?", "??", "?area@Circle", "?a@@YAX", "_ZTV", "??_R0?AV", "?a@?$b@?$c@?$d@", "main"] {
            assert!(decode(name).is_none(), "{name}");
        }
        // Each part repeats the one before it.
        let growing = format!("_Z1f{}", (0..60).map(|i| format!("PFvS{}_S{}_E", i, i)).collect::<String>());
        drop(decode(&growing));
        drop(decode(&"?$".repeat(100_000)));
        drop(decode(&format!("_Z1f{}", "P".repeat(100_000))));
    }
}
