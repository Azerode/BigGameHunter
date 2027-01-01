//! The tables where a program describes its project: forms, modules and
//! classes, with their functions.

use super::events::Events;
use super::form::Kinds;
use super::libraries;
use super::members;
use super::reader::Reader;
use crate::ctype::CType;
use crate::image::{Arch, Image};
use crate::machine::Operand;
use crate::objects::{reference, Action, Described, Member, Objects};
use crate::outline::{quoted, Control, Handler, Known, Outline, Part};
use crate::x64::decode;
use std::collections::{BTreeMap, BTreeSet};

pub const MAGIC: &[u8] = b"VB5!";
/// The address of the project is always in this value for modules.
const NOTHING: u64 = 0xffff_ffff;
/// Longest function in which the end is looked for.
const MAX_INSTRUCTIONS: usize = 200_000;

struct Project<'a> {
    reader: Reader<'a>,
    events: Events,
    /// Where the code of the author is.
    code: (u64, u64),
    /// Nothing is machine code.
    interpreted: bool,
    functions: BTreeMap<u64, Known>,
    objects: Objects,
    /// Classes with the place of their first method, and their methods.
    tables: Vec<(usize, u64, Vec<Option<u64>>)>,
}

/// What is common to all the tables about one object.
struct Object {
    name: String,
    /// Functions that the runtime can call, by their place.
    methods: Vec<Option<u64>>,
    /// Places before the methods that the author wrote.
    accessors: usize,
}

/// Address of the header that starts all the tables.
pub fn header(image: &Image) -> Option<u64> {
    if image.arch != Arch::X86 {
        return None;
    }
    let found = image.sections.iter().flat_map(|s| {
        let places = s.data.windows(MAGIC.len()).enumerate().filter(|w| w.1 == MAGIC);
        places.map(|(i, _)| s.addr + i as u64)
    });
    let reader = Reader::new(image);
    // Any program can contain this text, so the tables after it must agree.
    let agrees = |h: &u64| {
        let project = reader.address(h + 0x30)?;
        let table = reader.address(project + 4)?;
        reader.address(table + 0x30)
    };
    found.take(100).find(|h| agrees(h).is_some())
}

pub fn read(image: &Image) -> Option<Outline> {
    let header = header(image)?;
    let reader = Reader::new(image);
    let project = reader.address(header + 0x30)?;
    let table = reader.address(project + 4)?;
    let code = (reader.u32(project + 0xc)?, reader.u32(project + 0x10)?);
    let interpreted = reader.u32(project + 0x20)? == 0;
    let mut forms = forms(&reader, header);
    let mut p = Project { reader, events: Events::read(), code, interpreted, functions: BTreeMap::new(), objects: super::runtime::objects(), tables: Vec::new() };

    let mut outline = Outline { name: p.reader.name(table + 0x40).unwrap_or_default(), code, ..Outline::default() };
    let array = p.reader.address(table + 0x30)?;
    let mut ranges = Vec::new();
    members::classes(&p.reader, &mut p.objects, array, p.reader.u16(table + 0x2a)?);
    libraries::add(image, &forms, &mut p.objects);
    libraries::controls(&p.reader, header, &mut p.objects);
    for i in 0..u64::from(p.reader.u16(table + 0x2a)?) {
        let descriptor = array + 0x30 * i;
        let Some(name) = p.reader.name(descriptor + 0x18) else { continue };
        let form = forms.iter().position(|f| f.name.eq_ignore_ascii_case(&name)).map(|at| forms.swap_remove(at));
        let kind = kind(p.reader.u32(descriptor + 0x28).unwrap_or(0), form.as_ref());
        let mut part = Part { name: name.clone(), kind, window: form };
        let methods = if kind == "module" { Vec::new() } else { p.object(descriptor, &mut part) };
        ranges.push((name, kind, methods));
        outline.parts.push(part);
    }
    // The compiler keeps only one of the procedures that do nothing.
    let all: Vec<u64> = ranges.iter().flat_map(|r| &r.2).copied().collect();
    let empty: BTreeSet<u64> = all.into_iter().filter(|a| p.is_empty(*a)).collect();
    for addr in &empty {
        let role = "Does nothing. Every empty procedure of the program with the same parameters leads here".to_string();
        p.functions.insert(*addr, Known { addr: *addr, name: "empty_procedure".into(), role });
    }
    ranges.iter_mut().for_each(|r| r.2.retain(|a| !empty.contains(a)));
    outline.owners = owners(&ranges, code);
    let main = p.reader.u32(header + 0x2c).and_then(|a| p.function_at(a));
    if let Some(main) = main {
        // Two modules that follow each other can both have it.
        let name = outline.owner(main).map_or("Main".to_string(), |owner| format!("{owner}_Main"));
        p.know(main, name, "The program starts here".into());
    }
    p.name_methods();
    p.objects.functions.retain(|a, _| !empty.contains(a));
    outline.functions = p.functions.into_values().collect();
    outline.objects = p.objects;
    if interpreted {
        outline.unreadable = Some("this program was compiled to P-Code, a code of VB6 itself. Its project and its forms are read, but not its code".into());
    }
    Some(outline)
}

