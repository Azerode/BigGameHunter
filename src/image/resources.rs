//! Menus, dialogs and keyboard shortcuts that Windows programs keep apart from
//! their code. Each item says which number the window receives when it is used.

use super::{LoadError, Reader};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Resources {
    pub menus: Vec<Menu>,
    pub dialogs: Vec<Dialog>,
    pub keys: Vec<Key>,
}

/// Resources are known by a name or by a number, written here in decimal.
#[derive(Debug, Clone, PartialEq)]
pub struct Menu {
    pub name: String,
    /// The submenus that lead to each item are part of its text.
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Dialog {
    pub name: String,
    pub title: String,
    pub buttons: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub command: u32,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Key {
    pub command: u32,
    pub text: String,
}

const MENU: u32 = 4;
const DIALOG: u32 = 5;
const KEYS: u32 = 9;

/// A damaged file can describe endless trees.
const MOST: usize = 10_000;
const DEEPEST: usize = 16;

type Read<T> = Result<T, LoadError>;

/// Reads the resources of a program. `table` is the place of their directory in
/// the file, and `place` finds that of an address relative to the program.
/// What is damaged is left out.
pub(super) fn load(r: Reader, table: u64, place: &dyn Fn(u64) -> Read<u64>) -> Resources {
    let mut out = Resources::default();
    for (kind, name, data) in find(r, table, place) {
        let r = Reader(data);
        match kind {
            MENU => out.menus.extend(menu(r).ok().map(|items| Menu { name, items })),
            DIALOG => out.dialogs.extend(dialog(r).ok().map(|(title, buttons)| Dialog { name, title, buttons })),
            _ => out.keys.extend(keys(r).unwrap_or_default()),
        }
    }
    out
}

/// The menus, dialogs and shortcuts, in English when there is a choice of languages.
fn find<'a>(r: Reader<'a>, table: u64, place: &dyn Fn(u64) -> Read<u64>) -> Vec<(u32, String, &'a [u8])> {
    let mut out = Vec::new();
    for (kind, at) in entries(r, table, 0).into_iter().filter(|e| e.1 >> 31 == 1) {
        let Some(kind) = kind.parse().ok().filter(|k| [MENU, DIALOG, KEYS].contains(k)) else { continue };
        for (name, at) in entries(r, table, at).into_iter().filter(|e| e.1 >> 31 == 1) {
            // The low bits of a language are the same in all its countries.
            let language = |name: &str| name.parse::<u32>().map_or(u32::MAX, |l| l & 0x3ff);
            let languages = entries(r, table, at).into_iter().filter(|e| e.1 >> 31 == 0);
            let chosen = languages.min_by_key(|e| match language(&e.0) {
                9 => 0,
                0 => 1,
                _ => 2,
            });
            let data = chosen.and_then(|(_, at)| {
                let at = table + u64::from(at);
                let start = place(r.u32(at).ok()?.into()).ok()?;
                r.bytes(start, r.u32(at + 4).ok()?.into()).ok()
            });
            out.extend(data.map(|d| (kind, name, d)));
            if out.len() >= MOST {
                return out;
            }
        }
    }
    out
}

/// Name and place of each entry of a directory. The highest bit of the place
/// says that it is another directory.
fn entries(r: Reader, table: u64, at: u32) -> Vec<(String, u32)> {
    let at = table + u64::from(at & 0x7fff_ffff);
    let count = |i: u64| r.u16(at + i).map_or(0, u64::from);
    let entry = |i: u64| {
        let name = r.u32(at + 16 + 8 * i).ok()?;
        let name = if name >> 31 == 0 {
            name.to_string()
        } else {
            let at = table + u64::from(name & 0x7fff_ffff);
            letters(r.bytes(at + 2, 2 * u64::from(r.u16(at).ok()?)).ok()?)
        };
        Some((name, r.u32(at + 20 + 8 * i).ok()?))
    };
    (0..count(12) + count(14)).map_while(entry).take(2_000).collect()
}

fn letters(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
    String::from_utf16_lossy(&units)
}

/// Reads one value after the other.
struct Cursor<'a> {
    r: Reader<'a>,
    at: u64,
}

