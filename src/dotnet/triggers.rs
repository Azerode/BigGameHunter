//! What starts a feature of a .NET program: items of menus, buttons, timers and
//! other events, addresses that a web server answers, and what a library gives
//! to others.

use super::attributes::Value;
use super::setup::{setup, Mapped, Object, Setup};
use super::whole::Whole;
use super::{tables, Assembly, Type, TypeId};
use crate::decompile::Called;
use crate::features::triggers::{Answer, Trigger};
use crate::image::resources::shortcut;
use std::collections::{BTreeMap, BTreeSet};

const PUBLIC: u32 = 6;
const VIRTUAL: u32 = 0x40;
const STATIC: u32 = 0x10;
const SPECIAL: u32 = 0x800;

/// Methods that the system calls in a service.
const SERVICE: &[&str] = &["OnStart", "OnStop", "OnPause", "OnContinue", "OnShutdown", "OnCustomCommand", "OnSessionChange", "OnPowerEvent"];

struct Finder<'s, 'a> {
    a: &'s Assembly<'a>,
    whole: &'s Whole,
    /// The calls of each method that the source shows, in the order of places.
    calls: BTreeMap<u64, Vec<&'s Called>>,
    out: Vec<Trigger>,
    taken: BTreeSet<String>,
}

/// Finds the triggers of a program that has been written whole.
pub fn triggers(a: &Assembly, whole: &Whole) -> Vec<Trigger> {
    let mut calls: BTreeMap<u64, Vec<&Called>> = BTreeMap::new();
    for c in &whole.output.calls {
        calls.entry(c.from).or_default().push(c);
    }
    let setup = setup(a);
    let mut f = Finder { a, whole, calls, out: Vec::new(), taken: BTreeSet::new() };
    f.menus(&setup);
    f.events(&setup);
    f.web(&setup.mapped);
    f.controllers();
    f.services();
    if a.entry.is_none() {
        f.exports();
    }
    f.out
}

/// The name of an object on the screen, without the mark of its letter.
fn shown(text: &str) -> String {
    text.replace("&&", "\0").replace('&', "").replace('\0', "&").trim().to_string()
}

fn is_menu(object: &Object) -> bool {
    object.kind.contains("Menu")
}

/// Letters and digits only, for names in commands.
fn plain(text: &str) -> String {
    let words: Vec<&str> = text.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '.').filter(|w| !w.is_empty()).collect();
    words.join("-")
}

impl Finder<'_, '_> {
    /// The code that a method runs. Those inside another one only have their
    /// own part of it.
    fn answer(&self, method: usize) -> Option<Answer> {
        let at = self.a.address(method)?;
        let function = self.whole.home(at);
        if function == at {
            return Some(Answer::whole(at));
        }
        let body = self.a.body(method)?;
        let end = body.code.last().map_or(body.addr, |i| body.addr + u64::from(i.at));
        let inside = self.calls.get(&function).into_iter().flatten().filter(|c| (body.addr..=end).contains(&c.site));
        let calls: BTreeSet<u64> = inside.filter_map(|c| c.to).map(|to| self.whole.home(to)).filter(|to| *to != function).collect();
        Some(Answer { at, function, calls: calls.into_iter().collect(), path: Vec::new() })
    }

    fn add(&mut self, kind: &str, id: &str, group: String, title: String, methods: &[usize]) {
        let answers: Vec<Answer> = methods.iter().filter_map(|m| self.answer(*m)).collect();
        if answers.is_empty() {
            return;
        }
        let id = format!("{kind}-{}", plain(id));
        let mut free = id.clone();
        let mut n = 2;
        while !self.taken.insert(free.clone()) {
            free = format!("{id}-{n}");
            n += 1;
        }
        self.out.push(Trigger { id: free, group, title, answers });
    }

    fn type_name(&self, index: usize) -> String {
        self.a.type_title(TypeId::Own(index))
    }

