//! The file that holds signatures.
//!
//! After the first line: processor, format, name of the library, the names used
//! by the signatures in order, each with the part it shares with the one before,
//! and the signatures. Numbers use as few bytes as they need.

use super::{Change, Set, Signature, Target, KINDS};
use crate::image::{err, Arch, Format, LoadError};
use std::collections::BTreeSet;

const MAGIC: &[u8] = b"BigGameHunter signatures 1\n";

fn number(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn text(out: &mut Vec<u8>, text: &str) {
    number(out, text.len() as u64);
    out.extend(text.as_bytes());
}

pub fn encode(set: &Set) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    let arch = match set.target.arch {
        Arch::X86 => 0,
        Arch::X64 => 1,
        _ => 2,
    };
    out.extend([arch, u8::from(set.target.format == Format::Pe)]);
    text(&mut out, &set.library);
    let used = set.signatures.iter().flat_map(|s| s.changes.iter().filter_map(|c| c.to.as_ref()).chain([&s.name]));
    let names: Vec<&String> = used.collect::<BTreeSet<_>>().into_iter().collect();
    number(&mut out, names.len() as u64);
    let mut last = "";
    for n in &names {
        let mut shared = n.bytes().zip(last.bytes()).take_while(|(a, b)| a == b).count().min(127);
        while !n.is_char_boundary(shared) {
            shared -= 1;
        }
        number(&mut out, shared as u64);
        text(&mut out, &n[shared..]);
        last = n;
    }
    let place = |n: &String| names.binary_search(&n).map_or(0, |i| i as u64);
    number(&mut out, set.signatures.len() as u64);
    for s in &set.signatures {
        number(&mut out, place(&s.name));
        number(&mut out, s.length.into());
        out.extend(s.start.to_le_bytes());
        out.extend(s.hash.to_le_bytes());
        number(&mut out, s.changes.len() as u64);
        let mut at = 0;
        for c in &s.changes {
            number(&mut out, u64::from(c.at - at));
            at = c.at;
            let kind = KINDS.iter().position(|k| *k == c.kind).unwrap_or(0) as u8;
            out.extend([kind | u8::from(c.to.is_some()) << 3 | c.field << 4, c.size]);
            if let Some(n) = &c.to {
                number(&mut out, place(n));
            }
        }
    }
    out
}

struct Input<'a>(&'a [u8]);

impl<'a> Input<'a> {
    fn take(&mut self, count: u64) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(usize::try_from(count).ok()?)?;
        self.0 = rest;
        Some(taken)
    }

    fn byte(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    fn number(&mut self) -> Option<u64> {
        let mut value = 0;
        for shift in (0..63).step_by(7) {
            let b = self.byte()?;
            value |= u64::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }

    fn text(&mut self) -> Option<&'a str> {
        let length = self.number()?;
        std::str::from_utf8(self.take(length)?).ok()
    }
}

fn head(input: &mut Input) -> Option<(Target, String)> {
    let arch = [Arch::X86, Arch::X64, Arch::Arm64].get(usize::from(input.byte()?)).copied()?;
    let format = [Format::Elf, Format::Pe].get(usize::from(input.byte()?)).copied()?;
    Some((Target { arch, format }, input.text()?.to_string()))
}

pub fn decode(bytes: &[u8]) -> Result<Set, LoadError> {
    let unpacked = crate::symbols::zlib(bytes, 64 << 20);
    let bytes = unpacked.as_deref().unwrap_or(bytes);
    let Some(rest) = bytes.strip_prefix(MAGIC) else {
        return err("this is not a signature file, or it was made for another version");
    };
    contents(Input(rest)).map_or_else(|| err("the signature file is damaged"), Ok)
}

fn contents(mut input: Input) -> Option<Set> {
    let (target, library) = head(&mut input)?;
    let mut names: Vec<String> = Vec::new();
    // A damaged file can repeat a long name for ever.
    let mut total = 0;
    for _ in 0..input.number()? {
        let shared = input.number()? as usize;
        let mut name = if shared == 0 { String::new() } else { names.last()?.get(..shared)?.to_string() };
        name.push_str(input.text()?);
        total += name.len();
        if total > 64 << 20 {
            return None;
        }
        names.push(name);
    }
    let name = |i: u64| names.get(usize::try_from(i).ok()?).cloned();
    let mut signatures = Vec::new();
    for _ in 0..input.number()? {
        let own = name(input.number()?)?;
        let length = u32::try_from(input.number()?).ok()?;
        let start = u32::from_le_bytes(input.take(4)?.try_into().ok()?);
        let hash = u64::from_le_bytes(input.take(8)?.try_into().ok()?);
        let mut changes = Vec::new();
        let mut at = 0u32;
        for _ in 0..input.number()? {
            at = at.checked_add(u32::try_from(input.number()?).ok()?).filter(|a| *a < length)?;
            let how = input.byte()?;
            let kind = *KINDS.get(usize::from(how & 7))?;
            let size = input.byte()?;
            let to = if how & 8 != 0 { Some(name(input.number()?)?) } else { None };
            changes.push(Change { at, size, field: how >> 4, kind, to });
        }
        signatures.push(Signature { name: own, length, start, hash, changes });
    }
    Some(Set { library, target, signatures })
}
