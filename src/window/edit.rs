//! Changes to the project: names, declarations, structures and comments.
//! Each one is a decision, as `bgh project set` writes them.

use super::document::{Document, Page};
use super::code::{self, Word};
use crate::view::{ItemKind, ShownItem};
use bgh::model::is_identifier;
use bgh::project::Project;
use eframe::egui::{self, Key, Ui};
use std::path::PathBuf;

/// What a change is about.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    Function(u64),
    Variable(u64),
    /// Of a .NET program.
    Type(u64),
    /// In the function at this address, with the name that the C shows.
    Local(u64, String),
}

/// A name that changes, to show it before the analysis answers.
#[derive(Debug, Clone, PartialEq)]
pub struct Rename {
    /// Only in this function.
    pub function: Option<u64>,
    pub old: String,
    pub new: String,
}

impl Rename {
    fn back(&self) -> Rename {
        Rename { function: self.function, old: self.new.clone(), new: self.old.clone() }
    }
}

/// What undoing or redoing brings back.
pub struct Step {
    project: Project,
    rename: Option<Rename>,
}

pub enum Question {
    Rename(Target, String),
    Declare(Target),
    Comment(u64),
    /// The group of a function, by its address.
    Feature(u64),
    /// The name of a group, by its short name.
    Group(String),
}

/// A small window with one line to fill in.
pub struct Dialog {
    question: Question,
    text: String,
    error: Option<String>,
    fresh: bool,
}

/// The window with the structures. Which one is shown, and its text.
#[derive(Default)]
pub struct Structures {
    chosen: Option<String>,
    text: String,
    error: Option<String>,
}

#[cfg(test)]
impl Structures {
    pub fn set(&mut self, text: &str) {
        self.text = text.into();
    }
}

#[derive(Default)]
pub struct Editing {
    pub project: Project,
    /// What the file contains.
    saved: Project,
    pub path: Option<PathBuf>,
    undo: Vec<Step>,
    redo: Vec<Step>,
    pub dialog: Option<Dialog>,
    pub structures: Option<Structures>,
}

/// Most changes that can be undone.
const MOST_STEPS: usize = 500;

impl Editing {
    pub fn new(project: Project, path: Option<PathBuf>) -> Editing {
        Editing { saved: project.clone(), project, path, ..Editing::default() }
    }

    pub fn unsaved(&self) -> bool {
        self.project != self.saved
    }

    pub fn is_saved(&mut self, path: PathBuf) {
        self.saved = self.project.clone();
        self.path = Some(path);
    }

