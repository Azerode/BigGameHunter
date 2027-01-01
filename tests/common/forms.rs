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

    /// A text of the source: its size, 2 bytes for each letter, and a zero.
    fn constant(&mut self, text: &str) {
        self.at(&format!("size of {text}"));
        self.bytes.extend((2 * text.len() as u32).to_le_bytes());
        self.at(&format!("L\"{text}\""));
        self.bytes.extend(text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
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
                Code::Address(of) => {
                    self.addresses.push((self.bytes.len(), of.to_string()));
                    self.bytes.extend([0; 4]);
                }
                Code::Library(name) => {
                    self.bytes.extend([0xff, 0x15]);
                    self.addresses.push((self.bytes.len(), name.to_string()));
                    self.bytes.extend([0; 4]);
                }
                Code::Here(name) => {
                    self.places.insert(name.to_string(), BASE + START + self.bytes.len() as u32);
                }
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
    /// The address of a place, in the middle of an instruction.
    Address(&'a str),
    /// A call to a function of the runtime.
    Library(&'a str),
    /// A name for this place.
    Here(&'a str),
}

/// Functions of the runtime, with their number.
const LIBRARY: [(&str, u32); 19] = [
    ("start", 100),
    ("FpI4", 125),
    ("FreeObj", 129),
    ("StrMove", 139),
    ("ForEachCollObj", 240),
    ("I4Var", 273),
    ("NextEachCollObj", 344),
    ("Resume", 391),
    ("VarForInit", 464),
    ("VarForNext", 465),
    ("FreeStrList", 244),
    ("ExitProc", 223),
    ("HresultCheckObj", 258),
    ("LateIdSt", 290),
    ("LateMemSt", 323),
    ("ObjSet", 349),
    ("OnError", 352),
    ("StrCat", 405),
    ("StrI4", 418),
];

/// A control in a compiled form: its number, its position among those that share
/// the name, and its properties.
fn record(number: u8, name: &str, index: Option<u16>, kind: u8, properties: &[&[u8]]) -> Vec<u8> {
    let mut rest = vec![number];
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
    let option = |i: u16, text: &str| record(2, "optKind", Some(i), 6, &[&caption(1, text), &property(2, &i.to_le_bytes())]);
    let mut out = vec![0xff, 0xcc];
    out.resize(0x5d, 0);
    let parts: &[&[u8]] = &[
        &record(0, "frmMain", None, 13, &[&caption(1, "Accounts"), &property(3, &0xc0c0c0u32.to_le_bytes()), &property(38, &[0])]),
        &first,
        &record(1, "fraKind", None, 3, &[&caption(1, "Kind")]),
        &first,
        &option(0, "Private"),
        &next,
        &option(1, "Shared"),
        &up,
        &next,
        &record(3, "cmdGo", None, 4, &[&caption(1, "&Go"), &property(4, &position([120, 240, 1215, 375]))]),
        &up,
        &menus,
        &record(4, "mnuFile", None, 19, &[&caption(3, "&File"), &property(7, &[])]),
        &up,
        &record(5, "mnuOpen", None, 19, &[&caption(3, "&Open..."), &property(8, &15u16.to_le_bytes())]),
        &next,
        &end,
    ];
    out.extend(parts.concat());
    out
}

/// An identifier, by its first number and the 12 bytes after it.
fn identifier(w: &mut Writer, name: &str, first: u32, rest: [u32; 3]) {
    w.table(name, 16, &[(0, Value::Long(first)), (4, Value::Long(rest[0])), (8, Value::Long(rest[1])), (12, Value::Long(rest[2]))]);
}

/// The classes that other makers wrote: one from a file that comes with the
/// program, and a list of Windows, for which the compiler made an identifier.
fn others(w: &mut Writer) {
    const LIST: [u32; 3] = [0x11d1_858b, 0xc000_6ab1, 0x2836_28f0];
    identifier(w, "Gauge", super::typelib::GAUGE[0], [super::typelib::GAUGE[1], super::typelib::GAUGE[2], super::typelib::GAUGE[3]]);
    w.table("kind of other", 8, &[(4, Value::At("Gauge"))]);
    identifier(w, "ListView", 0x1234_5678, [1, 2, 3]);
    w.table("kind of list", 8, &[(4, Value::At("ListView"))]);
    let mut control = vec![(0, Value::Long(0xa0)), (0x2c, Value::Long(0x88)), (0x58, Value::Long(0xbdd1_f049)), (0x78, Value::Long(0x1234_5678))];
    control.extend((1..4).map(|i| (0x78 + 4 * i, Value::Long(i as u32))));
    control.extend(LIST.iter().enumerate().map(|(i, n)| (0x5c + 4 * i, Value::Long(*n))));
    let name = b"MSComctlLib.ListView";
    control.extend(name.chunks(4).enumerate().map(|(i, c)| (0x88 + 4 * i, Value::Long(u32::from_le_bytes(c.try_into().unwrap())))));
    w.table("controls of others", 0xa0, &control);
}

/// What a menu does with the objects of other makers. Its source:
///
/// ```text
/// other.Level = 5
/// other.Zero = 3
/// list.Refresh
/// watched.Start ' of an unknown class: Private WithEvents watched As Clock
/// ```
fn menu(w: &mut Writer) {
    use Code::{Bytes, Library};
    let code = [
        // push ebp; mov ebp, esp; push esi; mov esi, [ebp+8]
        Bytes(&[0x55, 0x8b, 0xec, 0x56, 0x8b, 0x75, 8]),
        // mov eax, [esi+0x3c]; push 5; push eax; mov ecx, [eax]; call [ecx+0x20]
        Bytes(&[0x8b, 0x46, 0x3c, 0x6a, 5, 0x50, 0x8b, 0x08, 0xff, 0x51, 0x20]),
        // sub esp, 16; mov ecx, esp; mov [ecx], 2; mov [ecx+8], 3; push 7; push [esi+0x3c]
        Bytes(&[0x83, 0xec, 16, 0x8b, 0xcc, 0xc7, 0x01, 2, 0, 0, 0, 0xc7, 0x41, 8, 3, 0, 0, 0, 0x6a, 7, 0xff, 0x76, 0x3c]),
        Library("LateIdSt"),
        // mov eax, [esi+0x40]; push eax; mov ecx, [eax]; call [ecx+0x11c]
        Bytes(&[0x8b, 0x46, 0x40, 0x50, 0x8b, 0x08, 0xff, 0x91, 0x1c, 1, 0, 0]),
        // mov eax, [esi+0x44]; push eax; mov ecx, [eax]; call [ecx+0x1c]
        Bytes(&[0x8b, 0x46, 0x44, 0x50, 0x8b, 0x08, 0xff, 0x51, 0x1c]),
        // xor eax, eax; pop esi; pop ebp; ret 4
        Bytes(&[0x33, 0xc0, 0x5e, 0x5d, 0xc2, 4, 0]),
    ];
    w.code("frmMain_mnuOpen_Click", &code);
}

/// A control in the tables of its object, with the function of each event.
fn control(w: &mut Writer, object: &str, name: &str, events: u32, count: u16, handlers: &[(usize, &str)]) {
    let id = format!("{object}.{name}.id");
    w.table(&id, 16, &[(0, Value::Long(events))]);
    let sink = format!("{object}.{name}.sink");
    let handlers: Vec<(usize, Value)> = handlers.iter().map(|(slot, f)| (0x18 + 4 * slot, Value::At(f))).collect();
    w.table(&sink, 0x18 + 4 * usize::from(count), &handlers);
}

/// The texts and tables of `method`.
fn constants(w: &mut Writer) {
    w.constant("Total: ");
    w.constant("Visible");
    // What the errors of the method need, and the place of `failed`.
    w.table("errors", 0x14, &[(0, Value::Long(0x10)), (0x10, Value::At("places of errors"))]);
    w.table("places of errors", 0xc, &[(4, Value::Long(1)), (8, Value::At("failed"))]);
    w.table("CommandButton", 16, &[(0, Value::Long(0x33ad_4ef1)), (4, Value::Long(0x11cf_6699)), (8, Value::Long(0xaa00_0cb7)), (12, Value::Long(0x93d3_6000))]);
}

/// A method with what the compiler adds everywhere. Its source:
///
/// ```text
/// On Error GoTo failed
/// cmdGo.Caption = "Total: " & CStr(count)
/// other.Visible = True
/// count = CLng(size)
/// count = Total()
/// Exit Sub
/// failed:
/// count = 7
/// ```
fn method(w: &mut Writer) {
    use Code::{Address, Bytes, Here, Library};
    let code = [
        // push ebp; mov ebp, esp; sub esp, 0x14; push ...; mov eax, fs:[0]; push eax; mov fs:[0], esp
        Bytes(&[0x55, 0x8b, 0xec, 0x83, 0xec, 0x14, 0x68]),
        Address("runtime"),
        Bytes(&[0x64, 0xa1, 0, 0, 0, 0, 0x50, 0x64, 0x89, 0x25, 0, 0, 0, 0]),
        // sub esp, 0x20; push ebx; push esi; push edi; mov [ebp-0x14], esp; mov [ebp-0x10], ...
        Bytes(&[0x83, 0xec, 0x20, 0x53, 0x56, 0x57, 0x89, 0x65, 0xec, 0xc7, 0x45, 0xf0]),
        Address("errors"),
        // xor edi, edi; mov [ebp-8], edi; mov esi, [ebp+8]; the variables: 0; push 1
        Bytes(&[0x33, 0xff, 0x89, 0x7d, 0xf8, 0x8b, 0x75, 8, 0x89, 0x7d, 0xdc, 0x89, 0x7d, 0xd8, 0x89, 0x7d, 0xd4, 0x89, 0x7d, 0xd0, 0x6a, 1]),
        Library("OnError"),
        // mov eax, [esi]; push esi; call [eax+0x304]; push eax; lea ecx, [ebp-0x2c]; push ecx
        Bytes(&[0x8b, 0x06, 0x56, 0xff, 0x90, 0x04, 0x03, 0, 0, 0x50, 0x8d, 0x4d, 0xd4, 0x51]),
        Library("ObjSet"),
        // mov ebx, eax; push ...
        Bytes(&[0x8b, 0xd8, 0x68]),
        Address("L\"Total: \""),
        // push [esi+0x34]
        Bytes(&[0xff, 0x76, 0x34]),
        Library("StrI4"),
        // mov edx, eax; lea ecx, [ebp-0x28]
        Bytes(&[0x8b, 0xd0, 0x8d, 0x4d, 0xd8]),
        Library("StrMove"),
        Bytes(&[0x50]),
        Library("StrCat"),
        // mov edx, eax; lea ecx, [ebp-0x24]
        Bytes(&[0x8b, 0xd0, 0x8d, 0x4d, 0xdc]),
        Library("StrMove"),
        // mov ecx, [ebx]; push eax; push ebx; call [ecx+0x54]; fnclex; cmp eax, edi; jge +15; push 0x54; push ...
        Bytes(&[0x8b, 0x0b, 0x50, 0x53, 0xff, 0x51, 0x54, 0xdb, 0xe2, 0x3b, 0xc7, 0x7d, 15, 0x6a, 0x54, 0x68]),
        Address("CommandButton"),
        // push ebx; push eax
        Bytes(&[0x53, 0x50]),
        Library("HresultCheckObj"),
        // lea ecx, [ebp-0x24]; push ecx; lea edx, [ebp-0x28]; push edx; push 2
        Bytes(&[0x8d, 0x4d, 0xdc, 0x51, 0x8d, 0x55, 0xd8, 0x52, 0x6a, 2]),
        Library("FreeStrList"),
        // add esp, 12; lea ecx, [ebp-0x2c]
        Bytes(&[0x83, 0xc4, 12, 0x8d, 0x4d, 0xd4]),
        Library("FreeObj"),
        // sub esp, 16; mov ecx, esp; mov [ecx], 11; mov [ecx+8], -1; push ...
        Bytes(&[0x83, 0xec, 16, 0x8b, 0xcc, 0xc7, 0x01, 11, 0, 0, 0, 0xc7, 0x41, 8, 0xff, 0xff, 0xff, 0xff, 0x68]),
        Address("L\"Visible\""),
        // push [esi+0x3c]
        Bytes(&[0xff, 0x76, 0x3c]),
        Library("LateMemSt"),
        // fld dword [esi+0x38]
        Bytes(&[0xd9, 0x46, 0x38]),
        Library("FpI4"),
        // mov [esi+0x34], eax; mov eax, [esi]; lea ecx, [ebp-0x30]; push ecx; push esi; call [eax+0x6f8]
        Bytes(&[0x89, 0x46, 0x34, 0x8b, 0x06, 0x8d, 0x4d, 0xd0, 0x51, 0x56, 0xff, 0x90, 0xf8, 6, 0, 0]),
        // cmp eax, edi; jge +18; push 0x6f8; push ...
        Bytes(&[0x3b, 0xc7, 0x7d, 18, 0x68, 0xf8, 6, 0, 0, 0x68]),
        Address("frmMain.names"),
        // push esi; push eax
        Bytes(&[0x56, 0x50]),
        Library("HresultCheckObj"),
        // mov eax, [ebp-0x30]; mov [esi+0x34], eax; jmp +10
        Bytes(&[0x8b, 0x45, 0xd0, 0x89, 0x46, 0x34, 0xeb, 10]),
        Here("failed"),
        // mov eax, [ebp+8]; mov [eax+0x34], 7
        Bytes(&[0x8b, 0x45, 8, 0xc7, 0x40, 0x34, 7, 0, 0, 0]),
        Library("ExitProc"),
        // What is freed at the end is a function inside the function: push ...; lea ecx, [ebp-0x2c]
        Bytes(&[0x68]),
        Address("end of the method"),
        Bytes(&[0x8d, 0x4d, 0xd4]),
        Library("FreeObj"),
        Bytes(&[0xc3]),
        Here("end of the method"),
        // mov ecx, [ebp-0x1c]; pop edi; pop esi; mov fs:[0], ecx; pop ebx; mov esp, ebp; pop ebp; ret 4
        Bytes(&[0x8b, 0x4d, 0xe4, 0x5f, 0x5e, 0x64, 0x89, 0x0d, 0, 0, 0, 0, 0x5b, 0x8b, 0xe5, 0x5d, 0xc2, 4, 0]),
    ];
    w.code("private", &code);
}

/// Many values with the same code: a table of bytes says which case each one
/// is, and a second table where its code is. Its source:
///
/// ```text
/// Select Case value
/// Case 10, 12, 13: total = 1
/// Case 14: total = 2
/// End Select
/// ```
fn choice(w: &mut Writer) {
    use Code::{Address, Bytes, Here};
    let code = [
        // push ebp; mov ebp, esp; mov eax, [ebp+12]; add eax, -10; cmp eax, 4; ja +37
        Bytes(&[0x55, 0x8b, 0xec, 0x8b, 0x45, 12, 0x83, 0xc0, 0xf6, 0x83, 0xf8, 4, 0x77, 37]),
        // xor ecx, ecx; mov cl, [eax+...]; jmp [ecx*4+...]
        Bytes(&[0x33, 0xc9, 0x8a, 0x88]),
        Address("cases"),
        Bytes(&[0xff, 0x24, 0x8d]),
        Address("places of cases"),
        Here("first case"),
        Bytes(&[0xc7, 0x05, 0x00, 0x18, 0x40, 0x00, 1, 0, 0, 0, 0xeb, 10]),
        Here("second case"),
        Bytes(&[0xc7, 0x05, 0x00, 0x18, 0x40, 0x00, 2, 0, 0, 0]),
        Here("no case"),
        // xor eax, eax; pop ebp; ret 8
        Bytes(&[0x33, 0xc0, 0x5d, 0xc2, 8, 0]),
    ];
    w.code("Counter_let_Value", &code);
    w.addresses("places of cases", &["first case", "second case", "no case"]);
    w.at("cases");
    w.bytes.extend([0, 2, 0, 0, 1]);
}

/// Statements that are calls to the runtime. Their source:
///
/// ```text
/// On Error Resume Next
/// For i = 1 To 7
///     total = total + CLng(i)
/// Next
/// On Error GoTo 0
/// For Each item In list
///     total = total + item
/// Next
/// ```
fn loops(w: &mut Writer) {
    use Code::{Address, Bytes, Library};
    let code = [
        // push ebp; mov ebp, esp; sub esp, 0x68; push esi; push -1
        Bytes(&[0x55, 0x8b, 0xec, 0x83, 0xec, 0x68, 0x56, 0x6a, 0xff]),
        Library("OnError"),
        // The counter: mov word [ebp-0x10], 0. The numbers 1, 7 and 1: mov word [ebp-0x40], 2; mov [ebp-0x38], 1...
        Bytes(&[0x66, 0xc7, 0x45, 0xf0, 0, 0]),
        Bytes(&[0x66, 0xc7, 0x45, 0xc0, 2, 0, 0xc7, 0x45, 0xc8, 1, 0, 0, 0]),
        Bytes(&[0x66, 0xc7, 0x45, 0xb0, 2, 0, 0xc7, 0x45, 0xb8, 7, 0, 0, 0]),
        Bytes(&[0x66, 0xc7, 0x45, 0xa0, 2, 0, 0xc7, 0x45, 0xa8, 1, 0, 0, 0]),
        // The step, the last value, the first one, two places to keep them, the counter: lea eax, [ebp-0x60]; push eax...
        Bytes(&[0x8d, 0x45, 0xa0, 0x50, 0x8d, 0x45, 0xb0, 0x50, 0x8d, 0x45, 0xc0, 0x50]),
        Bytes(&[0x8d, 0x45, 0xd0, 0x50, 0x8d, 0x45, 0xe0, 0x50, 0x8d, 0x45, 0xf0, 0x50]),
        Library("VarForInit"),
        // xor esi, esi; cmp eax, esi; je +36
        Bytes(&[0x33, 0xf6, 0x3b, 0xc6, 0x74, 36]),
        // lea ecx, [ebp-0x10]; push ecx
        Bytes(&[0x8d, 0x4d, 0xf0, 0x51]),
        Library("I4Var"),
        // add [0x401800], eax; lea eax, [ebp-0x30]; push eax...
        Bytes(&[0x01, 0x05, 0x00, 0x18, 0x40, 0x00, 0x8d, 0x45, 0xd0, 0x50, 0x8d, 0x45, 0xe0, 0x50, 0x8d, 0x45, 0xf0, 0x50]),
        Library("VarForNext"),
        // jmp -40; push 0
        Bytes(&[0xeb, 0xd8, 0x6a, 0]),
        Library("OnError"),
        // push [ebp+8]; lea eax, [ebp-0x68]; push eax; lea eax, [ebp-0x64]; push eax; push ...
        Bytes(&[0xff, 0x75, 8, 0x8d, 0x45, 0x98, 0x50, 0x8d, 0x45, 0x9c, 0x50, 0x68]),
        Address("CommandButton"),
        Library("ForEachCollObj"),
        // test eax, eax; je +32
        Bytes(&[0x85, 0xc0, 0x74, 32]),
        // mov eax, [ebp-0x68]; add [0x401800], eax; lea eax, [ebp-0x68]; push eax; lea eax, [ebp-0x64]; push eax; push ...
        Bytes(&[0x8b, 0x45, 0x98, 0x01, 0x05, 0x00, 0x18, 0x40, 0x00, 0x8d, 0x45, 0x98, 0x50, 0x8d, 0x45, 0x9c, 0x50, 0x68]),
        Address("CommandButton"),
        Library("NextEachCollObj"),
        // test eax, eax; jne -32
        Bytes(&[0x85, 0xc0, 0x75, 0xe0]),
        // pop esi; mov esp, ebp; pop ebp; ret 4
        Bytes(&[0x5e, 0x8b, 0xe5, 0x5d, 0xc2, 4, 0]),
    ];
    w.code("loops", &code);
}

/// Makes the program, and gives the address of each function by its name. With
/// `native`, it has machine code; without, the code of the runtime.
pub fn program(native: bool) -> (Vec<u8>, BTreeMap<String, u32>) {
    use Value::{At, Long, Short, Text};
    let mut w = Writer::default();
    for text in ["Accounts", "frmMain", "modTools", "Counter", "Form", "cmdGo", "optKind", "mnuOpen", "Total", "Value", "count", "other", "list", "watched", "MSVBVM60.DLL"] {
        w.text(text);
    }

    constants(&mut w);
    others(&mut w);

    // The code: push ebp; mov ebp, esp ... pop ebp; ret n
    const ENTER: Code = Code::Bytes(&[0x55, 0x8b, 0xec]);
    let store = |n: u8| [0xc7, 0x05, 0x00, 0x18, 0x40, 0x00, n, 0, 0, 0];
    let leave = |arguments: u8| [0x5d, 0xc2, 4 * arguments, 0];
    w.code("start code", &[]);
    w.code("frmMain_cmdGo_Click", &[ENTER, Code::Bytes(&[0x6a, 7]), Code::Call("helper"), Code::Bytes(&[0x33, 0xc0]), Code::Bytes(&leave(1))]);
    w.code("frmMain_Form_Load", &[ENTER, Code::Bytes(&store(1)), Code::Bytes(&[0x33, 0xc0]), Code::Bytes(&leave(1))]);
    w.code("frmMain_optKind_Click", &[ENTER, Code::Bytes(&store(2)), Code::Bytes(&[0x33, 0xc0]), Code::Bytes(&leave(2))]);
    menu(&mut w);
    w.code("frmMain_Total", &[ENTER, Code::Bytes(&store(4)), Code::Bytes(&[0x33, 0xc0]), Code::Bytes(&leave(2))]);
    method(&mut w);
    w.code("modTools_Main", &[ENTER, Code::Bytes(&[0x6a, 9]), Code::Call("helper"), Code::Bytes(&[0x6a, 5]), Code::Call("loops"), Code::Bytes(&[0x5d, 0xc3])]);
    loops(&mut w);
    w.code("helper", &[ENTER, Code::Bytes(&[0x8b, 0x45, 8, 0x01, 0x05, 0x00, 0x18, 0x40, 0x00]), Code::Bytes(&leave(1))]);
    w.code("Counter_get_Value", &[ENTER, Code::Bytes(&store(6)), Code::Bytes(&[0x33, 0xc0]), Code::Bytes(&leave(2))]);
    choice(&mut w);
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
    // A variable that receives events, with the place of what listens.
    let row = 0x28 * controls.len();
    rows.extend([(row, Short(0xe)), (row + 4, Long(0x48)), (row + 0x20, Text("watched"))]);
    w.table("frmMain.controls", row + 0x28, &rows);

    // The names of what is public, and the place of each one in its object.
    w.table("frmMain.names", 4, &[(0, Text("Total"))]);
    w.table("Total", 0x24, &[(0, Short(0x104)), (2, Short(0x6f8)), (0x20, Long(0x2800))]);
    w.addresses("frmMain.types", &["Total"]);
    w.table("Counter.names", 8, &[(0, Text("Value")), (4, Text("Value"))]);
    w.table("get Value", 0x20, &[(0, Short(1)), (2, Short(0x1c))]);
    w.table("let Value", 0x24, &[(0, Short(6)), (2, Short(0x20)), (0x20, Long(0x800))]);
    w.addresses("Counter.types", &["get Value", "let Value"]);
    // Its public variables: the two places that read and change each one.
    w.table("count", 0x20, &[(0, Text("count")), (0xc, Long(0x6003_0000)), (0x12, Short(0x700)), (0x14, Long(0x34)), (0x18, Long(8))]);
    w.table("other", 0x20, &[(0, Text("other")), (0xc, Long(0x6003_0001)), (0x12, Short(0x708)), (0x14, Long(0x3c)), (0x18, Long(0x1c)), (0x1c, At("kind of other"))]);
    w.table("list", 0x20, &[(0, Text("list")), (0xc, Long(0x6003_0002)), (0x12, Short(0x714)), (0x14, Long(0x40)), (0x18, Long(0x1c)), (0x1c, At("kind of list"))]);
    w.addresses("frmMain.variables", &["count", "other", "list"]);
    w.table("frmMain.private", 0x40, &[(0x10, Short(3)), (0x18, At("frmMain.types")), (0x20, At("frmMain.variables"))]);
    w.table("Counter.private", 0x40, &[(0x18, At("Counter.types"))]);

    const MORE: usize = 0x38;
    w.table(
        "frmMain.info",
        0x80,
        &[(0xc, At("frmMain.private")), (MORE + 0x20, Long(5)), (MORE + 0x24, At("frmMain.controls")), (MORE + 0x28, Short(6)), (MORE + 0x30, At("frmMain.links"))],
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
    w.table("header", 0x80, &[(0, Long(u32::from_le_bytes(*b"VB5!"))), (0x2c, At("modTools_Main")), (0x30, At("project")), (0x44, Short(1)), (0x46, Short(1)), (0x4c, At("forms")), (0x50, At("controls of others"))]);

    // The only import is the runtime, which never comes back to the program.
    w.code("runtime", &[Code::Bytes(&[0xff, 0x25])]);
    w.addresses.push((w.bytes.len(), "imported".into()));
    w.bytes.extend([0; 4]);
    w.code("entry", &[Code::Bytes(&[0x68])]);
    w.addresses.push((w.bytes.len(), "header".into()));
    w.bytes.extend([0; 4]);
    w.relative(0xe8, "runtime");
    w.at("imported");
    for (name, number) in LIBRARY {
        w.table(name, 4, &[(0, Long(0x8000_0000 | number))]);
    }
    w.bytes.extend([0; 4]);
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
