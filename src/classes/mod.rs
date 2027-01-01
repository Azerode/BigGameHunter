//! The classes of a program: their tables of methods, their inheritance, and
//! the functions that belong to them. A language pack reads what the program
//! says about its classes. The rest is found in the code.

pub mod flow;
pub mod groups;
pub mod library;
mod methods;
pub mod shapes;
pub mod structs;
pub mod text;
pub(crate) mod trace;

pub use methods::{complete, find_methods};
pub use shapes::Shapes;

use crate::image::Image;
use flow::Flow;
use crate::packs::LanguagePack;
use std::collections::{BTreeMap, HashSet};

/// Limits that keep damaged or hostile files from taking all the memory.
pub const MOST_CLASSES: usize = 100_000;
pub const MOST_SLOTS: usize = 10_000;
/// Abstract methods in a row, when they are zeros.
pub const MOST_ZEROS: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Slot {
    Code(u64),
    /// A function of another library.
    Import(String),
    /// Classes based on this one must have this method.
    Abstract,
    Empty,
}

/// Addresses of functions, that objects of a class lead to.
#[derive(Debug, Clone, Default)]
pub struct Table {
    /// The first function, which is what objects have. Zero when the program does
    /// not have the table, and only classes based on this one show it.
    pub address: u64,
    /// Where an object has the address of this table.
    pub offset: i64,
    pub slots: Vec<Slot>,
}

#[derive(Debug, Clone)]
pub struct Base {
    /// Position in the list of classes.
    pub class: usize,
    /// Where its part starts in an object, when that is fixed.
    pub offset: Option<i64>,
    pub shared: bool,
    pub public: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Class {
    /// As its author wrote it.
    pub name: String,
    /// As it is in the names of its methods.
    pub short: String,
    /// Where the program describes it.
    pub described: Option<u64>,
    /// The first one is that of the start of the object.
    pub tables: Vec<Table>,
    /// Other tables, one of which can be the true one. Objects have the others
    /// while their bases are created.
    pub copies: Vec<Vec<Table>>,
    pub bases: Vec<Base>,
    /// Defined in another library.
    pub elsewhere: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Constructor,
    /// Destroys the object, but leaves its memory.
    Destructor,
    /// Destroys the object, then gives its memory back.
    Deleter,
    Method,
    /// Moves to another part of the object, then goes to the real method.
    Step,
}

/// A function of a class.
#[derive(Debug, Clone)]
pub struct Method {
    pub class: usize,
    pub kind: Kind,
    /// Without the class, as in `method_2`.
    pub label: String,
}

#[derive(Debug, Clone, Default)]
pub struct Classes {
    pub list: Vec<Class>,
    /// Names of the words that come before the methods in each table.
    pub words: &'static [&'static str],
    /// Names of the methods that all the classes have, just after.
    pub first: &'static [&'static str],
    /// By address of the function.
    pub methods: BTreeMap<u64, Method>,
    /// The class and the position of each table, by address.
    pub places: BTreeMap<u64, (usize, usize)>,
    /// How the source writes the objects.
    pub shapes: Shapes,
    /// What the code does with the objects.
    pub flow: Flow,
}

impl Classes {
    /// What the program says about its classes.
    pub fn described(pack: &dyn LanguagePack, image: &Image) -> Classes {
        let mut list = pack.classes(image);
        list.truncate(MOST_CLASSES);
        let count = list.len();
        for c in &mut list {
            c.bases.retain(|b| b.class < count);
        }
        Classes { list, words: pack.table_words(), first: pack.first_methods(), ..Classes::default() }
    }

    /// Compilers leave out the tables of classes without any object of their own.
    /// Those of the classes based on them show how many methods they have.
    pub fn add_missing_tables(&mut self) {
        /// Bases can be based on others that have no table either.
        const LEVELS: usize = 5;
        for _ in 0..LEVELS {
            let mut counts: BTreeMap<usize, usize> = BTreeMap::new();
            for c in &self.list {
                for b in c.bases.iter().filter(|b| self.list[b.class].tables.is_empty()) {
                    let Some(t) = c.tables.iter().find(|t| Some(t.offset) == b.offset) else { continue };
                    let count = counts.entry(b.class).or_insert(usize::MAX);
                    *count = (*count).min(t.slots.len());
                }
            }
            if counts.is_empty() {
                break;
            }
            for (class, count) in counts {
                self.list[class].tables.push(Table { address: 0, offset: 0, slots: vec![Slot::Empty; count] });
            }
        }
    }

