//! Tables that describe the frame of each function (`.eh_frame`). They stay in
//! programs without symbols, because exceptions need them.

use super::{Image, Protected};

/// What the tables say about one function.
pub struct Frame {
    pub start: u64,
    pub end: u64,
    /// The function that finds what to do with an exception, and its data.
    pub handler: Option<Protected>,
    /// Bytes of arguments on the stack, from each address on.
    pub pushed: Vec<(u64, u32)>,
}

/// What functions share.
struct Common {
    /// How addresses are written: those of functions, and those of their data.
    encoding: u8,
    data_encoding: Option<u8>,
    handler: u64,
    /// How the lengths of code are counted.
    step: u64,
}

/// Reads numbers one after the other.
pub struct Cursor<'a> {
    pub image: &'a Image,
    pub at: u64,
}

impl Cursor<'_> {
    pub fn uint(&mut self, size: u64) -> Option<u64> {
        let v = self.image.read_uint(self.at, size)?;
        self.at += size;
        Some(v)
    }

    pub fn byte(&mut self) -> Option<u8> {
        self.uint(1).map(|v| v as u8)
    }

    /// A number whose last byte is the first one below 128.
    pub fn uleb(&mut self) -> Option<u64> {
        let (mut value, mut shift) = (0u64, 0);
        loop {
            let b = self.byte()?;
            value |= u64::from(b & 0x7f).checked_shl(shift).unwrap_or(0);
            shift += 7;
            if b & 0x80 == 0 {
                return Some(value);
            }
            if shift > 63 {
                return None;
            }
        }
    }

    /// The same, with a sign.
    pub fn sleb(&mut self) -> Option<i64> {
        let start = self.at;
        let value = self.uleb()?;
        let bits = 7 * (self.at - start) as u32;
        Some(if bits < 64 { ((value << (64 - bits)) as i64) >> (64 - bits) } else { value as i64 })
    }

    /// An address in one of the forms that these tables use. For an indirect
    /// one, the place that has the address.
    pub fn encoded(&mut self, encoding: u8) -> Option<u64> {
        let (place, word) = (self.at, u64::from(self.image.abi.word()));
        let signed = |v: u64, size: u64| if size == 8 { v } else { (((v << (64 - 8 * size)) as i64) >> (64 - 8 * size)) as u64 };
        let value = match encoding & 0xf {
            0 => self.uint(word)?,
            1 => self.uleb()?,
            2 => self.uint(2)?,
            3 => self.uint(4)?,
            4 | 0xc => self.uint(8)?,
            9 => self.sleb()? as u64,
            0xa => signed(self.uint(2)?, 2),
            0xb => signed(self.uint(4)?, 4),
            _ => return None,
        };
        if value == 0 {
            return Some(0);
        }
        let value = match encoding >> 4 & 7 {
            0 => value,
            1 => value.wrapping_add(place),
            _ => return None,
        };
        Some(if word == 4 { value & 0xffff_ffff } else { value })
    }
}

fn common(image: &Image, at: u64) -> Option<Common> {
    let mut c = Cursor { image, at: at + 8 };
    let version = c.byte()?;
    let mut letters = Vec::new();
    loop {
        match c.byte()? {
            0 => break,
            b if letters.len() < 16 => letters.push(b),
            _ => return None,
        }
    }
    let step = c.uleb()?;
    c.sleb()?;
    if version == 1 { c.byte()?; } else { c.uleb()?; }
    let mut out = Common { encoding: 0, data_encoding: None, handler: 0, step };
    if letters.first() != Some(&b'z') {
        return letters.is_empty().then_some(out);
    }
    c.uleb()?;
    for l in &letters[1..] {
        match l {
            b'R' => out.encoding = c.byte()?,
            b'L' => out.data_encoding = c.byte().filter(|e| *e != 0xff),
            b'P' => {
                let encoding = c.byte()?;
                out.handler = c.encoded(encoding)?;
            }
            _ => {}
        }
    }
    Some(out)
}

fn frame(image: &Image, common: &Common, at: u64, limit: u64) -> Option<Frame> {
    let mut c = Cursor { image, at };
    let start = c.encoded(common.encoding)?;
    let size = c.encoded(common.encoding & 0xf)?;
    let mut frame = Frame { start, end: start.saturating_add(size), handler: None, pushed: Vec::new() };
    if let Some(encoding) = common.data_encoding {
        let length = c.uleb()?;
        let rules = c.at.checked_add(length)?;
        frame.pushed = pushed(image, common, (start, frame.end), rules, limit).unwrap_or_default();
        let data = c.encoded(encoding).filter(|d| *d != 0);
        frame.handler = data.map(|data| Protected { start, end: frame.end, handler: common.handler, data, frame: None });
    }
    Some(frame)
}

/// Finds the sizes of arguments among the rules of a frame.
fn pushed(image: &Image, common: &Common, (start, end): (u64, u64), at: u64, limit: u64) -> Option<Vec<(u64, u32)>> {
    let (mut c, mut place, mut out) = (Cursor { image, at }, start, Vec::new());
    while c.at < limit {
        let rule = c.byte()?;
        let step = |n: u64| n.wrapping_mul(common.step);
        match rule {
            0x40..=0x7f => place = place.wrapping_add(step(u64::from(rule & 0x3f))),
            0x02 => place = place.wrapping_add(step(c.uint(1)?)),
            0x03 => place = place.wrapping_add(step(c.uint(2)?)),
            0x04 => place = place.wrapping_add(step(c.uint(4)?)),
            0x01 => place = c.encoded(common.encoding)?,
            0x2e => out.push((place, u32::try_from(c.uleb()?).ok()?)),
            0x80..=0xbf | 0x06..=0x08 | 0x0d | 0x0e | 0x13 => drop(c.uleb()),
            0x05 | 0x09 | 0x0c | 0x11 | 0x12 | 0x14 | 0x15 | 0x2f => {
                c.uleb()?;
                c.uleb()?;
            }
            0x0f => {
                let length = c.uleb()?;
                c.at = c.at.checked_add(length)?;
            }
            0x10 | 0x16 => {
                c.uleb()?;
                let length = c.uleb()?;
                c.at = c.at.checked_add(length)?;
            }
            _ => {}
        }
    }
    if !out.is_empty() {
        out.insert(0, (start, 0));
        out.push((end, 0));
    }
    Some(out)
}

/// Reads every frame of the program.
pub fn read(image: &Image) -> Vec<Frame> {
    let mut out = Vec::new();
    // Names of sections of Windows can be cut.
    let Some(section) = image.sections.iter().find(|s| matches!(s.name.as_str(), ".eh_frame" | ".eh_fram")) else { return out };
    let mut known = std::collections::HashMap::new();
    let mut at = section.addr;
    // Only what is in the file: a damaged size can add hundreds of megabytes of
    // zeros after it.
    let last = section.addr.saturating_add(section.data.len() as u64);
    while let Some(length) = image.read_uint(at, 4).filter(|l| at < last && !matches!(l, 0 | 0xffff_ffff)) {
        let id_at = at + 4;
        let Some(id) = image.read_uint(id_at, 4) else { break };
        if id != 0 {
            let shared = known.entry(id_at.wrapping_sub(id)).or_insert_with_key(|k| common(image, *k));
            let found = shared.as_ref().and_then(|c| frame(image, c, id_at + 4, last.min(id_at + length)));
            out.extend(found.filter(|f| image.is_code(f.start)));
        }
        at = id_at + length;
    }
    out
}
