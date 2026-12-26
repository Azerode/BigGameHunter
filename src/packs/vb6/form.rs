//! Compiled forms: a tree of records, one for each control, with the properties
//! that differ from the usual ones.

use super::reader::text;
use crate::outline::{quoted, Control};
use std::collections::HashMap;

const PROPERTIES: &str = include_str!("properties.txt");

/// Where the record of the form itself starts, after identifiers.
const START: usize = 0x5d;
const MAGIC: [u8; 2] = [0xff, 0xcc];
/// Controls inside others at most. VB6 itself stops much earlier.
const MAX_DEPTH: usize = 100;
/// Kind of the controls of other makers.
const EXTERNAL: u8 = 255;
const MENU: u8 = 19;

/// The properties of each kind of control, by their number.
pub struct Kinds(HashMap<u8, (&'static str, HashMap<u8, Property>)>);

#[derive(Clone, Copy)]
struct Property {
    name: &'static str,
    value: &'static str,
}

/// Marks between two records.
const FIRST_CHILD: u8 = 1;
const END: u8 = 2;
const NEXT: u8 = 3;
const MENUS: u8 = 5;

impl Kinds {
    pub fn read() -> Kinds {
        let mut all: HashMap<u8, (&'static str, HashMap<u8, Property>)> = HashMap::new();
        let mut current = 0;
        for line in PROPERTIES.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            if let Some(title) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                let (number, name) = title.split_once(' ').expect("a number and a name");
                current = number.parse().expect("the number of a kind");
                all.insert(current, (name, HashMap::new()));
            } else {
                let mut words = line.split(' ');
                let mut word = || words.next().expect("a number, a name and a type");
                let (number, name, value) = (word(), word(), word());
                let kind = all.get_mut(&current).expect("a kind of control first");
                kind.1.insert(number.parse().expect("the number of a property"), Property { name, value });
            }
        }
        Kinds(all)
    }

    /// Reads a compiled form. Damaged data gives what comes before.
    pub fn form(&self, data: &[u8]) -> Option<Control> {
        if !data.starts_with(&MAGIC) {
            return None;
        }
        let mut data = Data(data.get(START..)?);
        let root = self.record(&mut data)?.0;
        // The last control read, after those that contain it.
        let mut open = vec![root];
        while let Some(mark) = data.byte() {
            match mark {
                FIRST_CHILD if open.len() <= MAX_DEPTH => {}
                NEXT => up(&mut open),
                END => {
                    up(&mut open);
                    continue;
                }
                MENUS => {
                    self.menus(&mut data, &mut open);
                    break;
                }
                _ => break,
            }
            let Some((control, _)) = self.record(&mut data) else { break };
            open.push(control);
        }
        while open.len() > 1 {
            up(&mut open);
        }
        open.pop()
    }

    /// Menus are written in another way: a record says whether it has items.
    fn menus(&self, data: &mut Data, open: &mut Vec<Control>) {
        while open.len() <= MAX_DEPTH {
            let Some((control, has_items)) = self.record(data) else { return };
            open.push(control);
            if !has_items {
                up(open);
            }
            loop {
                match data.byte() {
                    Some(NEXT) => up(open),
                    Some(END) => break,
                    _ => return,
                }
            }
        }
    }

    /// One control, and whether it is a menu that has items.
    fn record(&self, data: &mut Data) -> Option<(Control, bool)> {
        let size = data.0.first_chunk::<4>().map(|b| u32::from_le_bytes(*b))?;
        let mut record = Data(data.take((size & 0x7fff_ffff) as usize)?);
        record.take(4)?;
        let place = record.byte()?;
        let index = if size >> 31 == 1 { Some(record.u16()?) } else { None };
        let name = record.text()?;
        let number = record.byte()?;
        let class = if number == EXTERNAL { Some(record.text()?) } else { None };
        let (kind, properties) = self.0.get(&number)?;
        let mut c = Control { name, number: place, index, kind: class.unwrap_or_else(|| kind.to_string()), menu: number == MENU, ..Control::default() };
        let mut has_items = false;
        while let Some(p) = record.byte().filter(|p| *p != 0xff) {
            let known = properties.get(&p).and_then(|p| Some((p, record.value(p, &c)?)));
            let Some((p, value)) = known else {
                if number != EXTERNAL {
                    c.properties.push(("others".into(), "not read".to_string()));
                }
                break;
            };
            match (p.name, value) {
                ("_submenu", _) => has_items = true,
                (n, _) if n.starts_with('_') => {}
                ("Index", _) => {}
                ("Shortcut", Value::Number(n)) => {
                    c.keys = shortcut(n);
                    c.properties.extend(c.keys.iter().map(|k| (p.name.to_string(), k.clone())));
                }
                (n, Value::Number(v)) => c.properties.push((n.to_string(), v.to_string())),
                (n, Value::Text(t)) => {
                    c.properties.push((n.to_string(), quoted(&t)));
                    if matches!(n, "Caption" | "Text") {
                        c.text = t;
                    }
                }
                (n, Value::Shown(t)) => c.properties.push((n.to_string(), t)),
                (n, Value::Scale(mode, redraw)) => {
                    c.properties.extend(mode.map(|m| (n.to_string(), m)));
                    c.properties.extend(redraw.then(|| ("AutoRedraw".to_string(), "True".to_string())));
                }
                (_, Value::Nothing) => {}
            }
        }
        Some((c, has_items))
    }
}

/// Puts the last control in the one that contains it.
fn up(open: &mut Vec<Control>) {
    if open.len() > 1 {
        if let (Some(c), Some(parent)) = (open.pop(), open.last_mut()) {
            parent.children.push(c);
        }
    }
}

enum Value {
    Number(i64),
    Text(String),
    /// Ready for the reader.
    Shown(String),
    /// The unit of the coordinates when it is not the usual one, and whether
    /// the control redraws itself.
    Scale(Option<String>, bool),
    /// The property has its usual value.
    Nothing,
}

struct Data<'a>(&'a [u8]);