impl Cursor<'_> {
    fn short(&mut self) -> Read<u16> {
        self.at += 2;
        self.r.u16(self.at - 2)
    }

    fn long(&mut self) -> Read<u32> {
        self.at += 4;
        self.r.u32(self.at - 4)
    }

    fn align(&mut self) {
        self.at = self.at.next_multiple_of(4);
    }

    fn text(&mut self) -> Read<String> {
        let start = self.at;
        while self.short()? != 0 {}
        Ok(letters(self.r.bytes(start, self.at - 2 - start)?))
    }

    /// A text, or the number of a resource or of a known kind of control.
    fn text_or_number(&mut self) -> Read<Result<String, u16>> {
        if self.r.u16(self.at)? == 0xffff {
            self.at += 2;
            return Ok(Err(self.short()?));
        }
        self.text().map(Ok)
    }
}

fn menu(r: Reader) -> Read<Vec<Item>> {
    let mut c = Cursor { r, at: 0 };
    let extended = c.short()? == 1;
    let start = c.short()?;
    c.at += u64::from(start);
    let mut out = Vec::new();
    if extended {
        extended_items(&mut c, &[], &mut out)?;
    } else {
        items(&mut c, &[], &mut out)?;
    }
    Ok(out)
}

fn items(c: &mut Cursor, path: &[String], out: &mut Vec<Item>) -> Read<()> {
    loop {
        let flags = c.short()?;
        let opens = flags & 0x10 != 0;
        let command = if opens { 0 } else { c.short()? };
        let text = c.text()?;
        item(c, path, out, (opens, command.into(), text), &items)?;
        if flags & 0x80 != 0 || out.len() >= MOST {
            return Ok(());
        }
    }
}

fn extended_items(c: &mut Cursor, path: &[String], out: &mut Vec<Item>) -> Read<()> {
    loop {
        c.align();
        c.at += 8;
        let command = c.long()?;
        let flags = c.short()?;
        let text = c.text()?;
        let opens = flags & 1 != 0;
        if opens {
            c.align();
            c.at += 4;
        }
        item(c, path, out, (opens, command, text), &extended_items)?;
        if flags & 0x80 != 0 || out.len() >= MOST {
            return Ok(());
        }
    }
}

type Inside = dyn Fn(&mut Cursor, &[String], &mut Vec<Item>) -> Read<()>;

/// Keeps an item, or reads the submenu that it opens.
fn item(c: &mut Cursor, path: &[String], out: &mut Vec<Item>, (opens, command, text): (bool, u32, String), inside: &Inside) -> Read<()> {
    let mut path = path.to_vec();
    path.extend(Some(label(&text)).filter(|t| !t.is_empty()));
    if opens {
        return if path.len() < DEEPEST { inside(c, &path, out) } else { Err(LoadError("menus inside menus".into())) };
    }
    // A line between two items has no command.
    if command != 0 {
        out.push(Item { command, text: path.join(" > ") });
    }
    Ok(())
}

