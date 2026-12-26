//! The windows of a program: those that the outline of its language gives, and
//! the dialogs and menus that Windows programs keep apart from their code.

use super::triggers::{Answer, Trigger};
use crate::image::resources::{label, Dialog, Entry, Item, Resources, BUTTON};
use crate::model::Program;
use crate::outline::{quoted, Control, Handler, Outline, Part};
use std::collections::BTreeMap;

const HIDDEN: u32 = 0x1000_0000;
const DISABLED: u32 = 0x0800_0000;

/// What the program says about its windows. The triggers give the code of each
/// button and of each item.
pub fn windows(program: &Program, triggers: &[Trigger]) -> Option<Outline> {
    let resources = &program.image.resources;
    let mut parts = program.outline.as_ref().map_or(Vec::new(), |o| o.parts.clone());
    let answers: BTreeMap<&str, &[Answer]> = triggers.iter().map(|t| (t.id.as_str(), &t.answers[..])).collect();
    let r = Reader { resources, answers };
    parts.extend(resources.dialogs.iter().map(|d| Part { name: d.name.clone(), kind: "dialog", window: Some(r.dialog(d)) }));
    parts.extend(resources.menus.iter().map(|m| {
        let children = m.entries.iter().map(|e| r.entry(&m.name, e)).collect();
        Part { name: m.name.clone(), kind: "menu", window: Some(Control { name: m.name.clone(), kind: "Menu".into(), children, ..Control::default() }) }
    }));
    let name = program.outline.as_ref().map_or(String::new(), |o| o.name.clone());
    (!parts.is_empty()).then(|| Outline { name, parts, ..Outline::default() })
}

struct Reader<'a> {
    resources: &'a Resources,
    answers: BTreeMap<&'a str, &'a [Answer]>,
}

impl Reader<'_> {
    fn dialog(&self, d: &Dialog) -> Control {
        let mut properties = vec![("Position".to_string(), place(d.place))];
        if !d.title.is_empty() {
            properties.insert(0, ("Caption".into(), quoted(&d.title)));
        }
        properties.extend(d.font.as_ref().map(|(size, name)| ("Font".into(), format!("{}, {size}", quoted(name)))));
        let children = d.controls.iter().map(|c| self.control(&d.name, c)).collect();
        Control { name: d.name.clone(), kind: "Dialog".into(), text: label(&d.title), properties, children, ..Control::default() }
    }

    fn control(&self, dialog: &str, c: &crate::image::resources::Control) -> Control {
        let (kind, mut properties) = kind(c);
        if !c.text.is_empty() {
            properties.insert(0, ("Text".into(), quoted(&c.text)));
        }
        properties.push(("Position".into(), place(c.place)));
        for (name, value) in [("Enabled", c.style & DISABLED != 0), ("Visible", c.style & HIDDEN == 0)] {
            properties.extend(value.then(|| (name.into(), "False".into())));
        }
        // Texts and frames that the code never uses share this number.
        let unused = [0xffff, u32::MAX].contains(&c.command);
        let handlers = if c.can_be_pressed() { self.handlers(&format!("button-{dialog}-{}", c.command)) } else { self.handlers(&format!("control-{dialog}-{}", c.command)) };
        Control { name: if unused { String::new() } else { c.command.to_string() }, kind, text: label(&c.text), properties, handlers, ..Control::default() }
    }

    fn entry(&self, menu: &str, e: &Entry) -> Control {
        let item = e.command != 0;
        let name = if item { e.command.to_string() } else { String::new() };
        let kind = if item || !e.inside.is_empty() { "MenuItem" } else { "Separator" };
        let keys: Vec<&str> = self.resources.keys.iter().filter(|k| item && k.command == e.command).map(|k| k.text.as_str()).collect();
        let keys = Some(keys.join(", ")).filter(|k| !k.is_empty());
        let text = e.text.split('\t').next().unwrap_or_default();
        let mut properties = Vec::new();
        if !text.is_empty() {
            properties.push(("Text".to_string(), quoted(text)));
        }
        properties.extend(keys.iter().map(|k| ("Shortcut".to_string(), k.clone())));
        let handlers = if item { self.handlers(&format!("menu-{menu}-{}", e.command)) } else { Vec::new() };
        let children = e.inside.iter().map(|i| self.entry(menu, i)).collect();
        Control { name, kind: kind.into(), menu: true, text: label(text), keys, properties, handlers, children, ..Control::default() }
    }

    fn handlers(&self, trigger: &str) -> Vec<Handler> {
        self.answers.get(trigger).into_iter().copied().flatten().flat_map(handlers).collect()
    }
}

