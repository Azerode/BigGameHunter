//! The windows of a .NET program. Windows Forms makes them with code, and
//! WPF describes them in files. The search for triggers reads both.

use super::setup::{setup, Id, Object, Setup};
use super::whole::Whole;
use super::{Assembly, Type, TypeId};
use crate::outline::{Control, Handler, Outline, Part};
use std::collections::BTreeMap;

/// The types of a library whose children are windows, or parts of them.
const WINDOWS: &[(&str, &str)] = &[
    ("System.Windows.Forms.Form", "form"),
    ("System.Windows.Forms.UserControl", "control"),
    ("System.Windows.Forms.ContainerControl", "control"),
    ("System.Windows.Forms.ScrollableControl", "control"),
    ("System.Windows.Forms.Panel", "control"),
    ("System.Windows.Forms.TabPage", "control"),
    ("System.Windows.Forms.Control", "control"),
];

/// What the program says about its windows.
pub fn windows(a: &Assembly, whole: &Whole) -> Option<Outline> {
    let setup = setup(a);
    let f = Finder { a, whole, children: children(&setup), setup: &setup };
    let mut parts: Vec<Part> = (0..setup.objects.len()).filter_map(|id| f.window(id)).collect();
    parts.sort_by(|x, y| x.name.cmp(&y.name));
    (!parts.is_empty()).then(|| Outline { name: a.name.clone(), parts, ..Outline::default() })
}

/// What each object has inside, in the order in which the code makes them.
fn children(setup: &Setup) -> BTreeMap<Id, Vec<Id>> {
    let mut out: BTreeMap<Id, Vec<Id>> = BTreeMap::new();
    for id in (0..setup.objects.len()).filter(|id| setup.find(*id) == *id) {
        // Values that are not objects, such as the texts of a list, say nothing.
        let object = &setup.objects[id];
        if let Some(parent) = object.parent.filter(|_| !object.kind.is_empty() || !object.answers.is_empty()) {
            out.entry(setup.find(parent)).or_default().push(id);
        }
    }
    out
}

/// What a window with a file is, from the type of the library that it comes from.
fn described(base: &str) -> &'static str {
    match base.rsplit('.').next().unwrap_or(base) {
        "Application" => "application",
        name if name.ends_with("Window") => "window",
        name if name.ends_with("Page") => "page",
        _ => "control",
    }
}

struct Finder<'s, 'a> {
    a: &'s Assembly<'a>,
    whole: &'s Whole,
    setup: &'s Setup,
    children: BTreeMap<Id, Vec<Id>>,
}

impl Finder<'_, '_> {
    fn window(&self, id: Id) -> Option<Part> {
        let object = &self.setup.objects[id];
        let own = object.own.filter(|_| self.setup.find(id) == id)?;
        let base = self.base(own)?;
        // Libraries of the author can have windows from which others come.
        let of_author = || {
            let has = |name: &str| object.properties.iter().any(|p| p.0 == name);
            let kind = if has("ClientSize") { "form" } else { "control" };
            Some(kind).filter(|_| !base.starts_with("System.") && self.children.contains_key(&id) && (has("ClientSize") || has("Size")))
        };
        let described = || object.described.then(|| described(&base));
        let kind = WINDOWS.iter().find(|w| w.0 == base).map(|w| w.1).or_else(described).or_else(of_author)?;
        let mut window = self.control(id, &mut Vec::new());
        // Timers, dialogs and menus that open elsewhere are in no other object.
        let apart = |o: &Object| o.parent.is_none() && o.own.is_none() && o.field.as_ref().is_some_and(|f| f.0 == own) && (!o.properties.is_empty() || !o.answers.is_empty() || o.kind.contains("Menu"));
        let others = (0..self.setup.objects.len()).filter(|i| self.setup.find(*i) == *i && apart(&self.setup.objects[*i]));
        window.children.extend(others.map(|i| self.control(i, &mut vec![id])).collect::<Vec<Control>>());
        // Many types come from a control without having anything inside.
        if kind == "control" && window.children.is_empty() {
            return None;
        }
        window.kind = base.rsplit('.').next().unwrap_or_default().to_string();
        window.name = self.a.types[own].name.clone();
        Some(Part { name: window.name.clone(), kind, window: Some(window) })
    }

    /// The first type of a library that a type comes from.
    fn base(&self, own: usize) -> Option<String> {
        let mut next = self.a.types[own].base.clone();
        for _ in 0..super::setup::DEEPEST {
            match next? {
                Type::Named(TypeId::Own(i), _) => next = self.a.types.get(i)?.base.clone(),
                Type::Named(id, _) => return Some(self.a.type_title(id)),
                _ => return None,
            }
        }
        None
    }

    fn control(&self, id: Id, above: &mut Vec<Id>) -> Control {
        let object = &self.setup.objects[id];
        let handlers = object.answers.iter().filter_map(|x| {
            let at = self.a.address(x.method)?;
            let function = self.whole.home(at);
            let event = if x.event.is_empty() { "Execute" } else { &x.event };
            Some(Handler { event: event.to_string(), function: Some(function), part: function != at })
        });
        let mut properties = object.properties.clone();
        if let Some(t) = object.text.as_ref().filter(|_| !object.described).map(|t| crate::outline::quoted(t)) {
            if !properties.iter().any(|p| p.0 == "Text" || p.1 == t) {
                properties.insert(0, ("Text".into(), t));
            }
        }
        above.push(id);
        let inside = self.children.get(&id).into_iter().flatten().filter(|i| !above.contains(i) && above.len() < super::setup::DEEPEST).copied().collect::<Vec<Id>>();
        let children = inside.into_iter().map(|i| self.control(i, above)).collect();
        above.pop();
        Control {
            name: object.field.as_ref().map_or(String::new(), |f| f.1.clone()),
            kind: object.kind.rsplit('.').next().unwrap_or_default().to_string(),
            menu: object.kind.contains("Menu"),
            text: object.text.clone().unwrap_or_default(),
            properties,
            handlers: handlers.collect(),
            children,
            ..Control::default()
        }
    }
}
