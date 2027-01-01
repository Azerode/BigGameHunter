//! The named values that the functions of Windows and Linux receive and give
//! back, such as `GENERIC_READ`.

use crate::ctype::{CType, Prototype};
use crate::image::{Format, Image};
use crate::symbols::NamedValues;
use std::collections::HashMap;
use std::sync::OnceLock;

/// Written by `tools/constants.py`.
const TEXT: &str = include_str!("constants.txt");

#[derive(Default)]
struct Table {
    /// By system and name, such as `windows.access`.
    lists: HashMap<String, NamedValues>,
    /// By system and function, what it receives: the position, from 1, and the
    /// list. Zero is what it gives back.
    uses: HashMap<&'static str, HashMap<&'static str, Vec<(usize, String)>>>,
}

fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(read)
}

fn read() -> Table {
    let mut out = Table::default();
    let mut system = "";
    for line in TEXT.lines().skip(1) {
        if let Some(name) = line.strip_prefix("# ") {
            system = name;
            continue;
        }
        let (is_list, line) = line.strip_prefix("= ").map_or((false, line), |l| (true, l));
        let mut words = line.split(' ');
        let name = words.next().unwrap_or_default();
        if is_list {
            let values = words.filter_map(|w| w.split_once('=')).filter_map(|(n, v)| Some((n.to_string(), u64::from_str_radix(v, 16).ok()?)));
            let list = NamedValues::with(values.collect(), (4, false), name.ends_with('|'));
            out.lists.insert(format!("{system}.{}", name.trim_end_matches('|')), list);
        } else {
            let places = words.filter_map(|w| match w.strip_prefix('=') {
                Some(list) => Some((0, list)),
                None => w.split_once(':').and_then(|(n, list)| Some((n.parse().ok()?, list))),
            });
            let places = places.map(|(n, list)| (n, format!("{system}.{list}"))).collect();
            out.uses.entry(system).or_default().insert(name, places);
        }
    }
    out
}

fn system(format: Format) -> &'static str {
    match format {
        Format::Pe => "windows",
        Format::Elf => "linux",
    }
}

fn uses(name: &str, image: &Image) -> &'static [(usize, String)] {
    table().uses.get(system(image.format)).and_then(|u| u.get(name)).map_or(&[], |u| u)
}

/// A list, from the name of a type: `unsigned int:windows.access`.
pub fn list(name: &str) -> Option<&'static NamedValues> {
    table().lists.get(name.split_once(':')?.1)
}

/// Says which parameters of a function have values with a name.
pub fn apply(p: &mut Prototype, image: &Image) {
    for (place, list) in uses(&p.name, image) {
        let t = match place.checked_sub(1) {
            Some(i) => p.params.get_mut(i),
            None => Some(&mut p.result),
        };
        if let Some(t) = t {
            if let CType::Int(4, signed) = *t {
                *t = CType::Listed(format!("{}:{list}", t.name()), 4, signed);
            }
        }
    }
}

/// The name of a value that a function receives as an address, such as
/// `HKEY_LOCAL_MACHINE`. `parameter` counts from 0.
pub fn address(function: &str, parameter: usize, value: u64, image: &Image) -> Option<&'static str> {
    let (_, list) = uses(function, image).iter().find(|u| u.0 == parameter + 1)?;
    table().lists[list].name(short(value)?)
}

/// A field of a structure, whose values have names.
pub fn field(structure: &str, field: &str, size: u8, signed: bool, format: Format) -> Option<CType> {
    let place = format!("{}.{field}", structure.replace(' ', "~"));
    let (_, list) = table().uses[system(format)].get(place.as_str())?.first()?;
    Some(CType::Listed(format!("{}:{list}", CType::Int(size, signed).name()), size, signed))
}

/// The same number on every system: 64-bit programs repeat its sign.
fn short(value: u64) -> Option<u64> {
    let short = value as u32;
    (value == u64::from(short) || value == short as i32 as u64).then_some(short.into())
}

/// The roots of the registry, wherever they are.
pub fn handle(value: u64, image: &Image) -> Option<&'static str> {
    table().lists["windows.roots"].name(short(value).filter(|_| image.format == Format::Pe)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_use_has_its_list() {
        let table = table();
        assert!(table.lists.len() > 90 && table.uses["windows"].len() > 250 && table.uses["linux"].len() > 50);
        for (function, places) in table.uses.values().flatten() {
            assert!(places.iter().all(|(_, list)| table.lists.contains_key(list)), "{function:?}");
        }
    }

    #[test]
    fn bits_have_their_names() {
        let names = |list: &str, value| table().lists[list].bits(value).map(|n| n.join(" | "));
        assert_eq!(names("windows.access", 0xc000_0000).as_deref(), Some("GENERIC_READ | GENERIC_WRITE"));
        assert_eq!(names("windows.box", 0x34).as_deref(), Some("MB_YESNO | MB_ICONWARNING"));
        assert_eq!(names("windows.style", 0x10cf_0000).as_deref(), Some("WS_OVERLAPPEDWINDOW | WS_VISIBLE"));
        assert_eq!(names("linux.open", 0x241).as_deref(), Some("O_WRONLY | O_CREAT | O_TRUNC"));
        assert_eq!(names("windows.share", 0x10), None);
        // Not a list of bits.
        assert_eq!(names("windows.show", 13), None);
    }
}
