//! The members that the parts of a program add to the classes of the language:
//! the controls of a form, and the methods that its author made public.

use super::reader::Reader;
use super::runtime::{text, value};
use crate::ctype::CType;
use crate::objects::{is_variant, reference, variant, Action, Class, Member, Objects};
use crate::outline::{Control, Part};

/// The first control of a form is at this distance before the methods of the
/// author, in the table of the form.
const CONTROLS: u32 = 0x400;
/// Members of a form about what it draws. In one that contains others, the one
/// in front takes one of these places.
const DRAWING: std::ops::Range<u32> = 0xa8..0x110;
const ACTIVE_FORM: u32 = 0xb0;
const ARRANGE: u32 = 0x2ec;
/// Place of the elements in the table of an array of controls.
const ELEMENT: u32 = 0x40;
/// That of the highest index.
const LAST: u32 = 0x48;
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
    if let Some(kind) = objects.named("Form").filter(|_| matches!(part.kind, "form" | "MDI form")) {
        let mut members = objects.classes[kind].members.clone();
        if part.kind == "MDI form" {
            // It has no text and no drawing of its own.
            members.retain(|place, _| !DRAWING.contains(place));
            members.insert(ARRANGE, Member { name: "Arrange".into(), action: Action::Call, params: vec![CType::Int(2, true)], result: None, direct: false, function: None });
            members.insert(ACTIVE_FORM, Member::get("ActiveForm", Vec::new(), objects.reference(kind)));
        }
        objects.classes[class].members.extend(members);
    }
    let mut waiting: Vec<&Control> = part.window.iter().flat_map(|w| &w.children).collect();
    while let Some(c) = waiting.pop() {
        waiting.extend(&c.children);
        let known = objects.kinds.get(&c.kind).copied();
        let mut t = known.unwrap_or_else(|| class_named(objects, c.kind.rsplit('.').next().unwrap_or_default()));
        if c.index.is_some() {
            let array = class_named(objects, &format!("{}Array", objects.classes[t].name));
            let element = Member::get("", vec![CType::Int(2, true)], reference(&objects.classes[t].name));
            objects.classes[array].members.insert(ELEMENT, element);
            objects.classes[array].members.insert(LAST, Member::get("UBound", Vec::new(), CType::Int(2, true)));
            t = array;
        }
        let place = (first + 4 * u32::from(c.number)).saturating_sub(CONTROLS);
        let result = Some(reference(&objects.classes[t].name));
        let member = Member { name: c.name.clone(), action: Action::Get, params: Vec::new(), result, direct: true, function: None };
        objects.classes[class].members.insert(place, member);
    }
}

/// The class with a name, added when it is new.
pub fn class_named(objects: &mut Objects, name: &str) -> usize {
    objects.named(name).unwrap_or_else(|| {
        objects.classes.push(Class { name: name.to_string(), ..Class::default() });
        objects.classes.len() - 1
    })
}

/// Added to the code of a type: the address of the value, and an array.
const BY_REFERENCE: u64 = 0x20;
const ARRAY: u64 = 0x40;

/// The type behind its code, and whether it is an object, which the address of
/// its description follows.
fn kind(r: &Reader, objects: &Objects, code: u64, description: u64) -> Option<(CType, bool)> {
    let base = match code & 0x1f {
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
            let to = r.address(description);
            let own = to.into_iter().chain(to.and_then(|a| r.address(a))).find_map(|a| objects.descriptions.get(&a).copied());
            // The identifier of the interface comes second.
            let class = own.or_else(|| objects.identified(r.image, r.address(to? + 4)?));
            let t = match (class, code & 0x1f) {
                (Some(c), _) => objects.reference(c),
                (None, 0x11) => CType::Void,
                _ => reference(ANY),
            };
            return Some((t, true));
        }
        0x1b => reference(ANY),
        _ => return None,
    };
    Some((base, false))
}

/// Names and types of the parameters of a public method, from its description.
/// The last one receives the result, when there is one.
pub fn parameters(r: &Reader, objects: &Objects, about: u64) -> Option<(Vec<(String, CType)>, bool)> {
    let byte = |at: u64| r.image.read_uint(at, 1);
    let count = byte(about)? >> 2;
    let has_result = byte(about + 1)? & 1 == 1;
    let names = r.address(about + 0x10);
    let mut at = about + 0x21;
    let mut out = Vec::new();
    for i in 0..count {
        let code = byte(at)?;
        at += 1;
        let after = at.next_multiple_of(4);
        let (base, is_object) = kind(r, objects, code, after)?;
        if is_object {
            at = after + 4;
        }
        let t = if code & ARRAY != 0 { value("array") } else { base };
        let t = if code & BY_REFERENCE != 0 || t == CType::Void { t.pointer() } else { t };
        let last = i + 1 == count && has_result;
        let name = names.and_then(|n| r.name(n + 4 * i)).filter(|_| !last);
        out.push((name.unwrap_or(if last { "result".into() } else { format!("a{}", i + 1) }), t));
    }
    Some((out, has_result))
}

/// The public variables of an object, which others read and change as
/// properties. `private` describes what the object has.
pub fn variables(r: &Reader, objects: &mut Objects, class: usize, private: u64) {
    /// Where the first variable of an object can be.
    const START: u64 = 0x34;
    let Some(list) = r.address(private + 0x20) else { return };
    for i in 0..u64::from(r.u16(private + 0x10).unwrap_or(0)) {
        let Some(about) = r.address(list + 4 * i) else { continue };
        let (Some(name), Some(place), Some(at), Some(code)) = (r.name(about), r.u16(about + 0x12), r.u32(about + 0x14), r.u32(about + 0x18)) else { continue };
        let Some((t, is_object)) = kind(r, objects, code, about + 0x1c).filter(|_| at >= START && place % 4 == 0) else { continue };
        let class = &mut objects.classes[class];
        class.fields.insert(at as i64, (name.clone(), t.clone()));
        let place = u32::from(place);
        if let Some(number) = r.u32(about + 0xc) {
            class.numbers.insert(number as u32 as i32, Member::get(&name, Vec::new(), t.clone()));
        }
        class.members.insert(place, Member::get(&name, Vec::new(), t.clone()));
        class.members.insert(place + 4, Member::put(&name, Vec::new(), t.clone()));
        // An object can also give its own value.
        if is_object || is_variant(&t) {
            class.members.insert(place + 8, Member::put(&name, Vec::new(), t));
        }
    }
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
