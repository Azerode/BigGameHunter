//! What `println!` and `format!` write, in the form that newer versions of
//! Rust give it: pieces of text and places for the values, one after the other.

/// Options of a place, in the order of their fields.
const FLAGS: u8 = 1;
const WIDTH: u8 = 2;
const PRECISION: u8 = 4;
const POSITION: u8 = 8;
const WIDTH_GIVEN: u8 = 16;
const PRECISION_GIVEN: u8 = 32;

/// The text as the author wrote it, such as `{} costs {:.2}`. It has at least one
/// place, because the others are normal texts.
pub fn read(bytes: &[u8]) -> Option<String> {
    let mut out = String::new();
    let mut at = 0;
    let mut places = 0;
    loop {
        let first = *bytes.get(at)?;
        at += 1;
        let length = match first {
            0 => return Some(out).filter(|_| places > 0),
            1..=0x7f => usize::from(first),
            0x80 => {
                at += 2;
                usize::from(number(bytes, at - 2)?)
            }
            0xc0.. => {
                out += &place(bytes, first, &mut at)?;
                places += 1;
                continue;
            }
            _ => return None,
        };
        let text = std::str::from_utf8(bytes.get(at..at + length)?).ok()?;
        if text.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\t' | '\r' | '\x1b')) {
            return None;
        }
        out += &text.replace('{', "{{").replace('}', "}}");
        at += length;
    }
}

fn number(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

/// The place of a value, with its options.
fn place(bytes: &[u8], options: u8, at: &mut usize) -> Option<String> {
    let mut flags = String::new();
    if options & FLAGS != 0 {
        flags = shown(u32::from_le_bytes(bytes.get(*at..*at + 4)?.try_into().ok()?))?;
        *at += 4;
    }
    let mut field = |option: u8| {
        if options & option == 0 {
            return Some(None);
        }
        *at += 2;
        number(bytes, *at - 2).map(Some)
    };
    let (width, precision, position) = (field(WIDTH)?, field(PRECISION)?, field(POSITION)?);
    // With `$`, another value has the number.
    let written = |n: Option<u16>, given: u8| n.map(|n| format!("{n}{}", if options & given != 0 { "$" } else { "" }));
    let mut after = flags;
    let end = after.split_off(after.len() - usize::from(after.ends_with(['?', 'x', 'X'])));
    after += &written(width, WIDTH_GIVEN).unwrap_or_default();
    after += &written(precision, PRECISION_GIVEN).map_or(String::new(), |p| format!(".{p}"));
    after += &end;
    let position = position.map_or(String::new(), |p| p.to_string());
    Some(if after.is_empty() { format!("{{{position}}}") } else { format!("{{{position}:{after}}}") })
}

/// The signs of the options that one number has together.
fn shown(flags: u32) -> Option<String> {
    const PLUS: u32 = 1 << 21;
    const ALTERNATE: u32 = 1 << 23;
    const ZEROS: u32 = 1 << 24;
    let mut out = String::new();
    // Something always fills, by default a space.
    let fill = char::from_u32(flags & 0x1f_ffff).filter(|c| flags >> 31 == 0 && !c.is_control())?;
    let side = match flags >> 29 & 3 {
        0 => "<",
        1 => ">",
        2 => "^",
        _ => "",
    };
    if !side.is_empty() {
        out.extend(Some(fill).filter(|c| *c != ' '));
        out += side;
    }
    for (flag, sign) in [(PLUS, "+"), (ALTERNATE, "#"), (ZEROS, "0"), (1 << 25, "x"), (1 << 26, "X")] {
        out += if flags & flag != 0 { sign } else { "" };
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_with_places() {
        assert_eq!(read(b"\x06hello \xc0\x01\n\0").unwrap(), "hello {}\n");
        assert_eq!(read(b"\xc0\x02: \xc4\x02\0\0").unwrap(), "{}: {:.2}");
        assert_eq!(read(b"\xca\x05\0\x01\0\0").unwrap(), "{1:5}");
        assert_eq!(read(b"\xc1\x20\0\x80\x60\0").unwrap(), "{:#}");
        assert_eq!(read(b"\x02{}\xc0\0").unwrap(), "{{}}{}");
        assert_eq!(read(b"\x80\x03\0abc\xc0\0").unwrap(), "abc{}");
    }

    #[test]
    fn other_bytes_are_refused() {
        for bytes in [&b"\0"[..], b"", b"\x05abc", b"\x03abc\0", b"\x01\x02\0", b"\x90a\0", b"\xc1\0", b"\xc1\x07\0\0\0\0", b"\xc1\x20\0\0\x80\0", b"\x80\x01", b"\x03abc"] {
            assert_eq!(read(bytes), None, "{bytes:?}");
        }
    }
}