    /// The types that a type of the program comes from, with those of
    /// libraries at the end.
    fn bases(&self, index: usize) -> Vec<String> {
        let mut out = Vec::new();
        let mut next = self.a.types[index].base.clone();
        while let Some(Type::Named(id, _)) = next.take().filter(|_| out.len() < super::setup::DEEPEST) {
            out.push(self.a.type_title(id));
            if let TypeId::Own(i) = id {
                next = self.a.types[i].base.clone();
            }
        }
        out
    }

    /// The type that a person would name for a method: without those that the
    /// compiler makes.
    fn owner(&self, mut index: usize) -> usize {
        while let Some(outer) = self.a.types[index].outer.filter(|_| self.a.types[index].name.contains('<')) {
            index = outer;
        }
        index
    }

    /// The window that has an object: `form MainForm "Notes"`.
    fn window(&self, setup: &Setup, maker: usize) -> String {
        let maker = self.owner(maker);
        let bases = self.bases(maker);
        let is = |names: &[&str]| bases.iter().any(|b| names.contains(&b.rsplit('.').next().unwrap_or(b)));
        let title = setup.objects.iter().find(|o| o.own == Some(maker)).and_then(|o| o.text.as_deref());
        let title = title.filter(|t| !t.is_empty()).map_or(String::new(), |t| format!(" \"{}\"", shown(t)));
        // The library that has the base may not be known.
        let word = if !title.is_empty() || is(&["Form", "Window", "Page"]) {
            "window"
        } else if is(&["Control", "ContentControl", "FrameworkElement"]) {
            "control"
        } else {
            "events of"
        };
        format!("{word} {}{title}", self.type_name(maker))
    }

    /// The name of an object for commands.
    fn name(&self, object: &Object, method: usize) -> String {
        match (&object.field, object.own) {
            (Some((owner, name)), _) => format!("{}.{name}", self.a.types[self.owner(*owner)].name),
            (None, Some(own)) => self.a.types[own].name.clone(),
            (None, None) => {
                let maker = &self.a.types[self.owner(object.maker)].name;
                let text = object.text.as_deref().map(shown).filter(|t| !plain(t).is_empty());
                format!("{maker}.{}", text.unwrap_or_else(|| self.a.methods[method].name.replace(['<', '>'], "")))
            }
        }
    }

    /// The methods that answer each event of an object.
    fn answered(object: &Object) -> Vec<(&str, Vec<usize>)> {
        let mut out: Vec<(&str, Vec<usize>)> = Vec::new();
        for x in &object.answers {
            match out.iter_mut().find(|o| o.0 == x.event) {
                Some(o) => o.1.push(x.method),
                None => out.push((&x.event, vec![x.method])),
            }
        }
        out
    }

    fn menus(&mut self, setup: &Setup) {
        for (id, object) in setup.objects.iter().enumerate().filter(|o| !o.1.answers.is_empty()) {
            let above = setup.above(id);
            if !is_menu(object) && !above.iter().any(|o| is_menu(o)) || object.own.is_some() {
                continue;
            }
            let text = |o: &Object| o.text.as_deref().map(shown).filter(|t| !t.is_empty());
            let mut path: Vec<String> = above.iter().filter(|o| o.own.is_none()).filter_map(|o| text(o)).collect();
            path.reverse();
            path.push(text(object).or_else(|| object.field.as_ref().map(|f| f.1.clone())).unwrap_or_else(|| format!("items that call {}", self.a.methods[object.answers[0].method].name)));
            let keys = object.keys.map(keys).filter(|k| !k.is_empty()).map_or(String::new(), |k| format!(" ({k})"));
            let owner = self.owner(object.field.as_ref().map_or(object.maker, |f| f.0));
            for (event, methods) in Self::answered(object) {
                let more = if ["Click", ""].contains(&event) { String::new() } else { format!(", {event}") };
                let id = format!("{}{}", self.name(object, methods[0]), if more.is_empty() { String::new() } else { format!(".{event}") });
                self.add("menu", &id, format!("menus of {}", self.type_name(owner)), format!("{}{keys}{more}", path.join(" > ")), &methods);
            }
        }
    }

