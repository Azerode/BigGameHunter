//! What some languages know about the objects of a program: their classes, the
//! place of each member in the tables that the code calls through, and what the
//! functions of their runtime do for the source. A language pack fills it in.

use crate::ctype::{CType, Prototype};
use crate::image::Image;
use std::collections::BTreeMap;

/// Type of a value that can be of any type. It takes four words.
pub const VARIANT: &str = "variant";
/// Bytes that it takes when it is passed itself, not its address.
pub const VARIANT_SIZE: u8 = 16;

/// What a function of the runtime does, for the reader of the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Meaning {
    /// Nothing that the source has.
    Nothing,
    /// Releases the values at the addresses that it receives. The first parameter
    /// can tell how many there are.
    Free { list: bool },
    /// Puts the parameter `value` where the parameter `to` leads.
    Store { to: usize, value: usize, variant: bool },
    /// Puts its result where a parameter leads.
    Into { to: usize, variant: bool },
    /// The result is this parameter itself.
    Keep(usize),
    /// The result is the first parameter, seen through the interface whose
    /// identifier comes next.
    Convert,
    /// The result is a new object. The first parameter describes its class.
    New,
    /// The same, kept where the second parameter leads. A variable that always
    /// has an object gets it at its first use.
    Create,
    /// An operator of the source, whose two sides are the last parameters, the
    /// second one first. It has the usual name of the function without a symbol.
    /// The first parameter can be the place of the result.
    Operate { symbol: &'static str },
    /// Calls or reads a member of the object at this position. Its name comes
    /// next, then how many values follow. The parameter before gets the result.
    Call(usize),
    /// Changes such a member.
    Put(usize),
    /// Reads the element of an array, into the first parameter.
    Index,
    /// Tells the owner of the first parameter about the event with the number
    /// that comes next, and then how many values follow.
    Raise,
}

impl Meaning {
    /// Whether the last parameter tells how many variants follow.
    pub fn has_values(self) -> bool {
        matches!(self, Meaning::Call(_) | Meaning::Index | Meaning::Raise)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Get,
    Put,
    Call,
    /// A property of the language itself, read without naming an object.
    Name,
    /// The same for a method.
    Function,
    /// Makes an object of the class with that name.
    New,
    /// Tells the owner of the object about an event.
    Raise,
    /// An operator between two values.
    Operator,
}

/// A property or a method.
#[derive(Debug, Clone, PartialEq)]
pub struct Member {
    /// Empty for the element of an array.
    pub name: String,
    pub action: Action,
    /// After the object itself.
    pub params: Vec<CType>,
    /// Written through an address that comes after the other parameters.
    pub result: Option<CType>,
    /// The result comes back in a register, and no error can happen.
    pub direct: bool,
    /// The function of the program behind it.
    pub function: Option<u64>,
}

impl Member {
    pub fn get(name: &str, index: Vec<CType>, t: CType) -> Member {
        Member { name: name.to_string(), action: Action::Get, params: index, result: Some(t), direct: false, function: None }
    }

    pub fn put(name: &str, mut index: Vec<CType>, t: CType) -> Member {
        index.push(t);
        Member { name: name.to_string(), action: Action::Put, params: index, result: None, direct: false, function: None }
    }

    /// Words that a call puts on the stack, with the object itself.
    pub fn slots(&self, word: u8) -> usize {
        let result = usize::from(!self.direct && self.result.is_some());
        1 + self.params.iter().map(|t| words(t, word)).sum::<usize>() + result
    }

    /// The function behind the member, as the code calls it.
    pub fn prototype(&self, class: &str) -> Prototype {
        let mut params = vec![reference(class)];
        params.extend(self.params.iter().cloned());
        let result = match &self.result {
            Some(t) if self.direct => t.clone(),
            Some(t) => {
                params.push(t.clone().pointer());
                CType::Int(4, true)
            }
            None => CType::Int(4, true),
        };
        Prototype { name: self.name.clone(), result, params, variadic: false }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Class {
    pub name: String,
    /// By their place in the table of the object.
    pub members: BTreeMap<u32, Member>,
    /// By the number that the code uses when it only knows the object when it
    /// runs.
    pub numbers: BTreeMap<i32, Member>,
    /// Variables with a name, by their distance from the start of an object.
    pub fields: BTreeMap<i64, (String, CType)>,
}

/// A function of the author, as the program describes it.
#[derive(Debug, Clone, Default)]
pub struct Described {
    /// Nothing else is given to the function.
    pub complete: bool,
    /// Class of the object that it belongs to.
    pub class: Option<usize>,
    /// Names and types of the parameters, after the object itself. The last one
    /// can be the place of the result.
    pub params: Vec<(String, CType)>,
}

#[derive(Debug, Clone, Default)]
pub struct Objects {
    pub classes: Vec<Class>,
    /// Classes by the identifier of their interface.
    pub identifiers: BTreeMap<[u8; 16], usize>,
    /// Classes of the project by the address of what describes them.
    pub descriptions: BTreeMap<u64, usize>,
    pub functions: BTreeMap<u64, Described>,
    /// Classes of libraries by their full name, such as `Library.Class`.
    pub kinds: BTreeMap<String, usize>,
    /// Members that have the same number in all the classes that have them: their
    /// name, and whether they are methods.
    pub shared: BTreeMap<i32, (&'static str, bool)>,
    /// The class whose members the source uses without naming an object.
    pub unnamed: Option<usize>,
}

/// Words that a parameter of a type takes on the stack.
fn words(t: &CType, word: u8) -> usize {
    let size = if is_variant(t) { VARIANT_SIZE } else { t.size(word) };
    usize::from(size.div_ceil(word))
}

pub fn variant() -> CType {
    CType::Value(VARIANT.into())
}

pub fn is_variant(t: &CType) -> bool {
    matches!(t, CType::Value(name) if name == VARIANT)
}

/// Type of a variable that holds an object.
pub fn reference(class: &str) -> CType {
    CType::Named(class.to_string()).pointer()
}

impl Objects {
    pub fn named(&self, name: &str) -> Option<usize> {
        self.classes.iter().position(|c| c.name == name)
    }

    /// Type of a variable that holds an object of a class.
    pub fn reference(&self, class: usize) -> CType {
        reference(&self.classes[class].name)
    }

    /// The member at a place in the table of a class. All of them start with the
    /// same three.
    pub fn member(&self, class: usize, place: u32) -> Option<Member> {
        let counts = |name: &str| Member { name: name.to_string(), action: Action::Call, params: Vec::new(), result: None, direct: false, function: None };
        match place {
            4 => Some(counts("AddRef")),
            8 => Some(counts("Release")),
            _ => self.classes[class].members.get(&place).cloned(),
        }
    }

    /// The class behind the type of a value.
    pub fn of_type(&self, t: &CType) -> Option<usize> {
        match t {
            CType::Pointer(t) => match &**t {
                CType::Named(name) => self.named(name),
                _ => None,
            },
            _ => None,
        }
    }

    /// The class whose interface has its identifier at an address.
    pub fn identified(&self, image: &Image, addr: u64) -> Option<usize> {
        let id: [u8; 16] = image.bytes_at(addr).first_chunk().copied()?;
        self.identifiers.get(&id).copied()
    }

    /// The class of what a description creates: one of the project, or one of a
    /// library, with the address of its interface.
    pub fn described(&self, image: &Image, addr: u64) -> Option<usize> {
        let own = self.descriptions.get(&addr).copied();
        own.or_else(|| self.identified(image, image.read_uint(addr + 8, 4)?))
    }
}
