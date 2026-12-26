//! What starts a feature: an item of a menu, a button, a keyboard shortcut, an
//! exported function. Each one leads to the code that it runs.

use super::forms::others;
use crate::decompile::{Alone, Callback, Decompiler, Output, Partial};
use crate::image::resources::label;
use crate::image::{Format, Image};
use crate::model::Program;
use crate::outline::{Control, Outline};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq)]
pub struct Trigger {
    /// Short name for commands.
    pub id: String,
    /// The menu, the dialog or the kind of trigger that it belongs to.
    pub group: String,
    pub title: String,
    /// Several windows can answer the same command.
    pub answers: Vec<Answer>,
}

/// Code that a trigger runs.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    /// Its first instruction, and the function that has it.
    pub at: u64,
    pub function: u64,
    /// Functions of the program that it calls first, or the function itself
    /// when the trigger runs all of it.
    pub calls: Vec<u64>,
    /// Procedures of windows, of which only a part answers the trigger.
    pub path: Vec<Partial>,
}

impl Answer {
    /// The trigger runs the whole function.
    pub fn whole(function: u64) -> Answer {
        Answer { at: function, function, calls: vec![function], path: Vec::new() }
    }
}

impl Trigger {
    /// What to write to have the code of this trigger alone.
    pub fn alone(&self) -> Alone {
        let mut out = Alone::default();
        for a in &self.answers {
            out.functions.extend(a.path.iter().map(|p| p.function).chain(a.calls.iter().copied()));
            for p in &a.path {
                if out.partial.iter().all(|o| o.function != p.function) {
                    out.partial.push(Partial { reason: format!("what {}, {}, does", self.group, self.title), ..p.clone() });
                }
            }
        }
        out
    }
}

/// Commands that mean the same in all dialogs, such as OK and Cancel.
const STANDARD: u32 = 11;

/// Finds the triggers of a program. `output` is everything it contains.
pub fn triggers(program: &Program, decompiler: &Decompiler, output: &Output) -> Vec<Trigger> {
    let mut out = commands(program, decompiler, output);
    for (_, window) in program.outline.iter().flat_map(Outline::windows) {
        of_window(window, &mut out);
    }
    if program.image.library || program.image.format == Format::Pe {
        let own: BTreeSet<u64> = program.own_functions().map(|f| f.addr).collect();
        for e in &program.image.exports {
            let function = program.behind(e.addr).unwrap_or(e.addr);
            if own.contains(&function) {
                out.push(trigger("export", &e.name, "exported functions", &e.name, vec![Answer::whole(function)]));
            }
        }
    }
    for c in output.callbacks.iter().filter(|c| c.library.starts_with("g_signal_connect")) {
        let name = c.arguments.get(1).copied().flatten().and_then(|a| program.image.c_string(a));
        if let (Some(name), Some(&Some(_))) = (name, c.arguments.get(2)) {
            let id = format!("{name}-{:x}", c.function);
            let title = format!("{name}, {}", program.functions[&c.function].name);
            out.push(trigger("signal", &id, "signals", &title, vec![Answer::whole(c.function)]));
        }
    }
    distinct(&mut out);
    out
}

/// Events of a window that the program describes, menus first.
fn of_window(window: &Control, out: &mut Vec<Trigger>) {
    let answers = |function: Option<u64>| function.map(Answer::whole).into_iter().collect::<Vec<Answer>>();
    let id = |c: &Control| match c.index {
        Some(i) => format!("{}-{}-{i}", window.name, c.name),
        None => format!("{}-{}", window.name, c.name),
    };
    let caption = |c: &Control| if c.text.is_empty() { String::new() } else { format!(" \"{}\"", c.text) };
    // The texts that lead to each item, from the bar at the top.
    let mut waiting: Vec<(&Control, String)> = window.children.iter().rev().filter(|c| c.menu).map(|c| (c, String::new())).collect();
    while let Some((c, above)) = waiting.pop() {
        let path = format!("{above}{}", c.text.replace('&', ""));
        for h in &c.handlers {
            let keys = c.keys.as_ref().map_or(String::new(), |k| format!(" ({k})"));
            out.push(trigger("menu", &id(c), &format!("menu of {}", window.name), &format!("{path}{keys}"), answers(h.function)));
        }
        waiting.extend(c.children.iter().rev().map(|child| (child, format!("{path} > "))));
    }
    let group = format!("{} {}{}", window.kind.to_lowercase(), window.name, caption(window));
    for c in window.all().into_iter().filter(|c| !c.menu) {
        for h in &c.handlers {
            let (id, title) = match std::ptr::eq(c, window) {
                true => (window.name.clone(), h.event.clone()),
                false => (id(c), format!("{} {}{}, {}", c.kind, c.full_name(), caption(c), h.event)),
            };
            out.push(trigger("event", &format!("{id}-{}", h.event), &group, &title, answers(h.function)));
        }
    }
}

