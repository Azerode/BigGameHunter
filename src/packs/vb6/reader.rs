//! Reads the tables of a program without ever trusting them.

use crate::image::Image;
use std::cell::Cell;

/// Values to read at most, so that tables that lead to each other end.
const MAX_READS: u32 = 5_000_000;
/// Longest name accepted.
const MAX_NAME: usize = 255;

pub struct Reader<'a> {
    pub image: &'a Image,
    left: Cell<u32>,
}

impl<'a> Reader<'a> {
    pub fn new(image: &'a Image) -> Reader<'a> {
        Reader { image, left: Cell::new(MAX_READS) }
    }

    fn number(&self, addr: u64, size: u64) -> Option<u64> {
        self.left.set(self.left.get().checked_sub(1)?);
        self.image.read_uint(addr, size)
    }

    pub fn u16(&self, addr: u64) -> Option<u16> {
        self.number(addr, 2).map(|n| n as u16)
    }

    pub fn u32(&self, addr: u64) -> Option<u64> {
        self.number(addr, 4)
    }

    /// An address stored in a table, when it leads somewhere.
    pub fn address(&self, addr: u64) -> Option<u64> {
        self.u32(addr).filter(|a| self.image.section_at(*a).is_some())
    }

    /// The name at an address stored in a table.
    pub fn name(&self, addr: u64) -> Option<String> {
        self.name_at(self.address(addr)?)
    }

    pub fn name_at(&self, addr: u64) -> Option<String> {
        self.left.set(self.left.get().checked_sub(1)?);
        let bytes = self.image.bytes_at(addr);
        let end = bytes.iter().take(MAX_NAME + 1).position(|b| *b == 0)?;
        let name = text(&bytes[..end]);
        (end > 0 && !name.contains(char::is_control)).then_some(name)
    }
}

/// Text in the code page of Western Windows, the usual one.
pub fn text(bytes: &[u8]) -> String {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š',
        '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
    ];
    bytes.iter().map(|&b| if (0x80..0xa0).contains(&b) { HIGH[usize::from(b) - 0x80] } else { char::from(b) }).collect()
}

/// Text between quotes, on one line.
pub fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '"' | '\\' => out.extend(['\\', c]),
            c if c.is_control() => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out + "\""
}