/// The function that a `Declare` of the source names. Its stub asks the runtime
/// for the address of the function at the first call:
///
/// ```text
/// mov eax, [kept]; or eax, eax; je next; jmp eax
/// next: push description; mov eax, finder; call eax; jmp eax
/// ```
pub fn declared(image: &Image, addr: u64) -> Option<String> {
    let bytes = image.bytes_at(addr).get(..25)?;
    let stub = bytes[0] == 0xa1 && bytes[5..12] == [0x0b, 0xc0, 0x74, 0x02, 0xff, 0xe0, 0x68] && bytes[16] == 0xb8 && bytes[21..25] == [0xff, 0xd0, 0xff, 0xe0];
    let description = u64::from(u32::from_le_bytes(*bytes[12..].first_chunk()?));
    if !stub {
        return None;
    }
    let reader = Reader::new(image);
    let name = reader.name(description + 4)?;
    let library = reader.name(description).unwrap_or_default();
    Some(match name.strip_prefix('#') {
        Some(number) => format!("{}_ordinal_{number}", library.split('.').next().unwrap_or("lib")),
        None => name,
    })
}

/// All the forms, in a chain where each one says how far the next one is.
fn forms(reader: &Reader, header: u64) -> Vec<Control> {
    let kinds = Kinds::read();
    let mut out = Vec::new();
    let Some(mut entry) = reader.address(header + 0x4c) else { return out };
    for _ in 0..reader.u16(header + 0x44).unwrap_or(0) {
        let (Some(step), Some(size), Some(data)) = (reader.u32(entry), reader.u32(entry + 0x40), reader.address(entry + 0x48)) else { break };
        let bytes = reader.image.bytes_at(data);
        out.extend(kinds.form(&bytes[..bytes.len().min(size as usize)]));
        entry += step;
    }
    out
}

fn kind(flags: u64, form: Option<&Control>) -> &'static str {
    match form.map(|f| f.kind.as_str()) {
        _ if flags & 2 == 0 => "module",
        None => "class",
        Some("Form") => "form",
        Some("MDIForm") => "MDI form",
        Some("UserControl") => "user control",
        Some("UserDocument") => "user document",
        Some("PropertyPage") => "property page",
        // Its content comes from another tool, such as the description of an add-in.
        Some(_) => "designer",
    }
}

/// Distance of the first method of the author in the table of an object.
fn first_method(kind: &str) -> Option<u64> {
    match kind {
        "class" | "designer" => Some(0x1c),
        "form" | "MDI form" => Some(0x6f8),
        "user control" => Some(0x7a4),
        "user document" => Some(0x770),
        _ => None,
    }
}

