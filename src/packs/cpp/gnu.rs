//! Classes as GCC and Clang describe them, on Linux and with MinGW. Each class
//! has a description, made of its name and of its bases, and tables of methods
//! that start with the address of this description.

use super::itanium::decode_type;
use super::{named, places, slots, text, CppPack};
use crate::classes::{Base, Class, Slot, Table};
use crate::image::Image;
use crate::packs::LanguagePack;
use std::collections::{BTreeMap, HashMap, HashSet};

/// How a description goes on after the name of the class.
#[derive(Clone, Copy, PartialEq)]
enum Form {
    /// Without a base.
    Alone,
    /// One base, at the start of the object.
    One,
    /// A list of bases.
    Many,
}

/// Classes of the runtime that descriptions are objects of.
const FORMS: &[(&str, Form)] = &[
    ("N10__cxxabiv117__class_type_infoE", Form::Alone),
    ("N10__cxxabiv120__si_class_type_infoE", Form::One),
    ("N10__cxxabiv121__vmi_class_type_infoE", Form::Many),
];

/// Whether the program has descriptions of this format.
pub fn has_classes(image: &Image) -> bool {
    let known = |name: &str| form(name).is_some();
    image.imports.values().any(|i| known(&i.name)) || image.symbols.iter().chain(&image.exports).any(|s| known(&s.name)) || !names(image).is_empty()
}

/// Whether the program has something of this format, even without classes that
/// describe themselves.
pub fn made(image: &Image) -> bool {
    let known = |name: &str| ["_Z", "__Z", "__gxx_personality", "___gxx_personality"].iter().any(|start| name.starts_with(start));
    image.imports.values().any(|i| known(&i.name)) || has_classes(image)
}

fn form(symbol: &str) -> Option<Form> {
    let name = symbol.trim_start_matches('_').strip_prefix("ZTV")?;
    FORMS.iter().find(|f| f.0 == name).map(|f| f.1)
}

/// Where the names of the three classes of the runtime are, when the runtime is
/// in the program.
fn names(image: &Image) -> Vec<(u64, Form)> {
    let mut out = Vec::new();
    for s in image.sections.iter().filter(|s| !s.exec) {
        let mut at = 0;
        while let Some(found) = find(&s.data[at..], b"N10__cxxabiv1") {
            let addr = s.addr + (at + found) as u64;
            out.extend(FORMS.iter().find(|f| text(image, addr) == Some(f.0)).map(|f| (addr, f.1)));
            at += found + 1;
        }
    }
    out
}

pub fn find(data: &[u8], wanted: &[u8]) -> Option<usize> {
    let first = *wanted.first()?;
    let mut at = 0;
    loop {
        at += data.get(at..)?.iter().position(|b| *b == first)?;
        if data[at..].starts_with(wanted) {
            return Some(at);
        }
        at += 1;
    }
}

struct Reader<'a> {
    image: &'a Image,
    word: u64,
    symbols: HashMap<u64, &'a str>,
    /// Abstract methods can be zeros in the tables.
    zeros: bool,
}

impl<'a> Reader<'a> {
    fn new(image: &'a Image) -> Self {
        let all = image.exports.iter().chain(&image.symbols);
        Reader {
            image,
            word: image.abi.word().into(),
            symbols: all.map(|s| (s.addr, s.name.as_str())).collect(),
            zeros: CppPack.abstract_as_zero(image),
        }
    }

    fn read(&self, at: u64) -> Option<u64> {
        self.image.read_uint(at, self.word)
    }

    fn signed(&self, at: u64) -> Option<i64> {
        self.read(at).map(|v| if self.word == 4 { i64::from(v as u32 as i32) } else { v as i64 })
    }

    /// Where the descriptions are, and their form.
    fn descriptions(&self) -> BTreeMap<u64, Form> {
        let (image, word) = (self.image, self.word);
        let mut out = BTreeMap::new();
        // The loader of the system fills these places.
        out.extend(image.imports.iter().filter_map(|(at, i)| Some((*at, form(&i.name)?))));
        // What descriptions start with: the address of a table, after its first
        // two words. Windows programs made with MinGW point to the import.
        let mut tables: HashMap<u64, Form> = HashMap::new();
        tables.extend(out.iter().map(|(at, f)| (at + 2 * word, *f)));
        tables.extend(self.symbols.iter().filter_map(|(at, n)| Some((at + 2 * word, form(n)?))));
        // Without symbols, the runtime also describes its own classes.
        let names: HashMap<u64, Form> = names(image).into_iter().collect();
        let own: HashMap<u64, Form> = places(image, &|v| names.contains_key(&v), word as usize).map(|(at, v)| (at.wrapping_sub(word), names[&v])).collect();
        tables.extend(places(image, &|v| own.contains_key(&v), word as usize).filter(|(at, _)| self.read(at.wrapping_sub(word)) == Some(0)).map(|(at, v)| (at + word, own[&v])));
        out.extend(places(image, &|v| tables.contains_key(&v), word as usize).map(|(at, v)| (at, tables[&v])));
        out.retain(|at, _| self.name(*at).is_some());
        out
    }

    fn name(&self, description: u64) -> Option<Class> {
        let name = text(self.image, self.read(description + self.word)?)?;
        // Other types than classes have a description too.
        let class = decode_type(name).filter(|_| name.trim_start_matches('*').starts_with(|c: char| c.is_ascii_digit() || c == 'N' || c == 'S' || c == 'Z'))?;
        Some(Class { described: Some(description), ..named(&class) })
    }
}