    pub fn change(&mut self, project: Project, rename: Option<&Rename>) {
        let before = std::mem::replace(&mut self.project, project);
        self.undo.push(Step { project: before, rename: rename.map(Rename::back) });
        if self.undo.len() > MOST_STEPS {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Goes one change back, or forward again. Returns the name to show, if
    /// something happened.
    pub fn travel(&mut self, back: bool) -> Option<Option<Rename>> {
        let (from, to) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        let step = from.pop()?;
        let left = std::mem::replace(&mut self.project, step.project);
        to.push(Step { project: left, rename: step.rename.as_ref().map(Rename::back) });
        Some(step.rename)
    }

    pub fn ask(&mut self, question: Question, d: &Document) {
        let text = match &question {
            Question::Rename(_, name) => name.clone(),
            Question::Declare(target) => declared(&self.project, target, d),
            Question::Comment(at) => self.project.comments.get(at).cloned().unwrap_or_default(),
            Question::Feature(at) => self.project.features.get(at).cloned().unwrap_or_else(|| d.features(*at).join(", ")),
            Question::Group(id) => d.view.features.iter().find(|g| g.id == *id).map(|g| g.title.clone()).unwrap_or_default(),
        };
        self.dialog = Some(Dialog { question, text, error: None, fresh: true });
    }
}

/// How the project names a member or a type of a .NET program.
pub fn item(i: &ShownItem) -> Target {
    match i.kind {
        ItemKind::Function => Target::Function(i.addr),
        ItemKind::Variable => Target::Variable(i.addr),
        ItemKind::Type => Target::Type(i.addr),
    }
}

/// What a word of the C stands for, when it can be changed.
pub fn target(d: &Document, page: Page, line: usize, word: &Word) -> Option<Target> {
    if d.view.managed {
        let local = d.method(page, line).filter(|f| !word.member && d.has_local(*f, &word.text));
        let local = local.map(|f| Target::Local(d.view.functions[f].addr, word.text.clone()));
        return local.or_else(|| d.item(page, line, &word.text).map(item));
    }
    if word.member {
        return None;
    }
    let (page, _) = d.home(page, line);
    if let Some(f) = d.named(&word.text) {
        return Some(Target::Function(d.view.functions[f].addr));
    }
    if let Some(v) = d.view.variables.iter().find(|v| v.text == word.text) {
        return Some(Target::Variable(v.addr));
    }
    match page {
        Page::Function(f) => Some(Target::Local(d.view.functions[f].addr, word.text.clone())),
        _ => None,
    }
}

/// The declaration to start from: that of the project, or that of the C.
fn declared(project: &Project, target: &Target, d: &Document) -> String {
    let (decided, shown) = match target {
        Target::Function(a) => (project.functions.get(a), d.function(*a).and_then(|f| d.prototype(f))),
        Target::Variable(a) => (project.variables.get(a), d.view.variables.iter().find(|v| v.addr == *a).and_then(|v| d.global(&v.text))),
        Target::Local(..) | Target::Type(_) => (None, None),
    };
    // A decision can be a name alone, and the C then says more.
    let decided = decided.cloned();
    decided.clone().filter(|t| !is_identifier(t)).or(shown).or(decided).unwrap_or_default()
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The project with another name for something.
fn rename(project: &Project, target: &Target, old: &str, new: &str, d: &Document) -> Result<Change, String> {
    if !new.is_empty() && !is_identifier(new) {
        return Err("a name has only letters, digits and _, and does not start with a digit".into());
    }
    let mut out = project.clone();
    let mut function = None;
    let (kind, at, list) = match target {
        Target::Local(f, _) => {
            function = Some(*f);
            // The project knows a variable by the name that it had first.
            let names = project.locals.get(f);
            let first = names.and_then(|n| n.iter().find(|n| n.1 == old)).map_or(old, |n| n.0);
            let known = names.is_some_and(|n| n.contains_key(first));
            if new.is_empty() || new == first {
                if known {
                    out.set(&format!("remove local 0x{f:x} {first}"))?;
                }
                return Ok((out, Some(Rename { function, old: old.into(), new: first.into() })));
            }
            out.set(&format!("local 0x{f:x} {first} {new}"))?;
            return Ok((out, Some(Rename { function, old: old.into(), new: new.into() })));
        }
        Target::Function(a) => ("function", *a, &project.functions),
        Target::Variable(a) => ("variable", *a, &project.variables),
        Target::Type(a) => ("type", *a, &project.types),
    };
    let decided = list.get(&at);
    if new.is_empty() {
        match decided {
            Some(t) if is_identifier(t) => out.set(&format!("remove {kind} 0x{at:x}"))?,
            Some(_) => return Err("its declaration gives this name: change the declaration".into()),
            None => {}
        }
        // The first name is only known by the analysis.
        return Ok((out, Some(Rename { function, old: old.into(), new: old.into() })));
    }
    // Many members of classes share a name: the analysis says which can.
    let managed = d.view.managed;
    if !managed && new != old && (d.named(new).is_some() || d.view.variables.iter().any(|v| v.text == new)) {
        return Err(format!("`{new}` is already the name of something else"));
    }
    let text = match decided {
        Some(t) if !is_identifier(t) => code::renamed(t, old, new),
        _ => new.to_string(),
    };
    out.set(&format!("{kind} 0x{at:x} {text}"))?;
    let shown = Rename { function, old: old.into(), new: new.into() };
    Ok((out, Some(shown).filter(|_| !managed)))
}

/// The project with another declaration. An empty one goes back to the C alone.
fn declare(project: &Project, target: &Target, text: &str) -> Result<Project, String> {
    let text = one_line(text);
    let text = text.trim_end_matches([';', ' ']);
    let mut out = project.clone();
    let (kind, at, known) = match target {
        Target::Function(a) => ("function", a, project.functions.contains_key(a)),
        Target::Variable(a) => ("variable", a, project.variables.contains_key(a)),
        Target::Type(_) => return Err("the types of a .NET program are known".into()),
        Target::Local(..) => return Err("the type of a local variable cannot be changed yet".into()),
    };
    if text.is_empty() {
        if known {
            out.set(&format!("remove {kind} 0x{at:x}"))?;
        }
        return Ok(out);
    }
    out.set(&format!("{kind} 0x{at:x} {text}"))?;
    // Parameters now have their name in the declaration.
    if let (Target::Function(_), Some(names)) = (target, out.locals.get_mut(at)) {
        let words = code::parts(text, &|_| false);
        names.retain(|_, new| words.iter().all(|w| w.1 != new));
        if names.is_empty() {
            out.locals.remove(at);
        }
    }
    Ok(out)
}

/// The project with a decision made of a text, or without it when it is empty.
fn decide(project: &Project, what: &str, known: bool, text: &str) -> Result<Project, String> {
    let mut out = project.clone();
    let text = one_line(text);
    if !text.is_empty() {
        out.set(&format!("{what} {text}"))?;
    } else if known {
        out.set(&format!("remove {what}"))?;
    }
    Ok(out)
}

/// Adds a structure, or replaces the one that was chosen.
fn structure(project: &Project, before: Option<&str>, text: &str) -> Result<(Project, String), String> {
    let mut out = project.clone();
    // A comment would swallow the rest once everything is on one line.
    if text.contains("//") || text.contains("/*") {
        return Err("comments are not accepted inside a structure".into());
    }
    let mut line = one_line(text);
    if !line.ends_with(';') {
        line.push(';');
    }
    if !line.starts_with("struct ") && !line.starts_with("union ") {
        return Err("it starts with `struct` or `union`, then its name".into());
    }
    let tag = line.split('{').next().unwrap_or_default().trim().to_string();
    if before != Some(&tag) && project.structures.iter().any(|s| s.0 == tag) {
        return Err(format!("there is already a `{tag}`"));
    }
    // Another name takes the same place, because their order matters.
    if let Some(s) = before.and_then(|b| out.structures.iter_mut().find(|s| s.0 == b)) {
        s.0 = tag.clone();
    }
    out.set(&line)?;
    Ok((out, tag))
}

/// Puts each field on its line, to make the text easier to change.
fn spread(line: &str) -> String {
    let line = line.trim();
    let Some((head, rest)) = line.split_once('{') else { return line.to_string() };
    let Some((fields, tail)) = rest.rsplit_once('}') else { return line.to_string() };
    let fields = fields.split_inclusive(';').map(str::trim).filter(|f| !f.is_empty());
    format!("{}{{\n{}}}{tail}", head, fields.map(|f| format!("    {f}\n")).collect::<String>())
}

/// What a dialog decided.
pub type Change = (Project, Option<Rename>);

impl Dialog {
    #[cfg(test)]
    pub fn text(&self) -> &str {
        &self.text
    }

    fn title(&self) -> String {
        match &self.question {
            Question::Rename(_, name) => format!("Rename {name}"),
            Question::Declare(Target::Function(_)) => "Declaration of the function".into(),
            Question::Declare(_) => "Declaration of the variable".into(),
            Question::Comment(at) => format!("Comment at 0x{at:x}"),
            Question::Feature(at) => format!("Feature of the function at 0x{at:x}"),
            Question::Group(_) => "Name of the group".into(),
        }
    }

    fn help(&self) -> &'static str {
        match &self.question {
            Question::Rename(..) => "Leave it empty to go back to the first name.",
            Question::Declare(Target::Function(_)) => "In C, such as: int read(struct packet *p, int size). Leave it empty to remove it.",
            Question::Declare(_) => "In C, such as: struct packet *first. Leave it empty to remove it.",
            Question::Comment(_) => "Leave it empty to remove the comment.",
            Question::Feature(_) => "The name of one group, new or not. `none` takes it out of all, and nothing leaves it to the analysis.",
            Question::Group(_) => "Two groups with the same name become one. Leave it empty to go back to the first name.",
        }
    }

    fn answer(&self, project: &Project, d: &Document) -> Result<Change, String> {
        let text = self.text.trim();
        match &self.question {
            Question::Rename(target, old) => rename(project, target, old, text, d),
            Question::Declare(target) => declare(project, target, text).map(|p| (p, None)),
            Question::Comment(at) => decide(project, &format!("comment 0x{at:x}"), project.comments.contains_key(at), text).map(|p| (p, None)),
            Question::Feature(at) => decide(project, &format!("feature 0x{at:x}"), project.features.contains_key(at), text).map(|p| (p, None)),
            Question::Group(id) => decide(project, &format!("group {id}"), project.groups.contains_key(id), text).map(|p| (p, None)),
        }
    }
}

impl Editing {
    /// Draws the dialog and the structures. Returns a change to make.
    pub fn ui(&mut self, ctx: &egui::Context, d: &Document) -> Option<Change> {
        let changed = self.ask_ui(ctx, d);
        changed.or_else(|| self.structures_ui(ctx))
    }

    fn ask_ui(&mut self, ctx: &egui::Context, d: &Document) -> Option<Change> {
        let dialog = self.dialog.as_mut()?;
        let (mut done, mut close) = (false, ctx.input(|i| i.key_pressed(Key::Escape)));
        let window = egui::Window::new(dialog.title()).id(egui::Id::unique("question")).collapsible(false).resizable(false);
        window.anchor(egui::Align2::CENTER_CENTER, [0.0, -80.0]).show(ctx, |ui| {
            let field = ui.add(egui::TextEdit::singleline(&mut dialog.text).font(egui::TextStyle::Monospace).desired_width(560.0));
            if std::mem::take(&mut dialog.fresh) {
                field.request_focus();
                select_all(ui, field.id, dialog.text.chars().count());
            }
            done = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            ui.weak(dialog.help());
            if let Some(e) = &dialog.error {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
            ui.horizontal(|ui| {
                done |= ui.button("OK").clicked();
                close |= ui.button("Cancel").clicked();
            });
        });
        let mut out = None;
        if done && !close {
            match dialog.answer(&self.project, d) {
                Ok(change) => {
                    close = true;
                    out = Some(change).filter(|c| c.0 != self.project);
                }
                Err(e) => {
                    dialog.error = Some(e);
                    dialog.fresh = true;
                }
            }
        }
        if close {
            self.dialog = None;
        }
        out
    }

    fn structures_ui(&mut self, ctx: &egui::Context) -> Option<Change> {
        let state = self.structures.as_mut()?;
        let (mut open, mut out) = (true, None);
        egui::Window::new("Structures").open(&mut open).collapsible(false).default_size([620.0, 340.0]).min_size([420.0, 260.0]).show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (tag, text) in &self.project.structures {
                    if ui.selectable_label(state.chosen.as_ref() == Some(tag), tag).clicked() {
                        *state = Structures { chosen: Some(tag.clone()), text: spread(text), error: None };
                    }
                }
                if ui.button("New").clicked() {
                    *state = Structures { text: "struct name {\n    int first;\n};".into(), ..Structures::default() };
                }
            });
            if self.project.structures.is_empty() && state.text.is_empty() {
                ui.label("The project has no structure yet. Once one is written here, declarations can use it.");
            }
            if state.text.is_empty() && state.chosen.is_none() {
                return;
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Apply").clicked() {
                    match structure(&self.project, state.chosen.as_deref(), &state.text) {
                        Ok((project, tag)) => {
                            *state = Structures { chosen: Some(tag), text: state.text.clone(), error: None };
                            out = Some((project, None));
                        }
                        Err(e) => state.error = Some(e),
                    }
                }
                let chosen = state.chosen.clone().filter(|t| self.project.structures.iter().any(|s| s.0 == *t));
                if ui.add_enabled(chosen.is_some(), egui::Button::new("Remove")).clicked() {
                    let mut project = self.project.clone();
                    project.structures.retain(|s| Some(&s.0) != chosen.as_ref());
                    *state = Structures::default();
                    out = Some((project, None));
                }
            });
            egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                ui.add(egui::TextEdit::multiline(&mut state.text).code_editor().desired_rows(10).desired_width(f32::INFINITY));
            });
            if let Some(e) = &state.error {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
        });
        if !open {
            self.structures = None;
        }
        out.filter(|c| c.0 != self.project)
    }
}

/// Selects the whole text of a field, so that typing replaces it.
fn select_all(ui: &Ui, id: egui::Id, length: usize) {
    use egui::text::{CCursor, CCursorRange};
    let mut state = egui::text_edit::TextEditState::load(ui.ctx(), id).unwrap_or_default();
    state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(length))));
    state.store(ui.ctx(), id);
}