/// The compiler writes the parts one after the other, in the order of the
/// project. What is between two objects comes from the module between them.
fn owners(parts: &[(String, &'static str, Vec<u64>)], code: (u64, u64)) -> Vec<(u64, u64, String)> {
    let mut out: Vec<(u64, u64, String)> = Vec::new();
    // Modules that wait for the start of the next object.
    let mut modules: Vec<&str> = Vec::new();
    let mut end = code.0;
    for (name, kind, methods) in parts {
        if *kind == "module" {
            modules.push(name);
            continue;
        }
        let (Some(&first), Some(&last)) = (methods.iter().min(), methods.iter().max()) else { continue };
        if first < end {
            return Vec::new();
        }
        match (&modules[..], out.last_mut()) {
            ([module], _) => out.push((end, first, module.to_string())),
            // Code without a module between belongs to the object before.
            ([], Some(before)) => before.1 = first,
            _ => {}
        }
        modules.clear();
        out.push((first, last + 1, name.clone()));
        end = last + 1;
    }
    match (&modules[..], out.last_mut()) {
        ([module], _) => out.push((end, code.1, module.to_string())),
        ([], Some(before)) => before.1 = code.1,
        _ => {}
    }
    out
}

impl Project<'_> {
    fn know(&mut self, addr: u64, name: String, role: String) {
        self.functions.entry(addr).or_insert(Known { addr, name, role });
    }

    /// The function of the author at an address, or that a stub there leads to.
    fn function_at(&self, stub: u64) -> Option<u64> {
        if self.interpreted {
            return None;
        }
        // sub dword ptr [esp+4], n: finds the object from one of its interfaces
        const ADJUST: &[u8] = &[0x81, 0x6c, 0x24, 0x04];
        let bytes = self.reader.image.bytes_at(stub);
        let at = if bytes.starts_with(ADJUST) { 8 } else { 0 };
        let target = match bytes.get(at..at + 5) {
            Some(&[0xe9, a, b, c, d]) => (stub + at as u64 + 5).wrapping_add_signed(i32::from_le_bytes([a, b, c, d]).into()) & 0xffff_ffff,
            _ => stub,
        };
        (self.code.0..self.code.1).contains(&target).then_some(target)
    }

    fn is_empty(&self, addr: u64) -> bool {
        // xor eax, eax; ret n
        self.reader.image.bytes_at(addr).starts_with(&[0x33, 0xc0, 0xc2])
    }

    /// Number of parameters of a function, after the object itself: the function
    /// removes them from the stack when it returns.
    fn parameters(&self, addr: u64) -> Option<usize> {
        let mut at = addr;
        for _ in 0..MAX_INSTRUCTIONS {
            let i = decode(self.reader.image.bytes_at(at), at, false)?;
            if let ("ret", [Operand::Imm(size)]) = (i.name, &i.operands[..]) {
                return (*size as usize / 4).checked_sub(1);
            }
            at = i.end();
        }
        None
    }

    /// The code also calls the functions that are not public through the table of
    /// their object.
    fn name_methods(&mut self) {
        for (class, first, methods) in std::mem::take(&mut self.tables) {
            for (i, addr) in methods.into_iter().enumerate() {
                let Some(addr) = addr else { continue };
                let described = self.objects.functions.get(&addr).filter(|d| d.complete).map(|d| d.params.iter().map(|p| p.1.clone()).collect());
                let params = described.or_else(|| self.parameters(addr).map(|n| vec![CType::Int(4, true); n]));
                let class = &mut self.objects.classes[class];
                let name = self.functions.get(&addr).map_or("", |k| &k.name);
                let name = name.strip_prefix(&format!("{}_", class.name)).unwrap_or(name).to_string();
                let member = class.members.entry((first + 4 * i as u64) as u32);
                let own = Member { name, action: Action::Call, params: params.unwrap_or_default(), result: None, direct: false, function: None };
                member.or_insert(own).function = Some(addr);
            }
        }
    }

    /// Reads an object, puts its events in its form, and gives its functions.
    fn object(&mut self, descriptor: u64, part: &mut Part) -> Vec<u64> {
        let Some(info) = self.reader.address(descriptor) else { return Vec::new() };
        // What only objects have comes after what modules have too.
        let more = info + 0x38;
        let links = self.reader.address(more + 0x30).unwrap_or(0);
        let count = if links == 0 { 0 } else { self.reader.u16(more + 0x28).unwrap_or(0) };
        let stubs: Vec<u64> = (0..u64::from(count)).map_while(|i| self.reader.u32(links + 4 * i)).collect();
        let methods: Vec<Option<u64>> = stubs.iter().map(|s| self.function_at(*s)).collect();
        let accessors = methods.iter().take_while(|m| m.is_none()).count();
        let class = self.objects.descriptions.get(&info).copied();
        for m in methods.iter().flatten() {
            self.objects.functions.insert(*m, Described { class, ..Described::default() });
        }
        if let (Some(class), Some(first)) = (class, first_method(part.kind)) {
            members::inherit(&mut self.objects, class, part, first as u32);
            self.tables.push((class, first, methods.clone()));
        }
        let private = self.reader.u32(info + 0xc).filter(|a| *a != NOTHING);
        if let (Some(class), Some(private)) = (class, private) {
            members::variables(&self.reader, &mut self.objects, class, private);
        }
        if let (Some(class), Some(first)) = (class, first_method(part.kind)) {
            self.listeners(more, class, first as u32, &stubs);
        }
        let object = Object { name: part.name.clone(), methods, accessors };
        self.public(descriptor, info, first_method(part.kind), &object);
        self.controls(more, part);
        for m in object.methods.iter().flatten() {
            self.know(*m, format!("{}_sub_{m:x}", object.name), format!("Private function of {}", object.name));
        }
        object.methods.into_iter().flatten().collect()
    }

    /// Methods and properties that other parts of the program can use. Their
    /// description gives their place in the table of the object.
    fn public(&mut self, descriptor: u64, info: u64, first: Option<u64>, object: &Object) {
        let r = &self.reader;
        let private = r.u32(info + 0xc).filter(|a| *a != NOTHING);
        let (Some(names), Some(types)) = (r.address(descriptor + 0x20), private.and_then(|p| r.address(p + 0x18))) else { return };
        let mut found = Vec::new();
        for i in 0..r.u32(descriptor + 0x1c).unwrap_or(0).min(0xffff) {
            let (Some(name), Some(about)) = (r.name(names + 4 * i), r.address(types + 4 * i)) else { continue };
            let (Some(kind), Some(place)) = (r.u16(about), r.u16(about + 2)) else { continue };
            let number = r.u32(about + 0xc).unwrap_or(0) as u32 as i32;
            found.push((name, kind & 3, u64::from(place & !3), number, members::parameters(r, &self.objects, about)));
        }
        let lowest = found.iter().map(|f| f.2).min().unwrap_or(0);
        let first = first.unwrap_or(lowest.saturating_sub(4 * object.accessors as u64));
        let class = self.objects.descriptions.get(&info).copied();
        for (name, kind, place, number, params) in found {
            if let (Some(class), Some((params, has_result))) = (class, &params) {
                let member = members::member(&name, kind, params, *has_result);
                let class = &mut self.objects.classes[class];
                if kind == 1 || !class.numbers.contains_key(&number) {
                    class.numbers.insert(number, member.clone());
                }
                class.members.insert(place as u32, member);
            }
            let method = place.checked_sub(first).and_then(|d| object.methods.get(d as usize / 4)).copied().flatten();
            let Some(addr) = method else { continue };
            if let Some((params, _)) = params {
                self.objects.functions.insert(addr, Described { class, params, complete: true });
            }
            let (verb, what) = match kind {
                1 => ("get_", "Reads the property"),
                2 => ("let_", "Changes the property"),
                3 => ("set_", "Changes the object of the property"),
                _ => ("", "Public function"),
            };
            self.know(addr, format!("{}_{verb}{name}", object.name), format!("{what} {name} of {}", object.name));
        }
    }

    /// The variables of an object that receive events. Their table of events has
    /// their name, even for private ones, and the functions that read and change
    /// them have their place.
    fn listeners(&mut self, more: u64, class: usize, first: u32, stubs: &[u64]) {
        const LISTENER: u16 = 0xe;
        // pop eax; add dword ptr [esp], n: goes from the object to the variable
        const MOVE: &[u8] = &[0x58, 0x81, 0x04, 0x24];
        let mut names = BTreeMap::new();
        let Some(list) = self.reader.address(more + 0x24) else { return };
        for i in 0..self.reader.u32(more + 0x20).unwrap_or(0).min(0xffff) {
            let about = list + 0x28 * i;
            let Some(name) = self.reader.name(about + 0x20) else { break };
            if self.reader.u16(about) == Some(LISTENER) {
                // What listens is right after the variable.
                let Some(at) = self.reader.u32(about + 4).and_then(|a| a.checked_sub(4)) else { continue };
                names.insert(at, name);
            }
        }
        let t = reference("object");
        let class = &mut self.objects.classes[class];
        for (at, name) in &names {
            class.fields.entry(*at as i64).or_insert((name.clone(), t.clone()));
        }
        let mut read = BTreeSet::new();
        for (i, stub) in stubs.iter().enumerate() {
            let at = self.reader.image.bytes_at(*stub).strip_prefix(MOVE).and_then(|b| b.first_chunk()).map(|b| u64::from(u32::from_le_bytes(*b)));
            let Some(name) = at.and_then(|at| names.get(&at)) else { continue };
            let member = if read.insert(at) { Member::get(name, Vec::new(), t.clone()) } else { Member::put(name, Vec::new(), t.clone()) };
            class.members.entry(first + 4 * i as u32).or_insert(member);
        }
    }

    /// The controls of an object and the functions that answer their events.
    fn controls(&mut self, more: u64, part: &mut Part) {
        let Some(controls) = self.reader.address(more + 0x24) else { return };
        let owner = self.objects.named(&part.name);
        for i in 0..self.reader.u32(more + 0x20).unwrap_or(0).min(0xffff) {
            let about = controls + 0x28 * i;
            let Some(name) = self.reader.name(about + 0x20) else { break };
            let (Some(count), Some(sink)) = (self.reader.u16(about + 2), self.reader.address(about + 0x18)) else { continue };
            let id = self.reader.address(about + 8).and_then(|a| self.reader.u32(a)).unwrap_or(0) as u32;
            let mut same: Vec<&mut Control> = part.window.as_mut().map_or(Vec::new(), |w| named(w, &name));
            let class = same.first().map(|c| c.kind.clone());
            let source = self.events.of(id, class.as_deref());
            let shared = same.first().map_or(source.shared, |c| c.index.is_some());
            let kind = source.kind.map(str::to_string).or(class);
            let mut handlers = Vec::new();
            for place in source.places(count.into()) {
                let Some(stub) = self.reader.address(sink + 0x18 + 4 * place as u64) else { continue };
                if self.interpreted {
                    handlers.push((source.name(place, None), None));
                } else if let Some(f) = self.function_at(stub) {
                    // The name can also come from the functions that are public.
                    self.objects.functions.entry(f).or_default().class = owner;
                    let public = self.functions.get(&f).and_then(|k| k.name.rsplit_once(&format!("{name}_"))).map(|n| n.1.to_string());
                    handlers.push((public.unwrap_or_else(|| source.name(place, self.parameters(f).and_then(|c| c.checked_sub(usize::from(shared))))), Some(f)));
                }
            }
            if handlers.is_empty() {
                continue;
            }
            let text = same.first().map(|c| c.text.clone()).filter(|t| !t.is_empty() && !shared);
            let what = match (&kind, text) {
                _ if same.is_empty() && kind.is_none() => name.clone(),
                (Some(k), _) if *k == name => name.clone(),
                (kind, text) => {
                    let text = text.map(|t| format!(" {}", quoted(&t))).unwrap_or_default();
                    format!("{} {name}{text}", kind.as_deref().unwrap_or("object"))
                }
            };
            let all = handlers.iter().map(|(event, function)| Handler { event: event.clone(), function: *function, part: false });
            let all: Vec<Handler> = all.collect();
            for c in &mut same {
                c.handlers.clone_from(&all);
            }
            if same.is_empty() {
                if let Some(w) = &mut part.window {
                    w.children.push(Control { name: name.clone(), kind: kind.unwrap_or("object".into()), handlers: all, ..Control::default() });
                }
            }
            for (event, function) in handlers {
                if let Some(f) = function {
                    let count = self.parameters(f);
                    if let Some(d) = self.objects.functions.get_mut(&f).filter(|d| !d.complete) {
                        let params = members::of_event(&event, shared);
                        if count == Some(params.len()) {
                            (d.params, d.complete) = (params, true);
                        }
                    }
                    let role = format!("Answers {event} of {what}");
                    self.functions.insert(f, Known { addr: f, name: format!("{}_{name}_{event}", part.name), role });
                }
            }
        }
    }
}

/// The controls of a form that share a name. The table calls the form itself by
/// the name of its kind.
fn named<'a>(form: &'a mut Control, name: &str) -> Vec<&'a mut Control> {
    let mut out = Vec::new();
    let itself = form.kind == name;
    let mut waiting = vec![form];
    let mut root = true;
    while let Some(c) = waiting.pop() {
        if std::mem::take(&mut root) {
            if itself {
                return vec![c];
            }
            waiting.extend(c.children.iter_mut().rev());
            continue;
        }
        if c.name.eq_ignore_ascii_case(name) {
            out.push(c);
        } else {
            waiting.extend(c.children.iter_mut().rev());
        }
    }
    out
}