    fn events(&mut self, setup: &Setup) {
        let done: BTreeSet<u64> = self.out.iter().flat_map(|t| &t.answers).map(|a| a.at).collect();
        let mut found: Vec<(String, &Object)> = Vec::new();
        for (id, object) in setup.objects.iter().enumerate().filter(|o| !o.1.answers.is_empty()) {
            if object.own.is_some() || !is_menu(object) && !setup.above(id).iter().any(|o| is_menu(o)) {
                let maker = object.own.or(object.field.as_ref().map(|f| f.0)).unwrap_or(object.maker);
                found.push((self.window(setup, maker), object));
            }
        }
        // All that a window has comes together.
        found.sort_by(|a, b| a.0.cmp(&b.0));
        for (window, object) in found {
            let text = object.text.as_deref().map(shown).filter(|t| !t.is_empty() && object.own.is_none());
            let short = object.kind.rsplit('.').next().unwrap_or("").to_string();
            let what = match (&text, &object.field) {
                (Some(t), _) => format!("{short} \"{t}\""),
                (None, Some(f)) => format!("{short} {}", f.1),
                (None, None) => short,
            };
            for (event, methods) in Self::answered(object) {
                // An answer that a menu gives too is one more way to reach it.
                let known = methods.iter().all(|m| self.a.address(*m).is_some_and(|a| done.contains(&a)));
                let title = match event {
                    _ if object.own.is_some() => event.to_string(),
                    "" => what.trim().to_string(),
                    _ => format!("{what}, {event}{}", if known { ", as the menu" } else { "" }).trim_start_matches([',', ' ']).to_string(),
                };
                let id = format!("{}.{event}", self.name(object, methods[0]));
                self.add(if event.is_empty() { "command" } else { "event" }, id.trim_end_matches('.'), window.clone(), title, &methods);
            }
        }
    }

    /// Addresses given with the method that answers them.
    fn web(&mut self, mapped: &[Mapped]) {
        for m in mapped {
            let verb = m.call.trim_start_matches("Map").to_uppercase();
            let title = if ["GET", "POST", "PUT", "DELETE", "PATCH"].contains(&verb.as_str()) { format!("{verb} {}", m.address) } else { m.address.clone() };
            self.add("web", &title.to_lowercase(), format!("web requests of {}", self.type_name(self.owner(m.maker))), title, &[m.method]);
        }
    }

    /// Verbs and address that the attributes of a method or a type give. `None`
    /// when they say that it answers nothing.
    fn route(&self, table: u8, index: usize) -> Option<(Vec<String>, Option<String>)> {
        let (mut verbs, mut route) = (Vec::new(), None);
        for mark in self.a.attributes(table, index as u32 + 1) {
            let Type::Named(id, _) = &mark.made_by.owner else { continue };
            let name = self.a.names_of(*id).1.trim_end_matches("Attribute");
            let verb = name.strip_prefix("Http").filter(|v| ["Get", "Post", "Put", "Delete", "Patch", "Head", "Options"].contains(v));
            verbs.extend(verb.map(str::to_uppercase));
            if verb.is_some() || ["Route", "RoutePrefix"].contains(&name) {
                if let Some(Value::Text(t)) = mark.values.first() {
                    route = Some(t.clone());
                }
            } else if name == "NonAction" {
                return None;
            } else if name == "WebMethod" {
                route = Some(self.a.methods[index].name.clone());
            }
        }
        Some((verbs, route))
    }