/// A text without the mark of its underlined letter and without its shortcut.
fn label(text: &str) -> String {
    let text = text.split('\t').next().unwrap_or_default();
    let mut out = String::new();
    let mut letters = text.chars();
    while let Some(c) = letters.next() {
        out.extend(if c == '&' { letters.next() } else { Some(c) });
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Title and buttons of a dialog.
fn dialog(r: Reader) -> Read<(String, Vec<Item>)> {
    let mut c = Cursor { r, at: 0 };
    let extended = r.u32(0)? == 0xffff_0001;
    let style = if extended {
        c.at = 12;
        c.long()?
    } else {
        let style = c.long()?;
        c.at += 4;
        style
    };
    let count = c.short()?;
    c.at += 8;
    let (_menu, _class) = (c.text_or_number()?, c.text_or_number()?);
    let title = c.text()?;
    if style & 0x40 != 0 {
        c.at += if extended { 6 } else { 2 };
        c.text()?;
    }
    let mut buttons = Vec::new();
    for _ in 0..count {
        // The rest of a damaged dialog is not worth losing what was read.
        let Ok(found) = control(&mut c, extended) else { break };
        buttons.extend(found);
    }
    Ok((label(&title), buttons))
}

/// Reads a control, and keeps it if it is a button.
fn control(c: &mut Cursor, extended: bool) -> Read<Option<Item>> {
    c.align();
    let (style, command);
    if extended {
        c.at += 8;
        style = c.long()?;
        c.at += 8;
        command = c.long()?;
    } else {
        style = c.long()?;
        c.at += 12;
        command = c.short()?.into();
    }
    let class = c.text_or_number()?;
    let text = c.text_or_number()?.map_or_else(|n| format!("picture {n}"), |t| label(&t));
    let more = c.short()?;
    c.at += u64::from(more);
    let button = class.map_or_else(|n| n == 0x80, |name| name.eq_ignore_ascii_case("button"));
    // A frame around other controls is a button too, but nobody can press it.
    let frame = style & 0xf == 7;
    Ok((button && !frame).then_some(Item { command, text }))
}

fn keys(r: Reader) -> Read<Vec<Key>> {
    let mut c = Cursor { r, at: 0 };
    let mut out = Vec::new();
    loop {
        let (flags, key, command) = (c.short()?, c.short()?, c.short()?);
        c.at += 2;
        out.push(Key { command: command.into(), text: shortcut(flags, key) });
        if flags & 0x80 != 0 || out.len() >= MOST {
            return Ok(out);
        }
    }
}

/// Flags of Windows: 1 for a key rather than a letter, 4 Shift, 8 Ctrl, 16 Alt.
pub fn shortcut(flags: u16, key: u16) -> String {
    let mut out = String::new();
    for (bit, name) in [(8, "Ctrl+"), (16, "Alt+"), (4, "Shift+")] {
        if flags & bit != 0 {
            out.push_str(name);
        }
    }
    let letter = char::from_u32(key.into()).filter(|c| !c.is_control());
    let name = match key {
        // Not a key, but the character that it types.
        _ if flags & 1 == 0 => match key {
            1..=26 => format!("Ctrl+{}", char::from(b'@' + key as u8)),
            _ => letter.map_or_else(|| format!("key {key}"), String::from),
        },
        0x08 => "Backspace".into(),
        0x09 => "Tab".into(),
        0x0d => "Enter".into(),
        0x1b => "Escape".into(),
        0x20 => "Space".into(),
        0x21 => "Page Up".into(),
        0x22 => "Page Down".into(),
        0x23 => "End".into(),
        0x24 => "Home".into(),
        0x25 => "Left".into(),
        0x26 => "Up".into(),
        0x27 => "Right".into(),
        0x28 => "Down".into(),
        0x2d => "Insert".into(),
        0x2e => "Delete".into(),
        0x30..=0x39 | 0x41..=0x5a => letter.map(String::from).unwrap_or_default(),
        0x70..=0x87 => format!("F{}", key - 0x6f),
        _ => format!("key {key}"),
    };
    out + &name
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(text: &str) -> Vec<u8> {
        text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn menus_keep_the_path_to_each_item() {
        let mut bytes = vec![0, 0, 0, 0, 0x90, 0];
        bytes.extend(wide("&File"));
        bytes.extend([0, 0, 0x41, 0x9c]);
        bytes.extend(wide("Save && &close\tCtrl+S"));
        bytes.extend([0, 0, 0, 0]);
        bytes.extend(wide(""));
        bytes.extend([0x80, 0, 1, 0]);
        bytes.extend(wide("E&xit"));
        let found = menu(Reader(&bytes)).unwrap();
        let shown: Vec<(u32, &str)> = found.iter().map(|i| (i.command, i.text.as_str())).collect();
        assert_eq!(shown, [(40001, "File > Save & close"), (1, "File > Exit")]);
        for cut in 0..bytes.len() {
            assert!(menu(Reader(&bytes[..cut])).is_err());
        }
    }

    #[test]
    fn shortcuts_have_the_names_of_their_keys() {
        assert_eq!(shortcut(1 | 8 | 4, 0x53), "Ctrl+Shift+S");
        assert_eq!(shortcut(0x81, 0x74), "F5");
        assert_eq!(shortcut(0, 3), "Ctrl+C");
        assert_eq!(shortcut(0, 0x3f), "?");
    }
}