pub fn classes(image: &Image) -> Vec<Class> {
    let r = Reader::new(image);
    let found = r.descriptions();
    let mut list: Vec<Class> = Vec::new();
    let mut known: HashMap<u64, usize> = HashMap::new();
    for at in found.keys() {
        if let Some(c) = r.name(*at) {
            known.insert(*at, list.len());
            list.push(c);
        }
    }
    let mut outside: HashMap<&str, usize> = HashMap::new();
    let mut shared_places: Vec<(usize, usize, i64)> = Vec::new();
    for (&at, &form) in &found {
        let mut base = |place: u64, list: &mut Vec<Class>| {
            // A base of another library only has a name.
            let value = r.read(place)?;
            if let Some(c) = known.get(&value) {
                return Some(*c);
            }
            let import = image.imports.get(&place).or_else(|| image.imports.get(&value)).map(|i| i.name.as_str());
            let symbol = import.or_else(|| r.symbols.get(&value).copied())?;
            if let Some(c) = outside.get(symbol) {
                return Some(*c);
            }
            let class = decode_type(symbol.trim_start_matches('_').strip_prefix("ZTI")?)?;
            outside.insert(symbol, list.len());
            list.push(Class { elsewhere: true, ..named(&class) });
            Some(list.len() - 1)
        };
        let list_at = at + 2 * r.word;
        let class = known[&at];
        match form {
            Form::Alone => {}
            Form::One => {
                let found = base(list_at, &mut list);
                list[class].bases.extend(found.map(|class| Base { class, offset: Some(0), shared: false, public: true }));
            }
            Form::Many => {
                let count = image.read_uint(list_at + 4, 4).unwrap_or(0).min(1000);
                for i in 0..count {
                    let place = list_at + 8 + 2 * i * r.word;
                    let (Some(b), Some(flags)) = (base(place, &mut list), r.signed(place + r.word)) else { break };
                    let shared = flags & 1 != 0;
                    if shared {
                        shared_places.push((class, list[class].bases.len(), flags >> 8));
                    }
                    list[class].bases.push(Base { class: b, offset: (!shared).then_some(flags >> 8), shared, public: flags & 2 != 0 });
                }
            }
        }
    }
    tables(&r, &known, &mut list);
    // The tables of a class tell where its shared bases are.
    for (class, base, place) in shared_places {
        let table = list[class].tables.first().map(|t| t.address);
        list[class].bases[base].offset = table.and_then(|t| r.signed(t.wrapping_add(place as u64))).filter(|o| (0..1 << 24).contains(o));
    }
    list
}

/// Finds the tables of methods: the distance to the start of the object, the
/// description of the class, then the functions.
fn tables(r: &Reader, known: &HashMap<u64, usize>, list: &mut Vec<Class>) {
    let word = r.word;
    let headers: Vec<(u64, u64)> = places(r.image, &|v| known.contains_key(&v), word as usize).collect();
    let is_header: HashSet<u64> = headers.iter().map(|h| h.0).collect();
    // The two words before a table are not methods of the one before it.
    let ends = |place: u64| is_header.contains(&(place + word)) || is_header.contains(&place) || r.symbols.get(&place).is_some_and(|n| n.starts_with("_ZT"));
    // While the bases of an object are created, it has other tables, that say
    // the same. Their symbol tells.
    let named: BTreeMap<u64, bool> = r.symbols.iter().filter(|s| s.1.contains("ZTC") || s.1.contains("ZTV")).map(|s| (*s.0, s.1.contains("ZTC"))).collect();
    let mut groups: Vec<Vec<Vec<Table>>> = vec![Vec::new(); list.len()];
    for (at, value) in headers {
        let class = known[&value];
        let Some(offset) = r.signed(at.wrapping_sub(word)).filter(|o| (-(1 << 24)..=0).contains(o)) else { continue };
        let table = Table { address: at + word, offset: -offset, slots: slots(r.image, at + word, r.zeros, &ends) };
        if offset == 0 {
            groups[class].push(vec![table]);
        } else if let Some(group) = groups[class].last_mut() {
            group.push(table);
        }
    }
    for (class, mut all) in list.iter_mut().zip(groups) {
        let shared = class.bases.iter().any(|b| b.shared);
        all.iter_mut().for_each(|g| g.retain(|t| shared || !t.slots.is_empty()));
        all.retain(|g| !g.is_empty());
        let temporary = |g: &Vec<Table>| named.range(..=g[0].address).next_back().is_some_and(|n| *n.1);
        all.sort_by_key(temporary);
        let mut all = all.into_iter();
        class.tables = all.next().unwrap_or_default();
        class.copies = all.collect();
    }
    undescribed(r, list);
}

/// Without descriptions, some programs still have the names of their tables.
fn undescribed(r: &Reader, list: &mut Vec<Class>) {
    let mut named_tables: Vec<(u64, &str)> = r.symbols.iter().filter(|s| s.1.trim_start_matches('_').starts_with("ZTV")).map(|s| (*s.0, *s.1)).collect();
    named_tables.sort_unstable();
    for (at, symbol) in named_tables {
        if r.read(at) != Some(0) || r.read(at + r.word) != Some(0) || r.image.imports.contains_key(&(at + r.word)) {
            continue;
        }
        let Some(class) = decode_type(&symbol.trim_start_matches('_')[3..]) else { continue };
        let address = at + 2 * r.word;
        let slots = slots(r.image, address, r.zeros, &|place| r.symbols.get(&place).is_some_and(|n| n.contains("_ZT")));
        if slots.iter().any(|s| !matches!(s, Slot::Empty)) {
            list.push(Class { tables: vec![Table { address, offset: 0, slots }], ..named(&class) });
        }
    }
}