    /// Methods of the classes that answer a web server.
    fn controllers(&mut self) {
        for t in 0..self.a.types.len() {
            let is_controller = self.bases(t).iter().any(|b| ["Controller", "ControllerBase", "ApiController"].contains(&b.rsplit('.').next().unwrap_or(b)));
            let def = &self.a.types[t];
            let name = def.name.trim_end_matches("Controller");
            let prefix = self.route(tables::TYPE_DEF, t).and_then(|r| r.1);
            for m in def.methods.clone() {
                let method = &self.a.methods[m];
                let Some((verbs, route)) = self.route(tables::METHOD, m) else { continue };
                let is_action = is_controller && method.flags & 7 == PUBLIC && method.flags & (STATIC | SPECIAL) == 0 && !method.name.starts_with('.');
                let marked = !verbs.is_empty() || route.is_some();
                // Methods that replace those of a library are not addresses.
                let replaces = method.flags & VIRTUAL != 0 && method.flags & 0x100 == 0;
                if !marked && (!is_action || replaces) {
                    continue;
                }
                let own = match (&prefix, &route) {
                    (None, None) => "[controller]/[action]".to_string(),
                    (_, Some(r)) if r.starts_with(['/', '~']) => r.trim_start_matches('~').to_string(),
                    (p, r) => [p, r].into_iter().flatten().map(|t| t.trim_matches('/')).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("/"),
                };
                let address = format!("/{}", own.trim_start_matches('/')).replace("[controller]", name).replace("[action]", &method.name);
                let title = format!("{} {address}", verbs.join(", ")).trim_start().to_string();
                self.add("web", &format!("{name}.{}", self.a.methods[m].name), format!("web requests of {}", self.type_name(t)), title, &[m]);
            }
        }
    }

    fn services(&mut self) {
        for t in 0..self.a.types.len() {
            if self.bases(t).iter().any(|b| b == "System.ServiceProcess.ServiceBase") {
                for m in self.a.types[t].methods.clone() {
                    let name = self.a.methods[m].name.clone();
                    if SERVICE.contains(&name.as_str()) {
                        self.add("service", &format!("{}.{name}", self.a.types[t].name), format!("service {}", self.type_name(t)), name, &[m]);
                    }
                }
            }
        }
    }

    /// Whether other programs can use a type.
    fn is_public(&self, index: usize) -> bool {
        let def = &self.a.types[index];
        match (def.flags & 7, def.outer) {
            (1, _) => true,
            (2, Some(outer)) => self.is_public(outer),
            _ => false,
        }
    }

    fn exports(&mut self) {
        for t in (0..self.a.types.len()).filter(|t| self.is_public(*t)).collect::<Vec<_>>() {
            for m in self.a.types[t].methods.clone() {
                let method = &self.a.methods[m];
                let shown = self.a.address(m).is_some_and(|a| self.whole.output.places.contains_key(&a));
                if method.flags & 7 == PUBLIC && method.flags & SPECIAL == 0 && shown {
                    let title = format!("{}{}", method.name, self.a.show_params(&method.signature));
                    self.add("export", &self.a.title(m), format!("functions of {} for other programs", self.type_name(t)), title, &[m]);
                }
            }
        }
    }
}

/// `Ctrl+S`, for a number of `System.Windows.Forms.Keys`.
fn keys(number: i64) -> String {
    let flags = [(0x20000, 8), (0x40000, 16), (0x10000, 4)].iter().filter(|(bit, _)| number & bit != 0).fold(1, |all, (_, flag)| all | flag);
    if number & 0xffff == 0 { String::new() } else { shortcut(flags, number as u16) }
}

#[cfg(test)]
mod tests {
    use super::{keys, plain, shown};

    #[test]
    fn texts_are_shown_as_on_the_screen() {
        assert_eq!(shown("&Save && close"), "Save & close");
        assert_eq!(plain("get /notes/{id:int}"), "get-notes-id-int");
        assert_eq!(keys(0x20000 | 0x10000 | 0x53), "Ctrl+Shift+S");
        assert_eq!(keys(0x70), "F1");
    }
}