/// Keeps the first of the triggers that share a name.
pub fn distinct(all: &mut Vec<Trigger>) {
    let mut seen = BTreeSet::new();
    all.retain(|t| seen.insert(t.id.clone()));
}

pub fn trigger(kind: &str, id: &str, group: &str, title: &str, answers: Vec<Answer>) -> Trigger {
    Trigger { id: format!("{kind}-{id}"), group: group.to_string(), title: title.to_string(), answers }
}

/// Menus, buttons and shortcuts of Windows programs.
fn commands(program: &Program, decompiler: &Decompiler, output: &Output) -> Vec<Trigger> {
    let resources = &program.image.resources;
    let items = || resources.menus.iter().flat_map(|m| m.items());
    let buttons = || resources.dialogs.iter().flat_map(|d| d.buttons());
    let fields = || resources.dialogs.iter().flat_map(|d| others(d).map(|o| o.1));
    let all: BTreeSet<u32> = items().map(|i| i.command).chain(buttons().map(|i| i.command)).chain(fields().map(|i| i.command)).chain(resources.keys.iter().map(|k| k.command)).collect();
    if all.is_empty() {
        return Vec::new();
    }
    let answers = Answers::new(program, decompiler, output, &all);
    let mut out = Vec::new();
    for m in &resources.menus {
        for i in m.items() {
            let keys: Vec<&str> = resources.keys.iter().filter(|k| k.command == i.command).map(|k| k.text.as_str()).collect();
            let keys = if keys.is_empty() { String::new() } else { format!(" ({})", keys.join(", ")) };
            let title = format!("{}{keys}", i.text);
            out.push(trigger("menu", &format!("{}-{}", m.name, i.command), &format!("menu {}", m.name), &title, answers.of_window(i.command)));
        }
    }
    for d in &resources.dialogs {
        let title = Some(label(&d.title)).filter(|t| !t.is_empty()).map_or(String::new(), |t| format!(" \"{t}\""));
        for b in d.buttons() {
            let other = buttons().filter(|o| o.command == b.command).count() > 1;
            let found = answers.of_dialog(&d.name, b.command, b.command >= STANDARD || !other);
            out.push(trigger("button", &format!("{}-{}", d.name, b.command), &format!("dialog {}{title}", d.name), &b.text, found));
        }
        // The others rarely run something, so only those that do are there.
        for (kind, i) in others(d) {
            let shared = fields().filter(|o| o.command == i.command).count() > 1;
            let found = answers.of_dialog(&d.name, i.command, !shared);
            if !found.is_empty() {
                out.push(trigger("control", &format!("{}-{}", d.name, i.command), &format!("dialog {}{title}", d.name), &format!("{kind} {}", i.command), found));
            }
        }
    }
    for k in resources.keys.iter().filter(|k| items().all(|i| i.command != k.command)) {
        out.push(trigger("key", &k.command.to_string(), "shortcuts", &k.text, answers.of_window(k.command)));
    }
    out
}

/// What the procedures of a program answer to its commands.
struct Answers {
    /// Those of each dialog, by its name.
    dialogs: BTreeMap<String, BTreeSet<u64>>,
    by_procedure: BTreeMap<u64, BTreeMap<u32, Answer>>,
    /// Functions of the tables of commands.
    tables: BTreeMap<u32, BTreeSet<u64>>,
}