impl<'a> Data<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(taken)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    fn byte(&mut self) -> Option<u8> {
        self.array::<1>().map(|b| b[0])
    }

    fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_le_bytes)
    }

    fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_le_bytes)
    }

    fn single(&mut self) -> Option<f32> {
        self.array().map(f32::from_le_bytes)
    }

    /// A length, the text and a zero.
    fn text(&mut self) -> Option<String> {
        let length = self.u16()?;
        let bytes = self.take(usize::from(length))?;
        (self.byte()? == 0).then(|| text(bytes))
    }

    fn value(&mut self, p: &Property, before: &Control) -> Option<Value> {
        Some(match p.value {
            "flag" => match self.byte()? {
                0 => Value::Shown("False".into()),
                0xff => Value::Shown("True".into()),
                n => Value::Number(n.into()),
            },
            "byte" => Value::Number(self.byte()?.into()),
            "short" => Value::Number(i16::from_le_bytes(self.array()?).into()),
            "long" => Value::Number(i32::from_le_bytes(self.array()?).into()),
            "single" => Value::Shown(self.single()?.to_string()),
            "color" => Value::Shown(format!("&H{:08X}&", self.u32()?)),
            // A list where the user can only choose starts without any text.
            "choice" if before.properties.iter().any(|p| p.0 == "Style" && p.1 == "2") => Value::Nothing,
            "text" | "choice" => Value::Text(self.text()?),
            "wide" => {
                let length = usize::from(self.u16()?);
                let units: Vec<u16> = self.take(length * 2)?.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                Value::Text(String::from_utf16_lossy(&units))
            }
            "list" | "numbers" => {
                let (count, _longest) = (self.u16()?, self.u16()?);
                let mut items = Vec::new();
                for _ in 0..count {
                    let length = self.u16()?;
                    let item = text(self.take(length.into())?);
                    items.push(if p.value == "list" { quoted(&item) } else { item });
                }
                Value::Shown(items.join(", "))
            }
            "place" => {
                let mut n = || self.array().map(i16::from_le_bytes);
                Value::Shown(area(n()?.into(), n()?.into(), n()?.into(), n()?.into()))
            }
            "area" => {
                let mut n = || self.array().map(i32::from_le_bytes);
                Value::Shown(area(n()?, n()?, n()?, n()?))
            }
            "scale" => {
                let mode = self.u16()?;
                let shown = match mode {
                    0 => {
                        let (left, top, width, height) = (self.single()?, self.single()?, self.single()?, self.single()?);
                        Some(format!("0, from {left}, {top}, {width} x {height}"))
                    }
                    // Twips, the usual unit.
                    1 => None,
                    n => Some(n.to_string()),
                };
                Value::Scale(shown, self.u16()? & 0x20 != 0)
            }
            "font" => self.font()?,
            "picture" => match self.u32()? {
                u32::MAX => Value::Nothing,
                size => picture(self.take(size as usize)?),
            },
            // The format of values from a database is an object of its own.
            _ => return None,
        })
    }

    fn font(&mut self) -> Option<Value> {
        let [_, _, _, style, w1, w2, s1, s2, s3, s4, length] = self.array()?;
        let name = text(self.take(length.into())?);
        let size = f64::from(u32::from_le_bytes([s1, s2, s3, s4])) / 10_000.0;
        let bold = u16::from_le_bytes([w1, w2]) >= 700;
        let styles = [(bold, ", bold"), (style & 2 != 0, ", italic"), (style & 4 != 0, ", underlined"), (style & 8 != 0, ", crossed out")];
        let styles: String = styles.iter().filter(|s| s.0).map(|s| s.1).collect();
        Some(Value::Shown(format!("{}, {size}{styles}", quoted(&name))))
    }
}

fn area(left: i32, top: i32, width: i32, height: i32) -> String {
    format!("{left}, {top}, {width} x {height}")
}

/// Says what a picture is, without showing it.
fn picture(data: &[u8]) -> Value {
    const HEADER: usize = 8;
    const KINDS: &[(&[u8], &str)] =
        &[(b"BM", "bitmap"), (b"GIF8", "GIF"), (&[0xff, 0xd8], "JPEG"), (&[0, 0, 1, 0], "icon"), (&[0, 0, 2, 0], "cursor"), (&[0xd7, 0xcd, 0xc6, 0x9a], "metafile")];
    let Some(content) = data.get(HEADER..).filter(|c| !c.is_empty()) else { return Value::Nothing };
    let kind = KINDS.iter().find(|k| content.starts_with(k.0)).map_or("picture", |k| k.1);
    Value::Shown(format!("({kind}, {} bytes)", content.len()))
}

/// The keys of a menu, by their number in the list of the editor.
fn shortcut(number: i64) -> Option<String> {
    let n = u8::try_from(number).ok()?;
    Some(match n {
        1..=26 => format!("Ctrl+{}", char::from(b'A' + n - 1)),
        27..=38 => format!("F{}", n - 26),
        39..=50 => format!("Ctrl+F{}", n - 38),
        51..=62 => format!("Shift+F{}", n - 50),
        63..=74 => format!("Ctrl+Shift+F{}", n - 62),
        75 => "Ctrl+Ins".into(),
        76 => "Shift+Ins".into(),
        77 => "Del".into(),
        78 => "Shift+Del".into(),
        79 => "Alt+Backspace".into(),
        _ => return None,
    })
}
