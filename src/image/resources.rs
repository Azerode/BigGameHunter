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
    pub entries: Vec<Entry>,
}

/// A line of a menu, with those of the menu that it opens.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// Zero for what opens a menu, and for a line between two others.
    pub command: u32,
    /// As it is written, with the marks of its letter and of its shortcut.
    pub text: String,
    pub inside: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Dialog {
    pub name: String,
    pub title: String,
    pub place: [i16; 4],
    /// Size and name.
    pub font: Option<(u16, String)>,
    pub controls: Vec<Control>,
}

/// Something in a dialog.
#[derive(Debug, Clone, PartialEq)]
pub struct Control {
    pub command: u32,
    pub text: String,
    /// The name of its class, or the number of a class of Windows.
    pub class: Result<String, u16>,
    pub style: u32,
    pub place: [i16; 4],
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub command: u32,
    pub text: String,
}

/// Classes of Windows that dialogs know by a number.
pub const BUTTON: u16 = 0x80;
const CLASSES: [&str; 6] = ["Button", "Edit", "Static", "ListBox", "ScrollBar", "ComboBox"];

impl Menu {
    /// What can be chosen. The submenus that lead to each item are part of its
    /// text.
    pub fn items(&self) -> Vec<Item> {
        let mut out = Vec::new();
        let mut waiting: Vec<(&Entry, String)> = self.entries.iter().rev().map(|e| (e, String::new())).collect();
        while let Some((e, above)) = waiting.pop() {
            let text = [above, label(&e.text)].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" > ");
            if e.command != 0 {
                out.push(Item { command: e.command, text });
            } else {
                waiting.extend(e.inside.iter().rev().map(|i| (i, text.clone())));
            }
        }
        out
    }
}

impl Dialog {
    pub fn buttons(&self) -> impl Iterator<Item = Item> + '_ {
        self.controls.iter().filter(|c| c.can_be_pressed()).map(|c| Item { command: c.command, text: label(&c.text) })
    }
}

impl Control {
    /// The number of its class, when Windows itself has it.
    pub fn known_class(&self) -> Option<u16> {
        match &self.class {
            Ok(name) => CLASSES.iter().position(|c| c.eq_ignore_ascii_case(name)).map(|i| BUTTON + i as u16),
            Err(n) => Some(*n),
        }
    }

    /// A frame around other controls is a button too, but nobody can press it.
    pub fn can_be_pressed(&self) -> bool {
        self.known_class() == Some(BUTTON) && self.style & 0xf != 7
    }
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
            MENU => out.menus.extend(menu(r).ok().map(|entries| Menu { name, entries })),
            DIALOG => out.dialogs.extend(dialog(r).ok().map(|d| Dialog { name, ..d })),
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

    /// Left, top, width and height.
    fn place(&mut self) -> Read<[i16; 4]> {
        Ok([self.short()? as i16, self.short()? as i16, self.short()? as i16, self.short()? as i16])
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

fn menu(r: Reader) -> Read<Vec<Entry>> {
    let mut c = Cursor { r, at: 0 };
    let extended = c.short()? == 1;
    let start = c.short()?;
    c.at += u64::from(start);
    entries_of_menu(&mut c, extended, 0, &mut 0)
}

fn entries_of_menu(c: &mut Cursor, extended: bool, depth: usize, count: &mut usize) -> Read<Vec<Entry>> {
    if depth >= DEEPEST {
        return Err(LoadError("menus inside menus".into()));
    }
    let mut out = Vec::new();
    loop {
        let (command, flags, text, opens);
        if extended {
            c.align();
            c.at += 8;
            command = c.long()?;
            flags = c.short()?;
            text = c.text()?;
            opens = flags & 1 != 0;
            if opens {
                c.align();
                c.at += 4;
            }
        } else {
            flags = c.short()?;
            opens = flags & 0x10 != 0;
            command = if opens { 0 } else { c.short()?.into() };
            text = c.text()?;
        }
        let inside = if opens { entries_of_menu(c, extended, depth + 1, count)? } else { Vec::new() };
        out.push(Entry { command: if opens { 0 } else { command }, text, inside });
        *count += 1;
        if flags & 0x80 != 0 || *count >= MOST {
            return Ok(out);
        }
    }
}

/// A text without the mark of its underlined letter and without its shortcut.
pub fn label(text: &str) -> String {
    let text = text.split('\t').next().unwrap_or_default();
    let mut out = String::new();
    let mut letters = text.chars();
    while let Some(c) = letters.next() {
        out.extend(if c == '&' { letters.next() } else { Some(c) });
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A dialog, without its name.
fn dialog(r: Reader) -> Read<Dialog> {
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
    let place = c.place()?;
    let (_menu, _class) = (c.text_or_number()?, c.text_or_number()?);
    let title = c.text()?;
    let mut font = None;
    if style & 0x40 != 0 {
        let size = c.short()?;
        // Weight, slant and letters.
        c.at += if extended { 4 } else { 0 };
        font = Some((size, c.text()?));
    }
    let mut controls = Vec::new();
    for _ in 0..count {
        // The rest of a damaged dialog is not worth losing what was read.
        let Ok(found) = control(&mut c, extended) else { break };
        controls.push(found);
    }
    Ok(Dialog { name: String::new(), title, place, font, controls })
}

fn control(c: &mut Cursor, extended: bool) -> Read<Control> {
    c.align();
    let (style, place, command);
    if extended {
        c.at += 8;
        style = c.long()?;
        place = c.place()?;
        command = c.long()?;
    } else {
        style = c.long()?;
        c.at += 4;
        place = c.place()?;
        command = c.short()?.into();
    }
    let class = c.text_or_number()?;
    let text = c.text_or_number()?.unwrap_or_else(|n| format!("picture {n}"));
    let more = c.short()?;
    c.at += u64::from(more);
    Ok(Control { command, text, class, style, place })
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
        let entries = menu(Reader(&bytes)).unwrap();
        assert_eq!((entries.len(), entries[0].inside.len(), entries[0].text.as_str()), (1, 3, "&File"));
        let found = Menu { name: String::new(), entries }.items();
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
