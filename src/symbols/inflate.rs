//! Decompression of `zlib` data, which linkers use for debugging symbols.

/// Decompresses at most `limit` bytes. Returns `None` for damaged data.
pub fn zlib(data: &[u8], limit: usize) -> Option<Vec<u8>> {
    let [method, _, rest @ ..] = data else { return None };
    if method & 15 != 8 {
        return None;
    }
    inflate(rest, limit)
}

struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    held: u64,
    count: u32,
}

impl Bits<'_> {
    fn fill(&mut self) {
        while self.count <= 56 {
            let Some(&b) = self.data.get(self.at) else { break };
            self.held |= u64::from(b) << self.count;
            self.at += 1;
            self.count += 8;
        }
    }

    fn take(&mut self, n: u32) -> Option<u32> {
        self.fill();
        if self.count < n {
            return None;
        }
        let v = (self.held & ((1 << n) - 1)) as u32;
        self.held >>= n;
        self.count -= n;
        Some(v)
    }
}

const FAST: u32 = 10;

/// A set of codes, given by the length of each.
struct Codes {
    /// Symbol and length for each start of a short code.
    fast: Vec<(u16, u8)>,
    /// Number of codes of each length, and the symbols in order.
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Codes {
    fn new(lengths: &[u8]) -> Codes {
        let mut counts = [0u16; 16];
        lengths.iter().for_each(|&l| counts[usize::from(l)] += 1);
        counts[0] = 0;
        let mut offsets = [0u16; 16];
        let mut first = [0u32; 16];
        for i in 1..16 {
            offsets[i] = offsets[i - 1] + counts[i - 1];
            first[i] = (first[i - 1] + u32::from(counts[i - 1])) << 1;
        }
        let mut symbols = vec![0u16; lengths.len()];
        let mut fast = vec![(0, 0); 1 << FAST];
        for (s, &l) in lengths.iter().enumerate().filter(|l| *l.1 > 0) {
            let length = usize::from(l);
            symbols[usize::from(offsets[length])] = s as u16;
            offsets[length] += 1;
            let code = first[length];
            first[length] += 1;
            if u32::from(l) <= FAST && code >> l == 0 {
                let start = (code.reverse_bits() >> (32 - u32::from(l))) as usize;
                fast[start..].iter_mut().step_by(1 << l).for_each(|f| *f = (s as u16, l));
            }
        }
        Codes { fast, counts, symbols }
    }

    fn read(&self, bits: &mut Bits) -> Option<u16> {
        bits.fill();
        let (symbol, length) = self.fast[(bits.held & ((1 << FAST) - 1)) as usize];
        if length > 0 {
            bits.take(length.into())?;
            return Some(symbol);
        }
        let (mut code, mut first, mut index) = (0u32, 0u32, 0u32);
        for length in 1..16 {
            code |= bits.take(1)?;
            let count = u32::from(self.counts[length]);
            if code < first + count {
                return self.symbols.get((index + code - first) as usize).copied();
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        None
    }
}

/// The same, for data without a header.
pub fn inflate(data: &[u8], limit: usize) -> Option<Vec<u8>> {
    const BASES: [u16; 29] =
        [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
    const EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
    const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
    let mut bits = Bits { data, at: 0, held: 0, count: 0 };
    let mut out: Vec<u8> = Vec::new();
    loop {
        let last = bits.take(1)? == 1;
        let (literals, distances) = match bits.take(2)? {
            0 => {
                bits.take(bits.count % 8)?;
                let length = bits.take(16)?;
                bits.take(16)?;
                if out.len() + length as usize > limit {
                    return None;
                }
                for _ in 0..length {
                    out.push(bits.take(8)? as u8);
                }
                if last {
                    return Some(out);
                }
                continue;
            }
            1 => {
                let lengths: Vec<u8> = (0..288).map(|i| [8, 9, 7, 8][usize::from(i >= 144) + usize::from(i >= 256) + usize::from(i >= 280)]).collect();
                (Codes::new(&lengths), Codes::new(&[5; 30]))
            }
            2 => {
                let (a, b, c) = (bits.take(5)? as usize + 257, bits.take(5)? as usize + 1, bits.take(4)? as usize + 4);
                let mut lengths = [0u8; 19];
                for &i in &ORDER[..c] {
                    lengths[i] = bits.take(3)? as u8;
                }
                let codes = Codes::new(&lengths);
                let mut lengths: Vec<u8> = Vec::new();
                while lengths.len() < a + b {
                    let (value, times) = match codes.read(&mut bits)? {
                        16 => (*lengths.last()?, 3 + bits.take(2)?),
                        17 => (0, 3 + bits.take(3)?),
                        18 => (0, 11 + bits.take(7)?),
                        n => (n as u8, 1),
                    };
                    lengths.extend((0..times).map(|_| value));
                }
                (Codes::new(&lengths[..a]), Codes::new(&lengths[a..a + b]))
            }
            _ => return None,
        };
        loop {
            match literals.read(&mut bits)? {
                256 => break,
                n @ 0..=255 => out.push(n as u8),
                n => {
                    let i = usize::from(n) - 257;
                    let length = usize::from(*BASES.get(i)?) + bits.take(EXTRA[i].into())? as usize;
                    let d = u32::from(distances.read(&mut bits)?);
                    let extra = (d / 2).saturating_sub(1);
                    let base = if d < 4 { d + 1 } else { ((2 + d % 2) << extra) + 1 };
                    let distance = (base + bits.take(extra)?) as usize;
                    let start = out.len().checked_sub(distance)?;
                    for i in 0..length {
                        out.push(out[start + i]);
                    }
                }
            }
            if out.len() > limit {
                return None;
            }
        }
        if last {
            return Some(out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::zlib;

    #[test]
    fn known_data() {
        // `zlib.compress(b"hello hello hello hello\n" * 3)`, then the same without compression.
        let packed = [
            0x78, 0x9c, 0xcb, 0x48, 0xcd, 0xc9, 0xc9, 0x57, 0xc8, 0x40, 0x27, 0xb9, 0x30, 0x44, 0x08, 0x88, 0x03, 0x00, 0xc6, 0xb7, 0x1a, 0x2f,
        ];
        let text = "hello hello hello hello\n".repeat(3);
        assert_eq!(zlib(&packed, 100).as_deref(), Some(text.as_bytes()));
        assert_eq!(zlib(&packed, 10), None);
        let stored = [0x78, 0x01, 0x01, 0x03, 0x00, 0xfc, 0xff, b'a', b'b', b'c'];
        assert_eq!(zlib(&stored, 100).as_deref(), Some(&b"abc"[..]));
        for end in 0..16 {
            assert_eq!(zlib(&packed[..end], 100), None);
        }
    }
}