impl Answers {
    fn new(program: &Program, decompiler: &Decompiler, output: &Output, all: &BTreeSet<u32>) -> Answers {
        let mut dialogs: BTreeMap<String, BTreeSet<u64>> = BTreeMap::new();
        for (name, procedure) in output.callbacks.iter().filter_map(|c| opened(&program.image, c)) {
            dialogs.entry(name).or_default().insert(procedure);
        }
        let called: BTreeSet<u64> = output.calls.iter().filter_map(|c| c.to).collect();
        let given: BTreeSet<u64> = dialogs.values().flatten().copied().collect();
        let candidates: Vec<u64> = output.functions.iter().map(|f| f.addr).filter(|a| given.contains(a) || !called.contains(a)).collect();
        let reactions = |p: u64| {
            let found = decompiler.reactions(p, all).into_iter().map(|r| {
                let function = r.path.last().map_or(p, |p| p.function);
                (r.command, Answer { at: r.at, function, calls: r.calls.into_iter().collect(), path: r.path })
            });
            (p, found.collect())
        };
        let by_procedure = decompiler.procedures(&candidates).into_iter().map(reactions).collect();
        Answers { dialogs, by_procedure, tables: tables(program) }
    }

    fn find(&self, command: u32, wanted: impl Fn(&u64) -> bool) -> Vec<Answer> {
        self.by_procedure.iter().filter(|p| wanted(p.0)).filter_map(|p| p.1.get(&command).cloned()).collect()
    }

    /// Without those of dialogs, unless nothing else answers.
    fn of_window(&self, command: u32) -> Vec<Answer> {
        let mut out = self.find(command, |p| self.dialogs.values().all(|d| !d.contains(p)));
        out.extend(self.tables.get(&command).into_iter().flatten().map(|f| Answer::whole(*f)));
        if out.is_empty() {
            out = self.find(command, |_| true);
        }
        out
    }

    /// `unique` is false for a command that other dialogs have too: it only
    /// leads somewhere when the procedure of this one is known.
    fn of_dialog(&self, dialog: &str, command: u32, unique: bool) -> Vec<Answer> {
        match self.dialogs.get(&dialog.to_uppercase()) {
            Some(own) => self.find(command, |p| own.contains(p)),
            None if unique => self.of_window(command),
            None => Vec::new(),
        }
    }
}

/// The dialog that a call opens, and its procedure.
fn opened(image: &Image, c: &Callback) -> Option<(String, u64)> {
    let name = c.library.trim_end_matches(['A', 'W']);
    if name != "DialogBoxParam" && name != "CreateDialogParam" {
        return None;
    }
    let dialog = c.arguments.get(1).copied().flatten()?;
    c.arguments.get(3).copied().flatten()?;
    let name = if dialog < 0x1_0000 {
        dialog.to_string()
    } else if c.library.ends_with('W') {
        let units = (0..256).map_while(|i| image.read_uint(dialog + 2 * i, 2).filter(|u| *u != 0));
        String::from_utf16_lossy(&units.map(|u| u as u16).collect::<Vec<_>>())
    } else {
        image.c_string(dialog)?
    };
    Some((name.to_uppercase(), c.function))
}

/// Tables of the Microsoft Foundation Classes. Each entry has a message, a
/// detail, the first and last commands, the kind of function and the function.
fn tables(program: &Program) -> BTreeMap<u32, BTreeSet<u64>> {
    let mut out: BTreeMap<u32, BTreeSet<u64>> = BTreeMap::new();
    let word = u64::from(program.image.abi.word());
    for s in program.image.sections.iter().filter(|s| !s.exec) {
        for (i, _) in s.data.chunks_exact(4).enumerate().filter(|c| c.1 == [0x11, 1, 0, 0]) {
            let at = s.addr + 4 * i as u64;
            let short = |i: u64| program.image.read_uint(at + 4 * i, 4);
            let (Some(0), Some(first), Some(last)) = (short(1), short(2), short(3)) else { continue };
            let kind = program.image.read_uint(at + 16, word).unwrap_or(0);
            let function = program.image.read_uint(at + 16 + word, word).unwrap_or(0);
            let function = program.behind(function).unwrap_or(function);
            let known = (1..0x100).contains(&kind) && program.functions.contains_key(&function);
            if known && first > 0 && first <= last && last < 0x1_0000 {
                for command in first..=last {
                    out.entry(command as u32).or_default().insert(function);
                }
            }
        }
    }
    out
}
