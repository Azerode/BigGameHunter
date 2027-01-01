//! The tables that describe classes. Each one has twelve words, among them the
//! size of an object, the class that this one is based on and its name, then
//! the addresses of the virtual methods. Objects start with its address.

use crate::classes::{Base, Class, Slot, Table, MOST_CLASSES, MOST_SLOTS};
use crate::image::Image;
use std::collections::HashMap;

/// The words before the methods.
pub const WORDS: [&str; 12] = [
    "size", "size_negated", "parent", "name", "message_methods", "published_methods", "published_fields", "type", "init", "automated", "interfaces", "text_methods",
];

/// The methods that all classes have, since they are all based on the same one.
pub const METHODS: [&str; 13] = [
    "destroy", "newinstance", "freeinstance", "safecallexception", "defaulthandler", "afterconstruction", "beforedestruction", "defaulthandlerstr", "dispatch", "dispatchstr",
    "equals", "gethashcode", "tostring",
];

const PARENT: u64 = 2;
const NAME: u64 = 3;
const TYPE: u64 = 7;

/// Largest object.
const LARGEST: u64 = 1 << 24;

/// The kind of type that a class is, in the descriptions of types.
const CLASS: u8 = 15;

/// One class, as its table tells.
pub struct Described {
    pub address: u64,
    /// The table of the class that it is based on.
    parent: Option<u64>,
    pub name: String,
    /// The unit, or the program, when the description of the type tells it.
    pub unit: Option<String>,
    /// Addresses of the methods.
    pub methods: Vec<u64>,
}

struct Reader<'a> {
    image: &'a Image,
    word: u64,
}

impl Reader<'_> {
    fn read(&self, at: u64) -> Option<u64> {
        self.image.read_uint(at, self.word)
    }

    /// A name, which starts with its length.
    fn name(&self, at: u64) -> Option<String> {
        let length = self.image.read_uint(at, 1)?;
        let bytes: Vec<u8> = (1..=length).map(|i| Some(self.image.read_uint(at.checked_add(i)?, 1)? as u8)).collect::<Option<_>>()?;
        let fine = bytes.first().is_some_and(|b| !b.is_ascii_digit()) && bytes.iter().all(|b| b.is_ascii_alphanumeric() || b"_$<>,.#".contains(b));
        String::from_utf8(bytes).ok().filter(|_| fine)
    }

    /// The name of the unit, in the description of the type of a class: its
    /// kind, its name, its table, the type it is based on, and a count.
    fn unit(&self, table: u64) -> Option<String> {
        let at = self.read(table.wrapping_add(TYPE * self.word)).filter(|a| *a != 0)?;
        (self.image.read_uint(at, 1)? == CLASS.into()).then_some(())?;
        let end = at.checked_add(2 + self.image.read_uint(at.checked_add(1)?, 1)?)?;
        // Only some processors need the addresses to be aligned.
        let own = [Some(end), end.checked_next_multiple_of(self.word)].into_iter().flatten().find(|a| self.read(*a) == Some(table))?;
        self.name(own.wrapping_add(2 * self.word + 2))
    }

    fn class(&self, at: u64) -> Option<Described> {
        let size = self.read(at)?;
        let negated = size.wrapping_neg() & (u64::MAX >> (64 - 8 * self.word));
        if size < self.word || size > LARGEST || self.read(at.wrapping_add(self.word))? != negated {
            return None;
        }
        // The address of a place that has the address of the other table.
        let parent = match self.read(at.wrapping_add(PARENT * self.word))? {
            0 => None,
            place => Some(self.read(place)?),
        };
        let name = self.name(self.read(at.wrapping_add(NAME * self.word))?)?;
        let places = (WORDS.len() as u64..MOST_SLOTS as u64).map(|i| at.wrapping_add(i * self.word));
        let methods = places.map_while(|p| self.read(p).filter(|a| self.image.is_code(*a))).collect();
        Some(Described { address: at, parent, name, unit: self.unit(at), methods })
    }
}

/// The classes of a program, by address.
pub fn find(image: &Image) -> Vec<Described> {
    let r = Reader { image, word: image.abi.word().into() };
    let mut out = Vec::new();
    for s in image.sections.iter().filter(|s| !s.exec) {
        let first = s.addr.wrapping_neg() % r.word;
        for at in (first..s.data.len() as u64).step_by(r.word as usize) {
            out.extend(r.class(s.addr.wrapping_add(at)));
            if out.len() >= MOST_CLASSES {
                return out;
            }
        }
    }
    // Each one leads to another, up to the one that all are based on.
    let places: HashMap<u64, usize> = out.iter().enumerate().map(|(i, c)| (c.address, i)).collect();
    out.retain(|c| c.parent.is_none_or(|p| places.contains_key(&p)));
    out
}

/// The same for the rest of the application. `is_library` tells for a unit.
pub fn classes(image: &Image, is_library: &dyn Fn(&str) -> bool) -> Vec<Class> {
    let found = find(image);
    let places: HashMap<u64, usize> = found.iter().enumerate().map(|(i, c)| (c.address, i)).collect();
    let class = |c: &Described| {
        // The same names as in the symbols.
        let name = if c.name.bytes().all(|b| b.is_ascii_alphanumeric()) { super::names::plain(&c.name) } else { c.name.to_lowercase() };
        let path: Vec<String> = c.unit.iter().map(|u| u.to_lowercase()).chain([name]).collect();
        let base = c.parent.and_then(|p| places.get(&p)).map(|class| Base { class: *class, offset: Some(0), shared: false, public: true });
        let slots = WORDS.iter().map(|_| Slot::Empty).chain(c.methods.iter().map(|a| Slot::Code(*a))).collect();
        Class {
            name: path.join("."),
            short: crate::model::identifier(&path.join("_")),
            described: None,
            tables: vec![Table { address: c.address, offset: 0, slots }],
            bases: base.into_iter().collect(),
            elsewhere: c.unit.as_deref().is_some_and(is_library),
            ..Class::default()
        }
    };
    found.iter().map(class).collect()
}
