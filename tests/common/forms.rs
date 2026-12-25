//! A small Visual Basic 6 program. No free compiler makes them, so this writes
//! one by hand: the tables of a project with a form, a module and a class, and
//! a few instructions for each function.

use std::collections::BTreeMap;

const BASE: u32 = 0x40_0000;
/// Everything is in one section.
const START: u32 = 0x1000;

/// Bytes with names for some places, and values that wait for them.
#[derive(Default)]
struct Writer {
    bytes: Vec<u8>,
    places: BTreeMap<String, u32>,
    /// Where to write the address of a place.
    addresses: Vec<(usize, String)>,
    /// The same for jumps and calls, which count from their end.
    distances: Vec<(usize, String)>,
}

impl Writer {
    fn at(&mut self, name: &str) {
        self.bytes.resize(self.bytes.len().next_multiple_of(4), 0);
        let place = BASE + START + self.bytes.len() as u32;
        assert!(self.places.insert(name.to_string(), place).is_none(), "{name} is there twice");
    }

    fn text(&mut self, text: &str) {
        self.at(&format!("\"{text}\""));
        self.bytes.extend(text.bytes().chain([0]));
    }

    /// A table of a given size. The values are places, or numbers of 2 or 4 bytes.
    fn table(&mut self, name: &str, size: usize, values: &[(usize, Value)]) {
        self.at(name);
        let start = self.bytes.len();
        self.bytes.resize(start + size, 0);
        for (offset, value) in values {
            let at = start + offset;
            match value {
                Value::At(place) => self.addresses.push((at, place.to_string())),
                Value::Text(text) => self.addresses.push((at, format!("\"{text}\""))),
                Value::Short(n) => self.bytes[at..at + 2].copy_from_slice(&n.to_le_bytes()),
                Value::Long(n) => self.bytes[at..at + 4].copy_from_slice(&n.to_le_bytes()),
            }
        }
    }

    fn addresses(&mut self, name: &str, places: &[&str]) {
        let values: Vec<(usize, Value)> = places.iter().enumerate().filter(|p| !p.1.is_empty()).map(|(i, p)| (4 * i, Value::At(p))).collect();
        self.table(name, 4 * places.len(), &values);
    }

    /// `E8` and `E9` followed by a name are a call and a jump.
    fn code(&mut self, name: &str, code: &[Code]) {
        self.at(name);
        for c in code {
            match c {
                Code::Bytes(b) => self.bytes.extend(*b),
                Code::Call(to) => self.relative(0xe8, to),
                Code::Jump(to) => self.relative(0xe9, to),
            }
        }
    }

    fn relative(&mut self, operation: u8, to: &str) {
        self.bytes.push(operation);
        self.distances.push((self.bytes.len(), to.to_string()));
        self.bytes.extend([0; 4]);
    }

    fn finish(mut self) -> (Vec<u8>, BTreeMap<String, u32>) {
        let place = |name: &str| *self.places.get(name).unwrap_or_else(|| panic!("no {name}"));
        for (at, name) in &self.addresses {
            self.bytes[*at..at + 4].copy_from_slice(&place(name).to_le_bytes());
        }
        for (at, name) in &self.distances {
            let next = BASE + START + *at as u32 + 4;
            self.bytes[*at..at + 4].copy_from_slice(&place(name).wrapping_sub(next).to_le_bytes());
        }
        (self.bytes, self.places)
    }
}

