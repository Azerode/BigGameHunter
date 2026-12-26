//! Windows that a .NET program describes in files instead of code. The compiler
//! turns the text of such a file (XAML) into records (BAML), one for each start
//! or end of an element and for each property.

use super::tables::number;
use crate::outline::quoted;
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// An element of a window, with what is inside.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Element {
    /// Its type. Those of the program and of its libraries have their full name.
    pub kind: String,
    /// The name that the code uses.
    pub name: String,
    /// The number by which the code connects it to its events.
    pub connection: Option<i64>,
    /// The text between its start and its end.
    pub text: Option<String>,
    /// The text of a property, with its place in `TEXTS`.
    caption: Option<(usize, String)>,
    /// Names and values, as the reader sees them.
    pub properties: Vec<(String, String)>,
    pub children: Vec<Element>,
}

/// Elements inside others. A damaged file can say anything.
const DEEPEST: usize = 100;
/// `MSBAML` with its size and three versions.
const HEADER: &[u8] = b"\x0c\0\0\0M\0S\0B\0A\0M\0L\0";
const VERSIONS: usize = 12;

/// Numbers of types that have a role here.
const STATIC_RESOURCE: usize = 603;
const DYNAMIC_RESOURCE: usize = 189;
const STATIC: usize = 602;
const TEMPLATE_BINDING: usize = 634;
const TYPE: usize = 691;
/// Types that write a value in a shorter form.
const BOOLEAN: usize = 46;
const PROPERTY: usize = 137;
const ENUMERATION: usize = 195;
const BRUSH: usize = 744;

/// Properties that have the text of an element, the best first.
const TEXTS: [&str; 4] = ["Header", "Content", "Text", "Title"];

/// Types whose properties are for other elements, with those properties when
/// the type has others for itself.
const ATTACHED: &[(&str, &[&str])] = &[
    ("AutomationProperties", &[]),
    ("Canvas", &["Left", "Top", "Right", "Bottom"]),
    ("ContextMenuService", &[]),
    ("DockPanel", &["Dock"]),
    ("FocusManager", &[]),
    ("Grid", &["Row", "Column", "RowSpan", "ColumnSpan", "IsSharedSizeScope"]),
    ("InputMethod", &[]),
    ("KeyboardNavigation", &[]),
    ("Panel", &["ZIndex"]),
    ("RenderOptions", &[]),
    ("SpellCheck", &[]),
    ("Storyboard", &["TargetName", "TargetProperty", "Target"]),
    ("Stylus", &[]),
    ("TextOptions", &[]),
    ("ToolTipService", &[]),
    ("Validation", &[]),
];

/// What the records call by a number without saying it.
struct Known {
    types: Vec<&'static str>,
    properties: Vec<&'static str>,
    system: Vec<&'static str>,
    values: BTreeMap<&'static str, Vec<&'static str>>,
}

fn known() -> &'static Known {
    static KNOWN: OnceLock<Known> = OnceLock::new();
    KNOWN.get_or_init(|| {
        let mut out = Known { types: Vec::new(), properties: Vec::new(), system: Vec::new(), values: BTreeMap::new() };
        let mut list = "";
        for line in include_str!("known.txt").lines().map(str::trim).filter(|l| !l.starts_with('#')) {
            match list {
                _ if line.starts_with('[') => list = line,
                "[types]" => out.types.extend(line.split(' ').filter(|w| !w.is_empty())),
                "[properties]" => out.properties.extend(line.split(' ').filter(|w| !w.is_empty())),
                "[system]" => out.system.extend(line.split(' ').filter(|w| !w.is_empty())),
                _ => {
                    let Some((names, values)) = line.split_once(": ") else { continue };
                    out.values.extend(names.split(' ').map(|n| (n, values.split(' ').collect())));
                }
            }
        }
        out
    })
}

/// What a level of the file is.
#[derive(Debug, Clone, PartialEq)]
enum Role {
    Element,
    /// A property whose value is made of elements.
    Property,
    /// What an extension receives first.
    Given,
    /// The key of a value of a dictionary, with the place of the value.
    Key(usize),
    /// A resource that the values of a dictionary use by number.
    Shared,
}

struct Level {
    role: Role,
    element: Element,
    /// What an extension received first.
    given: Vec<String>,
    /// The keys of a dictionary, which come before its values.
    keys: Option<Keys>,
    /// The resources that the elements inside use by number.
    shared: Option<Vec<String>>,
}

