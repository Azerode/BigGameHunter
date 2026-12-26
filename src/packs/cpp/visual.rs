//! Classes as Visual C++ describes them. Just before each table of methods is
//! the address of a locator, that leads to the name of the class and to the
//! list of all its bases. On 64-bit systems, these are distances from the start
//! of the program.

use super::gnu::find;
use super::microsoft::decode_type;
use super::{named, places, slots, text};
use crate::classes::{Base, Class, Table};
use crate::image::{Format, Image};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Whether the program has classes of its own. The runtime has a few in every
/// program, even in those written in C.
pub fn has_classes(image: &Image) -> bool {
    let own = |at: u64| text(image, at).and_then(decode_type).is_some_and(|d| d.full != "type_info" && !d.full.starts_with("std::"));
    names(image, 1000).into_iter().any(own)
}

/// Where the names of classes and structures are.
fn names(image: &Image, most: usize) -> Vec<u64> {
    let mut out = Vec::new();
    if image.format != Format::Pe {
        return out;
    }
    for s in image.sections.iter().filter(|s| !s.exec) {
        let mut at = 0;
        while let Some(found) = find(&s.data[at..], b".?A").filter(|_| out.len() < most) {
            let start = at + found;
            if matches!(s.data.get(start + 3), Some(b'V' | b'U')) {
                out.push(s.addr + start as u64);
            }
            at = start + 1;
        }
    }
    out
}

struct Reader<'a> {
    image: &'a Image,
    word: u64,
    list: Vec<Class>,
    /// Position of each class, by the address of its description.
    known: BTreeMap<u64, usize>,
}

impl Reader<'_> {
    fn number(&self, at: u64) -> Option<u32> {
        self.image.read_uint(at, 4).map(|v| v as u32)
    }

    fn signed(&self, at: u64) -> Option<i64> {
        self.number(at).map(|v| i64::from(v as i32))
    }

    /// An address, as the tables have it.
    fn address(&self, at: u64) -> Option<u64> {
        let value = u64::from(self.number(at)?);
        Some(if self.word == 4 { value } else { self.image.base.wrapping_add(value) })
    }

    /// Reads the bases of a class from the list of all of them, where each one
    /// is followed by its own bases.
    fn hierarchy(&self, class: usize, at: u64) -> Option<Vec<Base>> {
        let count = u64::from(self.number(at + 8)?).min(10_000);
        let array = self.address(at + 12)?;
        let mut out = Vec::new();
        let mut i = 1;
        while i < count {
            let base = self.address(array + 4 * i)?;
            let to = *self.known.get(&self.address(base)?)?;
            let inside = u64::from(self.number(base + 4)?);
            let (place, table) = (self.signed(base + 8)?, self.signed(base + 12)?);
            let flags = self.number(base + 20)?;
            let shared = table != -1;
            if to != class {
                out.push(Base { class: to, offset: (!shared).then_some(place), shared, public: flags & 0xd == 0 });
            }
            i = i.saturating_add(inside).saturating_add(1);
        }
        Some(out)
    }
}

pub fn classes(image: &Image) -> Vec<Class> {
    let word = u64::from(image.abi.word());
    let mut r = Reader { image, word, list: Vec::new(), known: BTreeMap::new() };
    for at in names(image, crate::classes::MOST_CLASSES) {
        let Some(name) = text(image, at).and_then(decode_type) else { continue };
        let described = at - 2 * word;
        r.known.insert(described, r.list.len());
        r.list.push(Class { described: Some(described), ..named(&name) });
    }
    if r.list.is_empty() {
        return r.list;
    }
    let distance = if word == 4 { 0 } else { image.base };
    // Locators have the name of the class after three numbers. So do the
    // descriptions of bases, without what comes next.
    let mut locators: HashMap<u64, (usize, i64)> = HashMap::new();
    let mut hierarchies: BTreeMap<usize, u64> = BTreeMap::new();
    let known = |v: u64| r.known.contains_key(&(v + distance));
    for (at, value) in places(image, &known, 4) {
        let class = r.known[&(value + distance)];
        let start = at.wrapping_sub(12);
        let (Some(sign), Some(offset), Some(list)) = (r.number(start), r.signed(start + 4), r.address(at + 4)) else { continue };
        let itself = word == 4 && sign == 0 || sign == 1 && r.address(at + 8) == Some(start);
        let listed = r.number(list) == Some(0) && r.number(list + 4).is_some_and(|a| a < 8) && r.number(list + 8).is_some_and(|n| (1..10_000).contains(&n));
        if itself && listed && (0..1 << 24).contains(&offset) {
            locators.insert(start, (class, offset));
            hierarchies.insert(class, list);
        }
    }
    // Bases without a table of their own have their list in those of others.
    let mut queue: Vec<u64> = hierarchies.values().copied().collect();
    let mut seen: HashSet<u64> = queue.iter().copied().collect();
    while let Some(list) = queue.pop() {
        let (Some(count), Some(array)) = (r.number(list + 8), r.address(list + 12)) else { continue };
        for i in 0..u64::from(count.min(10_000)) {
            let Some(base) = r.address(array + 4 * i) else { break };
            let (Some(class), Some(flags), Some(own)) = (r.address(base).and_then(|d| r.known.get(&d)), r.number(base + 20), r.address(base + 24)) else { break };
            if flags & 0x40 != 0 && seen.insert(own) {
                hierarchies.entry(*class).or_insert(own);
                queue.push(own);
            }
        }
    }
    for (class, list) in hierarchies {
        r.list[class].bases = r.hierarchy(class, list).unwrap_or_default();
    }
    let headers: Vec<(u64, u64)> = places(image, &|v| locators.contains_key(&v), word as usize).collect();
    let is_header: HashSet<u64> = headers.iter().map(|h| h.0).collect();
    for (at, locator) in headers {
        let (class, offset) = locators[&locator];
        let slots = slots(image, at + word, false, &|place| is_header.contains(&place));
        if !slots.is_empty() {
            r.list[class].tables.push(Table { address: at + word, offset, slots });
        }
    }
    r.list.iter_mut().for_each(|c| c.tables.sort_by_key(|t| t.offset));
    r.list
}
