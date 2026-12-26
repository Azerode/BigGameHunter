//! Files that a .NET program keeps inside itself, and those with a list of
//! texts and values: `.resources`, in the format of `ResourceReader`.

use super::tables::{self, number};
use super::Assembly;
use std::collections::BTreeMap;

/// A value of a list of resources.
#[derive(Debug, Clone, PartialEq)]
pub enum Entry<'a> {
    Text(String),
    /// Written for the reader.
    Shown(String),
    /// A file inside the list.
    File(&'a [u8]),
    /// Something else, with the name of its type.
    Other(String),
}

/// Lists of resources by the name of their file, without `.resources`.
pub type Lists<'a> = BTreeMap<String, BTreeMap<String, Entry<'a>>>;

const MAGIC: u64 = 0xbeef_cace;
/// A damaged file can announce more than it has.
const MOST: usize = 100_000;
/// The first number of the types that the file names itself.
const NAMED: usize = 0x40;

/// All the lists of a program.
pub fn lists<'a>(a: &Assembly<'a>) -> Lists<'a> {
    let files = files(a).into_iter();
    files.filter_map(|(name, bytes)| Some((name.strip_suffix(".resources")?.to_string(), list(bytes)?))).collect()
}

/// The files inside a program, with their names.
fn files<'a>(a: &Assembly<'a>) -> Vec<(String, &'a [u8])> {
    let t = &a.tables;
    let Some(start) = a.image.dotnet.and_then(|d| a.image.read_uint(d + 24, 4)).filter(|s| *s != 0) else { return Vec::new() };
    let file = |row: u32| {
        // Those of other files have the place of the file.
        if t.cell(tables::RESOURCE, row, 3) != 0 {
            return None;
        }
        let at = a.image.base + start + u64::from(t.cell(tables::RESOURCE, row, 0));
        let bytes = a.image.bytes_at(at);
        Some((t.text(tables::RESOURCE, row, 2), bytes.get(4..)?.get(..number(bytes, 0, 4) as usize)?))
    };
    (1..=t.count(tables::RESOURCE)).filter_map(file).collect()
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let found = self.bytes.get(self.at..self.at.checked_add(count)?)?;
        self.at += count;
        Some(found)
    }

    fn long(&mut self) -> Option<usize> {
        self.take(4).map(|b| number(b, 0, 4) as usize)
    }

    /// A number with seven bits in each byte.
    fn size(&mut self) -> Option<usize> {
        let mut out = 0;
        for shift in [0, 7, 14, 21, 28] {
            let byte = self.take(1)?[0];
            out |= usize::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Some(out);
            }
        }
        None
    }

    fn text(&mut self) -> Option<String> {
        let size = self.size()?;
        self.take(size).map(|b| String::from_utf8_lossy(b).into_owned())
    }
}

/// Reads a list. What is damaged is left out.
pub fn list(bytes: &[u8]) -> Option<BTreeMap<String, Entry<'_>>> {
    let mut r = Reader { bytes, at: 0 };
    let (magic, _version, skip) = (r.long()?, r.long()?, r.long()?);
    if magic as u64 != MAGIC {
        return None;
    }
    r.take(skip)?;
    let (version, count, types) = (r.long()?, r.long()?, r.long()?);
    if count > MOST || types > MOST {
        return None;
    }
    let types: Vec<String> = (0..types).map_while(|_| r.text()).collect();
    r.at = r.at.next_multiple_of(8);
    r.take(4 * count)?;
    let places: Vec<usize> = (0..count).map_while(|_| r.long()).collect();
    let data = r.long()?;
    let names = r.at;
    let entry = |place: &usize| {
        let mut r = Reader { bytes, at: names.checked_add(*place)? };
        let size = r.size()?;
        let units: Vec<u16> = r.take(size)?.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
        r.at = data.checked_add(r.long()?)?;
        Some((String::from_utf16_lossy(&units), value(&mut r, version, &types)?))
    };
    Some(places.iter().filter_map(entry).collect())
}

fn value<'a>(r: &mut Reader<'a>, version: usize, types: &[String]) -> Option<Entry<'a>> {
    let kind = r.size()?;
    // The first version only has types with a name.
    let kind = if version == 1 {
        match types.get(kind).map(|t| t.split(',').next().unwrap_or_default()) {
            Some("System.String") => 1,
            Some("System.Int32") => 8,
            _ => kind + NAMED,
        }
    } else {
        kind
    };
    Some(match kind {
        1 => Entry::Text(r.text()?),
        2 => Entry::Shown((r.take(1)?[0] != 0).to_string()),
        4 => Entry::Shown(r.take(1)?[0].to_string()),
        6 => Entry::Shown((number(r.take(2)?, 0, 2) as i16).to_string()),
        8 => Entry::Shown((r.long()? as u32 as i32).to_string()),
        10 => Entry::Shown((number(r.take(8)?, 0, 8) as i64).to_string()),
        12 => Entry::Shown(f32::from_bits(r.long()? as u32).to_string()),
        13 => Entry::Shown(f64::from_bits(number(r.take(8)?, 0, 8)).to_string()),
        0x20 | 0x21 => {
            let size = r.long()?;
            Entry::File(r.take(size)?)
        }
        n if n >= NAMED => object(r, types.get(n - NAMED)?.split(',').next()?),
        _ => Entry::Other("value".into()),
    })
}

/// Objects have a format of their own. Only pairs of numbers are read: they
/// come last, before the byte that ends the object.
fn object<'a>(r: &mut Reader<'a>, kind: &str) -> Entry<'a> {
    let other = Entry::Other(kind.rsplit('.').next().unwrap_or(kind).to_string());
    if !["System.Drawing.Point", "System.Drawing.Size"].contains(&kind) {
        return other;
    }
    const END: u8 = 11;
    const FIRST: &[u8] = &[0, 1, 0, 0, 0, 0xff, 0xff, 0xff, 0xff, 1, 0, 0, 0, 0, 0, 0, 0];
    /// The longest names of these types and of their libraries.
    const LONGEST: usize = 400;
    let rest = &r.bytes[r.at.min(r.bytes.len())..];
    if !rest.starts_with(FIRST) {
        return other;
    }
    // The class is followed by the names and types of two fields, then by the
    // number of its library, and by the two values.
    let types = [0, 0, 8, 8];
    let Some(at) = rest.windows(4).take(LONGEST).position(|w| w == types) else { return other };
    let values = at + 4 + 4;
    match rest.get(values..values + 9) {
        Some(v) if v[8] == END => Entry::Shown(format!("{}, {}", number(v, 0, 4) as i32, number(v, 4, 4) as i32)),
        _ => other,
    }
}