    /// The name of a position of the tables that is the same in all the classes.
    pub fn common_name(&self, position: usize) -> Option<&'static str> {
        self.words.iter().chain(self.first).nth(position).copied()
    }

    /// The functions that the tables lead to.
    pub fn functions(&self) -> impl Iterator<Item = u64> + '_ {
        let slots = self.list.iter().flat_map(|c| &c.tables).flat_map(|t| &t.slots);
        slots.filter_map(|s| if let Slot::Code(a) = s { Some(*a) } else { None })
    }

    /// The whole name of a method that has no symbol.
    pub fn title(&self, m: &Method) -> String {
        let class = &self.list[m.class];
        let last = class.short.rsplit('_').next().unwrap_or_default();
        let own = if class.described.is_some() && class.name.ends_with(last) { last } else { &class.short };
        match m.kind {
            Kind::Constructor => format!("{}::{own}(), which creates an object", class.name),
            Kind::Destructor => format!("{}::~{own}(), which destroys an object", class.name),
            Kind::Deleter => format!("{}::~{own}(), then gives the memory of the object back", class.name),
            Kind::Method => format!("{}::{}, a virtual method", class.name, m.label),
            Kind::Step => format!("{}::{}, for an object known by one of its other bases", class.name, m.label.trim_end_matches("_step")),
        }
    }

    /// The class and the position of each table, by address.
    pub fn tables(&self) -> BTreeMap<u64, (usize, usize)> {
        let all = self.list.iter().enumerate().flat_map(|(c, class)| class.tables.iter().enumerate().map(move |(t, table)| (table.address, (c, t))));
        all.filter(|t| t.0 != 0).collect()
    }

    /// The table of methods at an address.
    pub fn table(&self, address: u64) -> Option<&Table> {
        self.places.get(&address).map(|(class, table)| &self.list[*class].tables[*table])
    }

    /// All the classes that a class is based on, the nearest first.
    pub fn ancestors(&self, class: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let mut seen = HashSet::from([class]);
        let mut level = vec![class];
        while !level.is_empty() {
            let bases = level.iter().flat_map(|c| &self.list[*c].bases).map(|b| b.class);
            level = bases.filter(|b| seen.insert(*b)).collect();
            out.extend(&level);
        }
        out
    }

    /// The nearest class that starts the objects of both classes.
    pub fn common(&self, a: usize, b: usize) -> Option<usize> {
        let (first, second) = (self.starts(a), self.starts(b));
        first.into_iter().find(|c| second.contains(c))
    }

    /// The classes whose objects can start at the same address, itself first.
    fn starts(&self, class: usize) -> Vec<usize> {
        let mut out = vec![class];
        let mut at = 0;
        while at < out.len() {
            let bases = self.list[out[at]].bases.iter().filter(|b| b.offset == Some(0) && !b.shared);
            let new: Vec<usize> = bases.map(|b| b.class).filter(|b| !out.contains(b)).collect();
            out.extend(new);
            at += 1;
        }
        out
    }

    /// The class that first had a method: the one at `position` of the table
    /// `offset` bytes after the start of `class`.
    pub fn origin(&self, class: usize, offset: i64, position: usize) -> (usize, i64) {
        let mut at = (class, offset);
        // Damaged files can have classes based on themselves.
        for _ in 0..100 {
            match self.parent(at.0, at.1, position) {
                Some(next) => at = next,
                None => break,
            }
        }
        at
    }

    /// One step of `origin`.
    fn parent(&self, class: usize, offset: i64, position: usize) -> Option<(usize, i64)> {
        let has = |c: usize, offset: i64| self.list[c].tables.iter().any(|t| t.offset == offset && t.slots.len() > position);
        let bases = &self.list[class].bases;
        let placed = bases.iter().filter_map(|b| Some((b.class, offset - b.offset?)));
        // A table for another part of the object is that of a base, even when the
        // program has no object of this base alone.
        let same = |c: usize, at: i64| has(c, at) || offset > 0 && at == 0 && self.list[c].tables.is_empty();
        let found = placed.filter(|(c, at)| *at >= 0 && same(*c, *at)).min_by_key(|b| b.1);
        found.or_else(|| {
            // The place of a shared base changes with the class of the object.
            let shared = self.ancestors(class).into_iter().filter(|a| self.is_shared(class, *a) && has(*a, 0));
            let mut shared = shared.filter(|_| offset != 0);
            shared.next().filter(|_| shared.next().is_none()).map(|c| (c, 0))
        })
    }

    fn is_shared(&self, class: usize, base: usize) -> bool {
        std::iter::once(class).chain(self.ancestors(class)).any(|c| self.list[c].bases.iter().any(|b| b.shared && b.class == base))
    }
}