enum Value<'a> {
    At(&'a str),
    Text(&'a str),
    Short(u16),
    Long(u32),
}

enum Code<'a> {
    Bytes(&'a [u8]),
    Call(&'a str),
    Jump(&'a str),
}

/// A control in a compiled form: its number, its position among those that share
/// the name, and its properties.
fn record(name: &str, index: Option<u16>, kind: u8, properties: &[&[u8]]) -> Vec<u8> {
    let mut rest = vec![0];
    rest.extend(index.iter().flat_map(|i| i.to_le_bytes()));
    rest.extend(string(name));
    rest.push(kind);
    rest.extend(properties.concat());
    rest.push(0xff);
    let size = rest.len() as u32 + 4;
    let mut out = (size | u32::from(index.is_some()) << 31).to_le_bytes().to_vec();
    out.extend(rest);
    out
}

fn string(text: &str) -> Vec<u8> {
    [&(text.len() as u16).to_le_bytes(), text.as_bytes(), &[0]].concat()
}

fn property(number: u8, value: &[u8]) -> Vec<u8> {
    [&[number], value].concat()
}

/// The form: a button, two options that share a name, and a menu.
fn form() -> Vec<u8> {
    let caption = |number: u8, text: &str| property(number, &string(text));
    let position = |n: [i16; 4]| n.iter().flat_map(|n| n.to_le_bytes()).collect::<Vec<u8>>();
    let (first, next, up, menus, end) = ([1], [3], [2], [5], [4]);
    let option = |i: u16, text: &str| record("optKind", Some(i), 6, &[&caption(1, text), &property(2, &i.to_le_bytes())]);
    let mut out = vec![0xff, 0xcc];
    out.resize(0x5d, 0);
    let parts: &[&[u8]] = &[
        &record("frmMain", None, 13, &[&caption(1, "Accounts"), &property(3, &0xc0c0c0u32.to_le_bytes()), &property(38, &[0])]),
        &first,
        &record("fraKind", None, 3, &[&caption(1, "Kind")]),
        &first,
        &option(0, "Private"),
        &next,
        &option(1, "Shared"),
        &up,
        &next,
        &record("cmdGo", None, 4, &[&caption(1, "&Go"), &property(4, &position([120, 240, 1215, 375]))]),
        &up,
        &menus,
        &record("mnuFile", None, 19, &[&caption(3, "&File"), &property(7, &[])]),
        &up,
        &record("mnuOpen", None, 19, &[&caption(3, "&Open..."), &property(8, &15u16.to_le_bytes())]),
        &next,
        &end,
    ];
    out.extend(parts.concat());
    out
}

/// A control in the tables of its object, with the function of each event.
fn control(w: &mut Writer, object: &str, name: &str, events: u32, count: u16, handlers: &[(usize, &str)]) {
    let id = format!("{object}.{name}.id");
    w.table(&id, 16, &[(0, Value::Long(events))]);
    let sink = format!("{object}.{name}.sink");
    let handlers: Vec<(usize, Value)> = handlers.iter().map(|(slot, f)| (0x18 + 4 * slot, Value::At(f))).collect();
    w.table(&sink, 0x18 + 4 * usize::from(count), &handlers);
}

/// Makes the program, and gives the address of each function by its name. With
/// `native`, it has machine code; without, the code of the runtime.
pub fn program(native: bool) -> (Vec<u8>, BTreeMap<String, u32>) {
    use Value::{At, Long, Short, Text};
    let mut w = Writer::default();
    for text in ["Accounts", "frmMain", "modTools", "Counter", "Form", "cmdGo", "optKind", "mnuOpen", "Total", "Value", "MSVBVM60.DLL"] {
        w.text(text);
    }

    // The code: push ebp; mov ebp, esp ... pop ebp; ret n
    const ENTER: Code = Code::Bytes(&[0x55, 0x8b, 0xec]);
    let store = |n: u8| [0xc7, 0x05, 0x00, 0x18, 0x40, 0x00, n, 0, 0, 0];
    let leave = |arguments: u8| [0x5d, 0xc2, 4 * arguments, 0];
    w.code("start code", &[]);
    w.code("frmMain_cmdGo_Click", &[ENTER, Code::Bytes(&[0x6a, 7]), Code::Call("helper"), Code::Bytes(&[0x33, 0xc0]), Code::Bytes(&leave(1))]);
    w.code("frmMain_Form_Load", &[ENTER, Code::Bytes(&store(1)), Code::Bytes(&[0x33, 0xc0]), Code::Bytes(&leave(1))]);
    w.code("frmMain_optKind_Click", &[ENTER, Code::Bytes(&store(2)), Code::Bytes(&[0x33, 0xc0]), Code::Bytes(&leave(2))]);
    w.code("frmMain_mnuOpen_Click", &[ENTER, Code::Bytes(&store(3)), Code::Bytes(&[0x33, 0xc0]), Code::Bytes(&leave(1))]);
    w.code("frmMain_Total", &[ENTER, Code::Bytes(&store(4)), Code::Bytes(&[0x33, 0xc0]), Code::Bytes(&leave(2))]);
    w.code("private", &[ENTER, Code::Bytes(&store(5)), Code::Bytes(&[0x33, 0xc0]), Code::Bytes(&leave(1))]);
    w.code("modTools_Main", &[ENTER, Code::Bytes(&[0x6a, 9]), Code::Call("helper"), Code::Bytes(&[0x5d, 0xc3])]);
    w.code("helper", &[ENTER, Code::Bytes(&[0x8b, 0x45, 8, 0x01, 0x05, 0x00, 0x18, 0x40, 0x00]), Code::Bytes(&leave(1))]);
    w.code("Counter_get_Value", &[ENTER, Code::Bytes(&store(6)), Code::Bytes(&[0x33, 0xc0]), Code::Bytes(&leave(2))]);
    w.code("Counter_let_Value", &[ENTER, Code::Bytes(&store(7)), Code::Bytes(&[0x33, 0xc0]), Code::Bytes(&leave(2))]);
    w.code("empty_procedure", &[Code::Bytes(&[0x33, 0xc0, 0xc2, 4, 0])]);
    w.code("end code", &[]);

    // What the runtime calls: jumps to the functions, from the tables.
    let form = ["frmMain_Total", "frmMain_cmdGo_Click", "frmMain_Form_Load", "frmMain_optKind_Click", "frmMain_mnuOpen_Click", "private"];
    let class = ["Counter_get_Value", "Counter_let_Value", "empty_procedure"];
    for f in form.iter().chain(&class) {
        w.code(&format!("to {f}"), &[Code::Jump(f)]);
    }
    for f in ["frmMain_cmdGo_Click", "frmMain_Form_Load", "frmMain_optKind_Click", "frmMain_mnuOpen_Click"] {
        w.code(&format!("event {f}"), &[Code::Bytes(&[0x81, 0x6c, 0x24, 4, 0x33, 0, 0, 0]), Code::Jump(f)]);
    }
    w.addresses("frmMain.links", &form.map(|f| format!("to {f}")).each_ref().map(String::as_str));
    w.addresses("Counter.links", &class.map(|f| format!("to {f}")).each_ref().map(String::as_str));

    // The identifier of the events of an array of controls is the next one.
    let controls: [(&str, u32, u16, usize, &str); 4] = [
        ("cmdGo", 0x33ad_4ef2, 17, 0, "event frmMain_cmdGo_Click"),
        ("Form", 0x33ad_4f3a, 31, 6, "event frmMain_Form_Load"),
        ("optKind", 0x33ad_4f03, 18, 0, "event frmMain_optKind_Click"),
        ("mnuOpen", 0x33ad_4f6a, 1, 0, "event frmMain_mnuOpen_Click"),
    ];
    for (name, id, count, slot, f) in controls {
        control(&mut w, "frmMain", name, id, count, &[(slot, f)]);
    }
    let mut rows = Vec::new();
    let names = controls.map(|c| (format!("frmMain.{}.id", c.0), format!("frmMain.{}.sink", c.0)));
    for (i, (c, (id, sink))) in controls.iter().zip(&names).enumerate() {
        let row = 0x28 * i;
        rows.extend([(row + 2, Short(c.2)), (row + 8, At(id)), (row + 0x18, At(sink)), (row + 0x20, Text(c.0))]);
    }
    w.table("frmMain.controls", 0x28 * controls.len(), &rows);

    // The names of what is public, and the place of each one in its object.
    w.table("frmMain.names", 4, &[(0, Text("Total"))]);
    w.table("Total", 0x20, &[(2, Short(0x6f8))]);
    w.addresses("frmMain.types", &["Total"]);
    w.table("Counter.names", 8, &[(0, Text("Value")), (4, Text("Value"))]);
    w.table("get Value", 0x20, &[(0, Short(1)), (2, Short(0x1c))]);
    w.table("let Value", 0x20, &[(0, Short(2)), (2, Short(0x20))]);
    w.addresses("Counter.types", &["get Value", "let Value"]);
    w.table("frmMain.private", 0x40, &[(0x18, At("frmMain.types"))]);
    w.table("Counter.private", 0x40, &[(0x18, At("Counter.types"))]);

    const MORE: usize = 0x38;
    w.table(
        "frmMain.info",
        0x80,
        &[(0xc, At("frmMain.private")), (MORE + 0x20, Long(4)), (MORE + 0x24, At("frmMain.controls")), (MORE + 0x28, Short(6)), (MORE + 0x30, At("frmMain.links"))],
    );
    w.table("modTools.info", 0x38, &[(0xc, Long(u32::MAX))]);
    w.table("Counter.info", 0x80, &[(0xc, At("Counter.private")), (MORE + 0x28, Short(3)), (MORE + 0x30, At("Counter.links"))]);
    let objects = [("frmMain", 1, Some("frmMain.names"), 0x18083), ("modTools", 0, None, 0x18001), ("Counter", 2, Some("Counter.names"), 0x118003)];
    let infos = objects.map(|o| format!("{}.info", o.0));
    let mut rows = Vec::new();
    for (i, (name, methods, names, flags)) in objects.iter().enumerate() {
        let row = 0x30 * i;
        rows.extend([(row, At(&infos[i])), (row + 0x18, Text(name)), (row + 0x1c, Long(*methods)), (row + 0x28, Long(*flags))]);
        rows.extend(names.map(|n| (row + 0x20, At(n))));
    }
    w.table("objects", 0x30 * objects.len(), &rows);
    w.table("object table", 0x54, &[(0x2a, Short(3)), (0x30, At("objects")), (0x40, Text("Accounts"))]);
    let kind = u32::from(native);
    w.table("project", 0x240, &[(4, At("object table")), (0xc, At("start code")), (0x10, At("end code")), (0x20, Long(kind))]);

    let form = self::form();
    w.at("form data");
    w.bytes.extend(&form);
    w.table("forms", 0x50, &[(0, Long(0x50)), (0x40, Long(form.len() as u32)), (0x48, At("form data"))]);
    w.table("header", 0x80, &[(0, Long(u32::from_le_bytes(*b"VB5!"))), (0x2c, At("modTools_Main")), (0x30, At("project")), (0x44, Short(1)), (0x4c, At("forms"))]);

    // The only import is the runtime, which never comes back to the program.
    w.code("runtime", &[Code::Bytes(&[0xff, 0x25])]);
    w.addresses.push((w.bytes.len(), "imported".into()));
    w.bytes.extend([0; 4]);
    w.code("entry", &[Code::Bytes(&[0x68])]);
    w.addresses.push((w.bytes.len(), "header".into()));
    w.bytes.extend([0; 4]);
    w.relative(0xe8, "runtime");
    w.table("imported", 8, &[(0, Long(0x8000_0000 | 100))]);
    w.table("import table", 40, &[]);
    let imports = w.bytes.len() - 40;
    let (mut content, places) = w.finish();
    let relative = |name: &str| places[name] - BASE;
    content[imports + 12..imports + 16].copy_from_slice(&relative("\"MSVBVM60.DLL\"").to_le_bytes());
    content[imports + 16..imports + 20].copy_from_slice(&relative("imported").to_le_bytes());
    (executable(&content, relative("entry"), relative("import table")), places)
}

/// A Windows program of one section.
fn executable(content: &[u8], entry: u32, imports: u32) -> Vec<u8> {
    const HEADERS: usize = 0x200;
    let size = content.len().next_multiple_of(0x200);
    let mut out = vec![0; HEADERS + size];
    let mut put = |at: usize, value: u32, bytes: usize| out[at..at + bytes].copy_from_slice(&value.to_le_bytes()[..bytes]);
    put(0, 0x5a4d, 2);
    put(0x3c, 0x40, 4);
    put(0x40, 0x4550, 4);
    // Processor, sections, size of the next header, kind of file.
    for (at, value) in [(0x44, 0x14c), (0x46, 1), (0x54, 0xe0), (0x56, 0x10f)] {
        put(at, value, 2);
    }
    const OPTIONAL: usize = 0x58;
    put(OPTIONAL, 0x10b, 2);
    let values = [(0x10, entry), (0x14, START), (0x1c, BASE), (0x20, 0x1000), (0x24, 0x200), (0x38, START + 0x10000), (0x3c, HEADERS as u32), (0x5c, 16), (0x68, imports), (0x6c, 40)];
    for (at, value) in values {
        put(OPTIONAL + at, value, 4);
    }
    put(OPTIONAL + 0x44, 2, 2);
    const SECTION: usize = OPTIONAL + 0xe0;
    let values = [(0, u32::from_le_bytes(*b".tex")), (4, u32::from(b't')), (8, size as u32), (0xc, START), (0x10, size as u32), (0x14, HEADERS as u32), (0x24, 0xe000_0020)];
    for (at, value) in values {
        put(SECTION + at, value, 4);
    }
    out[HEADERS..HEADERS + content.len()].copy_from_slice(content);
    out
}
