//! The members that the parts of a program add to the classes of the language:
//! the controls of a form, and the methods that its author made public.

use super::reader::Reader;
use super::runtime::{text, value};
use crate::ctype::CType;
use crate::objects::{reference, variant, Action, Class, Member, Objects};
use crate::outline::{Control, Part};

/// The first control of a form is at this distance before the methods of the
/// author, in the table of the form.
const CONTROLS: u32 = 0x400;
/// Place of the elements in the table of an array of controls.
const ELEMENT: u32 = 0x40;
/// What the language calls an object of any class.
const ANY: &str = "object";

/// Makes a class for each object of the project.
pub fn classes(r: &Reader, objects: &mut Objects, array: u64, count: u16) {
    let mut found = Vec::new();
    for i in 0..u64::from(count) {
        let descriptor = array + 0x30 * i;
        let is_object = r.u32(descriptor + 0x28).unwrap_or(0) & 2 != 0;
        let (Some(name), Some(info), true) = (r.name(descriptor + 0x18), r.address(descriptor), is_object) else { continue };
        objects.descriptions.insert(info, objects.classes.len());
        for id in identifiers(r, info + 0x38) {
            found.push((id, objects.classes.len()));
        }
        objects.classes.push(Class { name, ..Class::default() });
    }
    // Classes share the identifiers of what they have in common.
    for (id, class) in &found {
        if found.iter().all(|(other, c)| other != id || c == class) {
            objects.identifiers.entry(*id).or_insert(*class);
        }
    }
}

/// The identifiers of an object: of its class, and of its interfaces.
fn identifiers(r: &Reader, more: u64) -> Vec<[u8; 16]> {
    let places = [r.address(more + 4), r.address(more + 0xc).and_then(|a| r.address(a)), r.address(more + 0x1c).and_then(|a| r.address(a))];
    places.into_iter().flatten().filter_map(|a| r.image.bytes_at(a).first_chunk().copied()).collect()
}

/// Gives an object the members of its kind, and its controls. `first` is the
/// place of the first method of the author.
pub fn inherit(objects: &mut Objects, class: usize, part: &Part, first: u32) {
    let kind = match part.kind {
        "form" => "Form",
        _ => "",
    };
    if let Some(kind) = objects.named(kind) {
        let members = objects.classes[kind].members.clone();
        objects.classes[class].members.extend(members);
    }
    let mut waiting: Vec<&Control> = part.window.iter().flat_map(|w| &w.children).collect();
    while let Some(c) = waiting.pop() {
        waiting.extend(&c.children);
        let mut t = class_named(objects, c.kind.rsplit('.').next().unwrap_or_default());
        if c.index.is_some() {
            let array = class_named(objects, &format!("{}Array", objects.classes[t].name));
            let element = Member::get("", vec![CType::Int(2, true)], reference(&objects.classes[t].name));
            objects.classes[array].members.insert(ELEMENT, element);
            t = array;
        }
        let place = (first + 4 * u32::from(c.number)).saturating_sub(CONTROLS);
        let result = Some(reference(&objects.classes[t].name));
        let member = Member { name: c.name.clone(), action: Action::Get, params: Vec::new(), result, direct: true, function: None };
        objects.classes[class].members.insert(place, member);
    }
}

/// The class with a name, added when it is new.
fn class_named(objects: &mut Objects, name: &str) -> usize {
    objects.named(name).unwrap_or_else(|| {
        objects.classes.push(Class { name: name.to_string(), ..Class::default() });
        objects.classes.len() - 1
    })
}

/// Names and types of the parameters of a public method, from its description.
/// The last one receives the result, when there is one.
pub fn parameters(r: &Reader, objects: &Objects, about: u64) -> Option<(Vec<(String, CType)>, bool)> {
    /// Added to a type: the address of the value, and an array.
    const BY_REFERENCE: u64 = 0x20;
    const ARRAY: u64 = 0x40;
    let byte = |at: u64| r.image.read_uint(at, 1);
    let count = byte(about)? >> 2;
    let has_result = byte(about + 1)? & 1 == 1;
    let names = r.address(about + 0x10);
    let mut at = about + 0x21;
    let mut out = Vec::new();
    for i in 0..count {
        let kind = byte(at)?;
        at += 1;
        let base = match kind & 0x1f {
            3 => value("truth"),
            6 => value("short"),
            2 | 4 => value("byte"),
            8 => value("int"),
            0xa => value("float"),
            0xb | 0xc => value("double"),
            0xd => value("money"),
            0xf => variant(),
            0x10 => text(),
            0x11 | 0x13 | 0x14 | 0x1c | 0x1d => {
                at = at.next_multiple_of(4);
                let to = r.address(at);
                at += 4;
                let class = to.into_iter().chain(to.and_then(|a| r.address(a))).find_map(|a| objects.descriptions.get(&a));
                match (class, kind & 0x1f) {
                    (Some(c), _) => objects.reference(*c),
                    (None, 0x11) => CType::Void,
                    _ => reference(ANY),
                }
            }
            0x1b => reference(ANY),
            _ => return None,
        };
        let t = if kind & ARRAY != 0 { value("array") } else { base };
        let t = if kind & BY_REFERENCE != 0 || t == CType::Void { t.pointer() } else { t };
        let last = i + 1 == count && has_result;
        let name = names.and_then(|n| r.name(n + 4 * i)).filter(|_| !last);
        out.push((name.unwrap_or(if last { "result".into() } else { format!("a{}", i + 1) }), t));
    }
    Some((out, has_result))
}

/// A public method or property, for those that call it.
pub fn member(name: &str, kind: u16, params: &[(String, CType)], has_result: bool) -> Member {
    let mut params: Vec<CType> = params.iter().map(|p| p.1.clone()).collect();
    let result = params.pop_if(|_| has_result).map(|t| match t {
        CType::Pointer(t) => *t,
        t => t,
    });
    let action = match kind {
        1 => Action::Get,
        2 | 3 => Action::Put,
        _ => Action::Call,
    };
    Member { name: name.to_string(), action, params, result, direct: false, function: None }
}

/// What the function of an event receives. `shared` is for controls that share
/// their name: which one it is comes first.
pub fn of_event(event: &str, shared: bool) -> Vec<(String, CType)> {
    let names: &[(&str, &str)] = match event {
        "KeyPress" => &[("KeyAscii", "short")],
        "KeyDown" | "KeyUp" => &[("KeyCode", "short"), ("Shift", "short")],
        "MouseDown" | "MouseUp" | "MouseMove" => &[("Button", "short"), ("Shift", "short"), ("X", "float"), ("Y", "float")],
        "DragDrop" => &[("Source", "object*"), ("X", "float"), ("Y", "float")],
        "DragOver" => &[("Source", "object*"), ("X", "float"), ("Y", "float"), ("State", "short")],
        "QueryUnload" => &[("Cancel", "short"), ("UnloadMode", "short")],
        "Unload" => &[("Cancel", "short")],
        "ItemCheck" => &[("Item", "short")],
        "Validate" => &[("Cancel", "short")],
        _ => &[],
    };
    let index = shared.then_some(("Index", "short"));
    index.into_iter().chain(names.iter().copied()).map(|(n, t)| (n.to_string(), value(t).pointer())).collect()
}