/// The functions that only this item runs, or the procedure that answers it.
fn handlers(answer: &Answer) -> Vec<Handler> {
    let handler = |function: u64, part: bool| Handler { event: "Click".into(), function: Some(function), part };
    match &answer.calls[..] {
        [] => vec![handler(answer.function, true)],
        calls => calls.iter().map(|f| handler(*f, false)).collect(),
    }
}

/// Controls that a dialog has besides buttons, for their triggers.
pub fn others(d: &Dialog) -> impl Iterator<Item = (String, Item)> + '_ {
    let named = d.controls.iter().filter(|c| !c.can_be_pressed() && !["Label", "Picture", "GroupBox"].contains(&kind(c).0.as_str()));
    named.map(|c| (kind(c).0, Item { command: c.command, text: label(&c.text) }))
}

fn place([x, y, width, height]: [i16; 4]) -> String {
    format!("{x}, {y}, {width} x {height}")
}

/// What a person calls a control, with what its style says.
fn kind(c: &crate::image::resources::Control) -> (String, Vec<(String, String)>) {
    const EDIT: u16 = BUTTON + 1;
    const STATIC: u16 = BUTTON + 2;
    const LIST: u16 = BUTTON + 3;
    const SCROLL: u16 = BUTTON + 4;
    const CHOICE: u16 = BUTTON + 5;
    let flags = |names: &[(u32, &str)]| -> Vec<(String, String)> {
        names.iter().filter(|(bit, _)| c.style & bit != 0).map(|(_, name)| (name.to_string(), "True".to_string())).collect()
    };
    let (kind, properties) = match c.known_class() {
        Some(BUTTON) => match c.style & 0xf {
            1 => ("Button", vec![("Default".into(), "True".into())]),
            2 | 3 | 5 | 6 => ("CheckBox", Vec::new()),
            4 | 9 => ("RadioButton", Vec::new()),
            7 => ("GroupBox", Vec::new()),
            _ => ("Button", Vec::new()),
        },
        Some(EDIT) => ("TextBox", flags(&[(4, "Multiline"), (0x20, "Password"), (0x800, "ReadOnly"), (0x2000, "OnlyDigits")])),
        Some(STATIC) if [3, 0xe, 0xf].contains(&(c.style & 0x1f)) => ("Picture", Vec::new()),
        Some(STATIC) => ("Label", Vec::new()),
        Some(LIST) => ("ListBox", flags(&[(2, "Sorted"), (8, "MultipleSelection")])),
        Some(SCROLL) => ("ScrollBar", Vec::new()),
        Some(CHOICE) => ("ComboBox", flags(&[(0x100, "Sorted")])),
        Some(n) => return (format!("class {n}"), Vec::new()),
        None => {
            let name = c.class.as_ref().map_or("", |n| n.as_str());
            let known = match name.to_ascii_lowercase().as_str() {
                "syslistview32" => "ListView",
                "systreeview32" => "TreeView",
                "systabcontrol32" => "TabControl",
                "sysheader32" => "Header",
                "sysdatetimepick32" => "DatePicker",
                "sysmonthcal32" => "Calendar",
                "sysipaddress32" => "AddressBox",
                "sysanimate32" => "Animation",
                "syslink" => "Link",
                "msctls_progress32" => "ProgressBar",
                "msctls_trackbar32" => "Slider",
                "msctls_updown32" => "UpDown",
                "msctls_hotkey32" => "HotKey",
                "msctls_statusbar32" => "StatusBar",
                "toolbarwindow32" => "ToolBar",
                "comboboxex32" => "ComboBox",
                n if n.starts_with("richedit") => "RichTextBox",
                _ => name,
            };
            (known, Vec::new())
        }
    };
    (kind.to_string(), properties)
}