#[derive(Default)]
struct Keys {
    /// Place of the value, key, and resources that the value uses.
    all: Vec<(usize, String, Vec<String>)>,
    /// Where the values start, once the keys are read.
    start: Option<usize>,
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    types: BTreeMap<i16, String>,
    /// Type that has each property, and its name.
    properties: BTreeMap<i16, (i16, String)>,
    texts: BTreeMap<i16, String>,
    levels: Vec<Level>,
}

/// Reads a file. `None` when it is of another kind or damaged.
pub fn read(bytes: &[u8]) -> Option<Element> {
    if !bytes.starts_with(HEADER) {
        return None;
    }
    let mut r = Reader { bytes, at: HEADER.len() + VERSIONS, types: BTreeMap::new(), properties: BTreeMap::new(), texts: BTreeMap::new(), levels: Vec::new() };
    r.open(Role::Property, Element::default());
    while r.at < bytes.len() && r.levels.len() < DEEPEST {
        r.record()?;
        if r.levels.len() == 1 && !r.levels[0].element.children.is_empty() {
            return r.levels.pop()?.element.children.pop();
        }
    }
    None
}

impl Reader<'_> {
    fn take(&mut self, count: usize) -> Option<&[u8]> {
        let start = self.at;
        self.at = start.checked_add(count).filter(|end| *end <= self.bytes.len())?;
        Some(&self.bytes[start..self.at])
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    fn short(&mut self) -> Option<i16> {
        self.take(2).map(|b| i16::from_le_bytes([b[0], b[1]]))
    }

    fn long(&mut self) -> Option<u32> {
        self.take(4).map(|b| number(b, 0, 4) as u32)
    }

    /// A number with seven bits in each byte.
    fn size(&mut self) -> Option<usize> {
        let mut out = 0;
        for shift in [0, 7, 14, 21, 28] {
            let byte = self.byte()?;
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

    fn record(&mut self) -> Option<()> {
        let start = self.at;
        let kind = self.byte()?;
        // Many records say where they end.
        let end = match kind {
            5 | 6 | 15..=18 | 20 | 25 | 27..=32 | 36 | 38 | 51 | 52 => {
                let from = self.at;
                let size = self.size()?;
                Some(from.checked_add(size).filter(|e| *e >= self.at && *e <= self.bytes.len())?)
            }
            _ => None,
        };
        // The values of a dictionary start after all its keys.
        let is_key = matches!(kind, 37..=41 | 48 | 49 | 55);
        if let Some(keys) = self.levels.last_mut().and_then(|l| l.keys.as_mut()).filter(|k| k.start.is_none() && !is_key) {
            keys.start = Some(start);
        }
        match kind {
            1 => _ = self.take(6)?,
            3 | 47 => self.element(start)?,
            4 | 8 | 10 | 12 | 14 | 41 | 43 | 49 => self.close()?,
            5 | 36 => {
                let (property, value) = (self.short()?, self.text()?);
                // Text that is kept as it is, or that says something else.
                let shown = if kind == 5 { quoted(&value) } else { value.clone() };
                self.set(property, shown, Some(value))?;
            }
            6 => {
                let (property, by) = (self.short()?, self.short()?);
                let value = self.short_form(property, by, end?)?;
                self.set(property, value, None)?;
            }
            7 | 9 | 11 | 13 => {
                let name = self.short().map(|p| self.property(p))?;
                self.open(Role::Property, Element { kind: name, ..Element::default() });
            }
            16 | 17 | 51 => {
                let text = if kind == 51 { self.short().map(|t| self.known_text(t))? } else { self.text()? };
                let level = self.levels.last_mut()?;
                if level.role == Role::Given {
                    level.given.push(text);
                } else if kind == 17 {
                    level.element.properties.push((String::new(), text));
                } else {
                    level.element.text.get_or_insert_default().push_str(&text);
                }
            }
            25 => {
                let (value, name) = (self.text()?, self.short()?);
                match self.known_text(name).as_str() {
                    "Name" => self.levels.last_mut()?.element.name = value,
                    "Key" => self.levels.last_mut()?.element.properties.insert(0, ("Key".into(), quoted(&value))),
                    _ => {}
                }
            }
            29 | 30 => {
                let (id, _library, name) = (self.short()?, self.short()?, self.text()?);
                self.types.insert(id, name);
            }
            31 => {
                let (id, owner, _usage, name) = (self.short()?, self.short()?, self.byte()?, self.text()?);
                self.properties.insert(id, (owner, name));
            }
            32 => {
                let (id, text) = (self.short()?, self.text()?);
                self.texts.insert(id, text);
            }
            33 => {
                let (property, text) = (self.short()?, self.short()?);
                let text = self.known_text(text);
                self.set(property, quoted(&text), Some(text))?;
            }
            34 => {
                let (property, ty) = (self.short()?, self.short()?);
                self.set(property, self.type_value(ty), None)?;
            }
            35 => {
                let (property, by, value) = (self.short()?, self.short()?, self.short()?);
                self.set(property, self.extension(by, value), None)?;
            }
            37 => {
                self.take(4)?;
                self.levels.last_mut()?.keys = Some(Keys::default());
            }
            38 => {
                let (key, place) = (self.short().map(|k| self.known_text(k))?, self.long()?);
                self.key(quoted(&key), place as usize)?;
            }
            39 => {
                let (key, _flags, place) = (self.short().map(|k| self.type_value(k))?, self.byte()?, self.long()?);
                self.take(2)?;
                self.key(key, place as usize)?;
            }
            40 => {
                let (ty, _flags, place) = (self.short()?, self.byte()?, self.long()?);
                self.take(2)?;
                self.open(Role::Key(place as usize), Element { kind: self.type_name(ty), ..Element::default() });
            }
            42 => self.open(Role::Given, Element::default()),
            44 => {
                let ty = self.short().map(|t| self.type_name(t))?;
                self.levels.last_mut()?.given.push(short(&ty).to_string());
            }
            45 => {
                let id = self.long()?;
                self.levels.last_mut()?.element.connection = Some(i64::from(id));
            }
            46 => _ = self.take(2)?,
            48 => {
                let (ty, _flags) = (self.short()?, self.byte()?);
                self.open(Role::Shared, Element { kind: self.type_name(ty), ..Element::default() });
            }
            50 => {
                let shared = self.short().map(|n| self.shared(n))?;
                self.levels.last_mut()?.given.push(shared);
            }
            53 => _ = self.take(8)?,
            54 => _ = self.take(4)?,
            55 => {
                let (flags, value) = (self.byte()?, self.short()?);
                let value = self.extension(STATIC_RESOURCE as i16 | i16::from(flags & 1) << 14 | i16::from(flags & 2) << 12, value);
                self.keep(value);
            }
            56 => {
                let (property, shared) = (self.short()?, self.short()?);
                self.set(property, self.shared(shared), None)?;
            }
            // Those that say nothing about a window, once their end is known.
            _ if end.is_some() || kind == 2 => {}
            _ => return None,
        }
        if let Some(end) = end {
            self.at = end;
        }
        Some(())
    }

    fn open(&mut self, role: Role, element: Element) {
        self.levels.push(Level { role, element, given: Vec::new(), keys: None, shared: None });
    }

    fn element(&mut self, start: usize) -> Option<()> {
        let kind = self.short().map(|t| self.type_name(t))?;
        self.byte()?;
        self.open(Role::Element, Element { kind, ..Element::default() });
        // In a dictionary, the place of a value tells its key.
        let (level, around) = self.levels.split_last_mut()?;
        if let Some(keys) = around.last_mut().and_then(|l| l.keys.as_mut()) {
            let place = start.checked_sub(keys.start?)?;
            if let Some((_, key, shared)) = keys.all.iter_mut().find(|k| k.0 == place) {
                level.element.properties.push(("Key".into(), std::mem::take(key)));
                level.shared = Some(std::mem::take(shared));
            }
        }
        Some(())
    }

    /// Ends a level, and puts what it has in the one around it.
    fn close(&mut self) -> Option<()> {
        let mut level = self.levels.pop()?;
        let around = self.levels.last_mut()?;
        match level.role {
            Role::Element if around.role == Role::Given => around.given.push(level.inline()),
            Role::Element => around.element.children.push(level.finish()),
            Role::Given => around.given.append(&mut level.given),
            Role::Key(place) => {
                let key = level.inline();
                self.key(key, place)?;
            }
            Role::Shared => {
                let value = level.inline();
                self.keep(value);
            }
            Role::Property => {
                let mut element = level.element;
                let name = std::mem::take(&mut element.kind);
                let text = element.text.take().filter(|t| !t.trim().is_empty());
                match (&element.children[..], text) {
                    ([only], None) if is_extension(only) => around.element.properties.push((name, only.properties.first()?.1.clone())),
                    ([], Some(t)) => around.element.properties.push((name, quoted(&t))),
                    ([], None) => {
                        // A value with the type that reads it, or a resource.
                        let value = element.properties.pop().map(|p| p.1).or(level.given.pop());
                        around.element.properties.extend(value.map(|v| (name, v)));
                    }
                    (_, text) => around.element.children.push(Element { kind: name, text, ..element }),
                }
            }
        }
        Some(())
    }

    /// Sets a property of the element that is open. `text` is what the reader
    /// of the window sees, when it is a text.
    fn set(&mut self, property: i16, value: String, text: Option<String>) -> Option<()> {
        let name = self.property(property);
        let element = &mut self.levels.last_mut()?.element;
        if let Some(text) = text {
            if name == "Name" {
                element.name = text;
                return Some(());
            }
            let place = TEXTS.iter().position(|t| *t == name).filter(|new| element.caption.as_ref().is_none_or(|c| c.0 > *new));
            let is_text = TEXTS.contains(&name.as_str()) || name == "ToolTip";
            element.properties.push((name, if is_text { quoted(&text) } else { value }));
            element.caption = place.map(|place| (place, text)).or(element.caption.take());
        } else {
            element.properties.push((name, value));
        }
        Some(())
    }

    /// Adds the key of a value to the dictionary that is open, or to the
    /// element itself.
    fn key(&mut self, key: String, place: usize) -> Option<()> {
        let level = self.levels.last_mut()?;
        match &mut level.keys {
            Some(keys) => keys.all.push((place, key, Vec::new())),
            None => level.element.properties.insert(0, ("Key".into(), key)),
        }
        Some(())
    }

    /// Adds a resource to those of the last key.
    fn keep(&mut self, value: String) {
        let keys = self.levels.iter_mut().rev().find_map(|l| l.keys.as_mut());
        if let Some(last) = keys.and_then(|k| k.all.last_mut()) {
            last.2.push(value);
        }
    }

    fn shared(&self, index: i16) -> String {
        let all = self.levels.iter().rev().find_map(|l| l.shared.as_ref());
        all.and_then(|s| s.get(usize::try_from(index).ok()?).cloned()).unwrap_or("{StaticResource}".into())
    }

    fn type_name(&self, id: i16) -> String {
        let name = if id < 0 { nth(&known().types, id).map(str::to_string) } else { self.types.get(&id).cloned() };
        name.unwrap_or("Unknown".into())
    }

    fn type_value(&self, id: i16) -> String {
        format!("{{x:Type {}}}", short(&self.type_name(id)))
    }

    fn known_text(&self, id: i16) -> String {
        match id {
            -1 => "Name".into(),
            -2 => "Uid".into(),
            _ => self.texts.get(&id).cloned().unwrap_or_default(),
        }
    }

    /// The type that has a property, without its namespace, and its name.
    fn owned(&self, id: i16) -> Option<(String, String)> {
        if id < 0 {
            let (owner, name) = nth(&known().properties, id)?.split_once('.')?;
            return Some((owner.to_string(), name.to_string()));
        }
        let (owner, name) = self.properties.get(&id)?;
        Some((short(&self.type_name(*owner)).to_string(), name.clone()))
    }

    /// The name of a property, with the type that has it when that is not the
    /// type of the element.
    fn property(&self, id: i16) -> String {
        let Some((owner, name)) = self.owned(id) else { return "Unknown".into() };
        let element = self.levels.iter().rev().find(|l| l.role != Role::Given).map_or("", |l| l.element.kind.as_str());
        let attached = match ATTACHED.iter().find(|x| x.0 == owner) {
            Some((_, only)) => only.is_empty() || only.contains(&name.as_str()),
            None if owner == "ScrollViewer" => element != owner,
            // What another library adds to an element of WPF.
            None => is_of_wpf(element) && self.properties.get(&id).is_some_and(|p| !is_of_wpf(&self.type_name(p.0))),
        };
        if attached { format!("{owner}.{name}") } else { name }
    }

    /// `{StaticResource Name}` and others, from their numbers.
    fn extension(&self, by: i16, value: i16) -> String {
        const IS_TYPE: i16 = 0x4000;
        const IS_STATIC: i16 = 0x2000;
        let kind = (by & 0xfff) as usize;
        let fixed = || {
            let own = || self.owned(value).map(|(owner, name)| format!("{owner}.{name}"));
            format!("{{x:Static {}}}", system(value).or_else(own).unwrap_or("Unknown".into()))
        };
        let name = match kind {
            STATIC => return fixed(),
            TYPE => return self.type_value(value),
            TEMPLATE_BINDING => return format!("{{TemplateBinding {}}}", self.owned(value).map_or("Unknown".into(), |p| p.1)),
            STATIC_RESOURCE => "StaticResource",
            DYNAMIC_RESOURCE => "DynamicResource",
            _ => known().types.get(kind.wrapping_sub(1)).map_or("Unknown", |n| n.trim_end_matches("Extension")),
        };
        let value = if by & IS_TYPE != 0 {
            self.type_value(value)
        } else if by & IS_STATIC != 0 {
            fixed()
        } else {
            self.known_text(value)
        };
        format!("{{{name} {value}}}")
    }

    /// A value that its type wrote in a short form.
    fn short_form(&mut self, property: i16, by: i16, end: usize) -> Option<String> {
        const NAMED: i16 = 0x4000;
        let kind = (by & !NAMED) as usize;
        Some(match kind {
            BOOLEAN => (if self.byte()? == 1 { "True" } else { "False" }).to_string(),
            ENUMERATION => {
                let value = self.long()?;
                let name = self.owned(property).map(|p| p.1).unwrap_or_default();
                let values = known().values.get(name.as_str());
                values.and_then(|v| v.get(value as usize)).map_or(value.to_string(), |v| v.to_string())
            }
            PROPERTY => {
                let id = self.short()?;
                if by & NAMED != 0 {
                    format!("{}.{}", short(&self.type_name(id)), self.text()?)
                } else {
                    self.owned(id).map(|(_, name)| name)?
                }
            }
            BRUSH => match self.byte()? {
                1 => format!("#{:08X}", self.long()?),
                _ => self.text()?,
            },
            // Lists of points and drawings.
            _ => format!("{} bytes of a drawing", end.saturating_sub(self.at)),
        })
    }
}

impl Level {
    /// The element once all its records are read.
    fn finish(self) -> Element {
        if is_extension(&self.element) {
            let value = self.inline();
            return Element { kind: self.element.kind, properties: vec![("Value".into(), value)], ..Element::default() };
        }
        let mut out = self.element;
        if let Some(text) = &mut out.text {
            *text = text.split_whitespace().collect::<Vec<&str>>().join(" ");
        }
        out.text = out.text.filter(|t| !t.is_empty());
        // A value alone, such as a colour, is the text of its element.
        for p in out.properties.iter_mut().filter(|p| p.0.is_empty()) {
            p.0 = "Value".into();
        }
        out
    }

    /// `{Binding Name, Mode=OneWay}`
    fn inline(&self) -> String {
        let e = &self.element;
        let name = short(&e.kind);
        let name = match name.strip_suffix("Extension").unwrap_or(name) {
            special @ ("Type" | "Static" | "Null") => format!("x:{special}"),
            name => name.to_string(),
        };
        let given = self.given.iter().cloned();
        let set = e.properties.iter().map(|(name, value)| format!("{name}={value}"));
        let inside = e.children.iter().map(|c| format!("{}=...", short(&c.kind)));
        let all: Vec<String> = given.chain(set).chain(inside).collect();
        format!("{{{name} {}}}", all.join(", ")).replace(" }", "}")
    }
}

/// Whether the text of the window has the element as a value between braces.
fn is_extension(e: &Element) -> bool {
    let kind = short(&e.kind);
    kind.ends_with("Extension") || ["Binding", "RelativeSource", "ComponentResourceKey"].contains(&kind)
}

/// Whether a type is one of WPF. Most of them have a number instead of a name.
fn is_of_wpf(name: &str) -> bool {
    !name.contains('.') || name.starts_with("System.Windows.")
}

/// What the system gives: a colour, a font or a size.
fn system(id: i16) -> Option<String> {
    /// Numbers of the values, after those of their keys, for the first lists
    /// and for the colours that came later.
    const VALUES: i16 = 232;
    const LATER: i16 = 464;
    const LATER_VALUES: i16 = 481;
    let id = id.checked_neg().filter(|n| *n > 0)?;
    let (place, is_key) = match id {
        n if n <= VALUES => (n, true),
        n if n < LATER => (n - VALUES, false),
        n if n < LATER_VALUES => (n - VALUES + 1, true),
        n => (n - LATER_VALUES + VALUES + 1, false),
    };
    let name = nth(&known().system, -place).filter(|n| *n != "-")?;
    let owner = match place {
        ..=60 | 233.. => "SystemColors.",
        61..=93 => "SystemFonts.",
        94..=218 => "SystemParameters.",
        _ => "",
    };
    Some(format!("{owner}{name}{}", if is_key { "Key" } else { "" }))
}

/// An entry of a list whose first number is -1.
fn nth(list: &[&'static str], id: i16) -> Option<&'static str> {
    list.get(usize::from(id.unsigned_abs()).checked_sub(1)?).copied()
}

/// A type without its namespace.
pub fn short(name: &str) -> &str {
    name.rsplit(['.', '+']).next().unwrap_or(name)
}

impl Element {
    /// The text of the element that the user sees.
    pub fn shown(&self) -> Option<String> {
        self.text.as_ref().or(self.caption.as_ref().map(|c| &c.1)).filter(|t| !t.is_empty()).cloned()
    }
}
