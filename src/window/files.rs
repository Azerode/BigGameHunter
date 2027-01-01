//! The window to choose files, to open one or to choose where to write. It is
//! laid out as the one of Windows, on every system.

use super::places::{home, places, Entry, Place};
use crate::bundle::{PART, SMALLEST};
use eframe::egui::{self, vec2, Align2, Color32, Key, Modifiers, Rect, Sense, Stroke, StrokeKind, TextStyle, Ui};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Purpose {
    Program,
    Project,
    SaveProject,
    /// A new folder for the C.
    Export,
    /// Symbols of the program that is open.
    Symbols,
    /// Signatures of one more library.
    Signatures,
}

impl Purpose {
    fn title(self) -> &'static str {
        match self {
            Purpose::Program => "Open a program",
            Purpose::Project => "Open a project (.bgh)",
            Purpose::SaveProject => "Save the project",
            Purpose::Export => "Export the C into a folder",
            Purpose::Symbols => "Open the symbols of the program",
            Purpose::Signatures => "Add the signatures of a library",
        }
    }

    /// The usual files, and the ends of their names.
    fn usual(self) -> Option<(&'static str, &'static [&'static str])> {
        match self {
            Purpose::Symbols => Some(("Symbols (.pdb, .debug) and type libraries (.ocx, .tlb, .olb, .dll)", &["pdb", "debug", "dbg", "ocx", "tlb", "olb", "dll"])),
            Purpose::Signatures => Some(("Signatures (.sig)", &["sig"])),
            _ => None,
        }
    }

    fn writes(self) -> bool {
        matches!(self, Purpose::SaveProject | Purpose::Export)
    }
}

/// What the user chooses about an export. Kept until the window closes.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// Characters in each part of a bundle for an AI.
    pub size: usize,
    /// Whether to stop at some distance from what is exported, and where.
    pub near: bool,
    pub depth: usize,
    /// Machine code under each line of C.
    pub asm: bool,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { size: PART, near: false, depth: 1, asm: false }
    }
}

impl Settings {
    fn ui(&mut self, ui: &mut Ui, kind: Kind) {
        if kind.for_ai {
            ui.horizontal(|ui| {
                ui.label("Size of each part");
                let size = egui::DragValue::new(&mut self.size).range(SMALLEST..=1_000_000).speed(500).suffix(" characters");
                ui.add(size).on_hover_text("Drag it, or click to type a number");
                ui.weak(format!("about {} tokens", self.size / 300 * 100));
            });
        } else {
            ui.checkbox(&mut self.asm, "Machine code under each line of C");
        }
        if kind.alone {
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.near, "Leave out the functions that are more than");
                ui.add_enabled(self.near, egui::DragValue::new(&mut self.depth).range(0..=50).speed(0.1));
                ui.label("calls away");
            });
        }
    }
}

/// What is exported, which decides the settings that make sense.
#[derive(Debug, Clone, Copy, Default)]
pub struct Kind {
    pub for_ai: bool,
    /// Only a part of the program.
    pub alone: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Column {
    Name,
    Date,
    Type,
    Size,
}

const COLUMNS: [(Column, &str); 4] = [(Column::Name, "Name"), (Column::Date, "Date modified"), (Column::Type, "Type"), (Column::Size, "Size")];

pub struct Browser {
    pub settings: Settings,
    pub kind: Kind,
    pub open: bool,
    purpose: Purpose,
    folder: PathBuf,
    entries: Vec<Entry>,
    places: Vec<Place>,
    /// Folders that were left, and those left by going back.
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    problem: Option<String>,
    /// The path while it is being typed.
    typed: Option<String>,
    /// Name of the file that is opened or written.
    name: String,
    selected: Option<String>,
    wanted: String,
    sort: (Column, bool),
    /// Only the files that can be programs.
    programs: bool,
    hidden: bool,
    /// The selected line has to come into view.
    follow: bool,
}

impl Browser {
    pub fn new() -> Browser {
        Browser {
            settings: Settings::default(),
            kind: Kind::default(),
            open: false,
            purpose: Purpose::Program,
            folder: PathBuf::new(),
            entries: Vec::new(),
            places: Vec::new(),
            back: Vec::new(),
            forward: Vec::new(),
            problem: None,
            typed: None,
            name: String::new(),
            selected: None,
            wanted: String::new(),
            sort: (Column::Name, true),
            programs: cfg!(windows),
            hidden: false,
            follow: false,
        }
    }

    /// Shows the list, first next to a file that is already known.
    pub fn show_near(&mut self, file: Option<&Path>, purpose: Purpose, name: String) {
        self.open = true;
        self.purpose = purpose;
        self.name = if purpose.writes() { name } else { String::new() };
        self.places = places();
        let near = file.and_then(|f| std::path::absolute(f).ok()?.parent().map(Path::to_path_buf));
        let known = Some(self.folder.clone()).filter(|f| !f.as_os_str().is_empty());
        self.read(near.or(known).or_else(home).or_else(|| std::env::current_dir().ok()).unwrap_or_else(|| "/".into()));
        self.back.clear();
        self.forward.clear();
    }

    /// Goes to a folder and remembers the one before.
    pub fn enter(&mut self, folder: PathBuf) {
        if folder != self.folder {
            self.back.push(self.folder.clone());
            self.forward.clear();
        }
        self.read(folder);
    }

    /// Back to the folder before, or forward again.
    pub fn travel(&mut self, back: bool) {
        let (from, to) = if back { (&mut self.back, &mut self.forward) } else { (&mut self.forward, &mut self.back) };
        if let Some(folder) = from.pop() {
            to.push(self.folder.clone());
            self.read(folder);
        }
    }

    fn read(&mut self, folder: PathBuf) {
        self.entries.clear();
        self.problem = None;
        self.typed = None;
        self.selected = None;
        self.wanted.clear();
        if !self.purpose.writes() {
            self.name.clear();
        }
        match std::fs::read_dir(&folder) {
            Ok(list) => self.entries.extend(list.flatten().map(|e| Entry::read(&e))),
            Err(e) => self.problem = Some(format!("cannot read this folder: {e}")),
        }
        self.folder = folder;
        self.sort_entries();
    }

    /// Folders always come first.
    fn sort_entries(&mut self) {
        let (column, up) = self.sort;
        self.entries.sort_by(|a, b| {
            let name = |e: &Entry| e.name.to_lowercase();
            let order = match column {
                Column::Name => name(a).cmp(&name(b)),
                Column::Date => a.changed.cmp(&b.changed),
                Column::Type => a.kind().cmp(&b.kind()),
                Column::Size => a.size.cmp(&b.size),
            };
            let order = if up { order } else { order.reverse() };
            b.folder.cmp(&a.folder).then(order).then_with(|| name(a).cmp(&name(b)))
        });
    }

    #[cfg(test)]
    pub fn programs_only(&mut self, only: bool) {
        self.programs = only;
    }

    fn shows(&self, e: &Entry) -> bool {
        let wanted = self.wanted.trim().to_lowercase();
        let fits = e.folder || match self.purpose {
            Purpose::Program => !self.programs || e.program(),
            Purpose::Project | Purpose::SaveProject => super::is_project(Path::new(&e.name)),
            Purpose::Export => false,
            Purpose::Symbols | Purpose::Signatures => {
                let ends = self.purpose.usual().map_or(&[][..], |u| u.1);
                !self.programs || Path::new(&e.name).extension().is_some_and(|x| ends.iter().any(|end| x.eq_ignore_ascii_case(end)))
            }
        };
        fits && (self.hidden || !e.hidden) && e.name.to_lowercase().contains(&wanted)
    }

    /// Where the typed name leads, and whether something would be replaced.
    fn written(&self) -> Option<(PathBuf, bool)> {
        let name = self.name.trim();
        // The folder is chosen above. A name with one inside would surprise.
        if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', ':']) {
            return None;
        }
        let mut path = self.folder.join(name);
        if self.purpose == Purpose::Export {
            let files = std::fs::read_dir(&path).into_iter().flatten().flatten();
            let there = files.into_iter().any(|f| crate::is_ours(&f.file_name().to_string_lossy()));
            return Some((path, there));
        }
        if !super::is_project(&path) {
            path = self.folder.join(format!("{name}.bgh"));
        }
        let there = path.exists();
        Some((path, there))
    }

    /// Follows a path that was typed, from this folder when it is a part of one.
    fn follow_path(&mut self, typed: &str) -> Option<PathBuf> {
        let path = self.folder.join(typed.trim().trim_matches('"'));
        if path.is_dir() {
            self.enter(path);
        } else if path.is_file() && !self.purpose.writes() {
            return Some(path);
        } else {
            self.problem = Some("there is no such file or folder".into());
        }
        None
    }

    /// What `Open` does: the folder or the file that is selected or typed.
    fn accept(&mut self) -> Option<PathBuf> {
        if self.purpose.writes() {
            return self.written().map(|w| w.0);
        }
        let name = if self.name.trim().is_empty() { self.selected.clone()? } else { self.name.clone() };
        self.follow_path(&name)
    }

    fn select(&mut self, e: &Entry) {
        self.selected = Some(e.name.clone());
        if !e.folder {
            self.name.clone_from(&e.name);
        } else if !self.purpose.writes() {
            self.name.clear();
        }
    }

    /// A double click, or Enter on the selected line.
    fn enter_entry(&mut self, e: &Entry) -> Option<PathBuf> {
        self.select(e);
        if e.folder {
            self.enter(self.folder.join(&e.name));
            return None;
        }
        // What exists is only replaced with the button, which says it.
        (!self.purpose.writes()).then(|| self.folder.join(&e.name))
    }

    /// Returns the path that was chosen, and what for.
    pub fn ui(&mut self, ctx: &egui::Context) -> Option<(PathBuf, Purpose)> {
        if !self.open {
            return None;
        }
        // While something is typed, Escape only leaves the field.
        let escape = !ctx.egui_wants_keyboard_input() && ctx.input(|i| i.key_pressed(Key::Escape));
        let (mut open, mut chosen) = (!escape, None);
        let screen = ctx.content_rect();
        let size = vec2(860.0, 560.0).min(screen.size() - vec2(24.0, 48.0));
        let title = if self.purpose == Purpose::Export && self.kind.for_ai { "Export for an AI into a folder" } else { self.purpose.title() };
        let window = egui::Window::new(title).id(egui::Id::unique("files")).default_size(size).default_pos(screen.center() - size / 2.0);
        window.open(&mut open).collapsible(false).min_size([420.0, 300.0]).show(ctx, |ui| {
            egui::Panel::top("files-bar").show(ui, |ui| {
                chosen = self.bar(ui);
                ui.add_space(4.0);
            });
            egui::Panel::bottom("files-name").show(ui, |ui| {
                let (path, cancel) = self.bottom(ui);
                chosen = chosen.take().or(path);
                self.open &= !cancel;
            });
            egui::Panel::left("files-places").resizable(true).default_size(140.0).min_size(80.0).show(ui, |ui| {
                ui.add_space(4.0);
                self.left(ui);
            });
            egui::CentralPanel::default().show(ui, |ui| chosen = chosen.take().or(self.list(ui)));
        });
        self.open &= open && chosen.is_none();
        chosen.map(|file| (file, self.purpose))
    }

    /// Back, forward and up, the path, and the search.
    fn bar(&mut self, ui: &mut Ui) -> Option<PathBuf> {
        let mut chosen = None;
        ui.horizontal(|ui| {
            if ui.add_enabled(!self.back.is_empty(), egui::Button::new("←")).on_hover_text("Back").clicked() {
                self.travel(true);
            }
            if ui.add_enabled(!self.forward.is_empty(), egui::Button::new("→")).on_hover_text("Forward").clicked() {
                self.travel(false);
            }
            let above = self.folder.parent().map(Path::to_path_buf);
            if ui.add_enabled(above.is_some(), egui::Button::new("↑")).on_hover_text("Up one folder").clicked() {
                above.into_iter().for_each(|a| self.enter(a));
            }
            let search = 180.0_f32.min(ui.available_width() / 3.0);
            let room = ui.available_width() - search - ui.spacing().item_spacing.x;
            chosen = self.path(ui, room);
            let inside = self.folder.file_name().map_or("this disk".into(), |n| n.to_string_lossy());
            ui.add(egui::TextEdit::singleline(&mut self.wanted).id(egui::Id::unique("files-search")).hint_text(format!("Search in {inside}")).desired_width(search));
        });
        chosen
    }

    /// The path as buttons, one for each folder. A click next to them, or
    /// Ctrl+L, gives a line to type in.
    fn path(&mut self, ui: &mut Ui, room: f32) -> Option<PathBuf> {
        let height = ui.spacing().interact_size.y;
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::L)) {
            self.typed = Some(self.folder.display().to_string());
        }
        if let Some(mut typed) = self.typed.take() {
            let id = egui::Id::unique("files-path");
            let line = ui.add_sized([room, height], egui::TextEdit::singleline(&mut typed).id(id));
            if !line.lost_focus() {
                line.request_focus();
                self.typed = Some(typed);
            } else if ui.input(|i| i.key_pressed(Key::Enter)) {
                return self.follow_path(&typed);
            }
            return None;
        }
        let (area, back) = ui.allocate_exact_size(vec2(room, height), Sense::click());
        let style = ui.visuals().widgets.inactive;
        ui.painter().rect(area, 4.0, ui.visuals().extreme_bg_color, Stroke::new(1.0, style.bg_fill), StrokeKind::Inside);
        let font = TextStyle::Button.resolve(ui.style());
        let color = ui.visuals().widgets.inactive.text_color();
        let mut parts: Vec<(PathBuf, f32, std::sync::Arc<egui::Galley>)> = Vec::new();
        let mut width = 24.0;
        for folder in self.folder.ancestors().filter(|f| !f.as_os_str().is_empty()) {
            let name = folder.file_name().map_or_else(|| folder.display().to_string(), |n| n.to_string_lossy().into_owned());
            let text = ui.painter().layout_no_wrap(name, font.clone(), color);
            width += text.size().x + 22.0;
            // The start of a long path is left out, never its end.
            if width > room && !parts.is_empty() {
                break;
            }
            parts.push((folder.to_path_buf(), text.size().x, text));
        }
        let cut = parts.last().is_some_and(|p| p.0.parent().is_some_and(|p| !p.as_os_str().is_empty()));
        let painter = ui.painter_at(area);
        let mut x = area.left() + 6.0;
        let mut next = None;
        for (i, (folder, wide, text)) in parts.into_iter().rev().enumerate() {
            if i > 0 || cut {
                let between = painter.text(egui::pos2(x, area.center().y), Align2::LEFT_CENTER, if i == 0 { "…" } else { "›" }, font.clone(), ui.visuals().weak_text_color());
                x = between.right() + 4.0;
            }
            let place = Rect::from_min_size(egui::pos2(x - 3.0, area.top() + 1.0), vec2(wide + 6.0, height - 2.0)).intersect(area);
            let part = ui.interact(place, ui.scope_id().with(("files-part", &folder)), Sense::click());
            if part.hovered() {
                painter.rect_filled(place, 3.0, ui.visuals().widgets.hovered.weak_bg_fill);
            }
            painter.galley(egui::pos2(x, area.center().y - text.size().y / 2.0), text, color);
            if part.clicked() {
                next = Some(folder);
            }
            x += wide + 5.0;
        }
        if back.on_hover_cursor(egui::CursorIcon::Text).clicked() {
            self.typed = Some(self.folder.display().to_string());
        }
        next.into_iter().for_each(|f| self.enter(f));
        None
    }

    /// The usual places.
    fn left(&mut self, ui: &mut Ui) {
        let mut next = None;
        egui::ScrollArea::vertical().id_salt("files-places").auto_shrink(false).show(ui, |ui| {
            for (i, p) in self.places.iter().enumerate() {
                if i > 0 && p.drive && !self.places[i - 1].drive {
                    ui.separator();
                }
                let icon = if p.drive { Icon::Drive } else { Icon::Folder };
                if line(ui, p.path == self.folder, |ui, area| named(ui, area, icon, &p.name)).on_hover_text(p.path.display().to_string()).clicked() {
                    next = Some(p.path.clone());
                }
            }
        });
        next.into_iter().for_each(|f| self.enter(f));
    }

    /// The files, with the titles of the columns above.
    fn list(&mut self, ui: &mut Ui) -> Option<PathBuf> {
        let height = ui.spacing().interact_size.y;
        let widths = widths(ui.available_width() - ui.spacing().scroll.bar_width - 6.0);
        let (titles, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        for ((column, title), area) in COLUMNS.into_iter().zip(columns(titles, widths)) {
            if area.width() <= 0.0 {
                continue;
            }
            let click = ui.interact(area, ui.scope_id().with(title), Sense::click());
            let color = if click.hovered() { ui.visuals().strong_text_color() } else { ui.visuals().weak_text_color() };
            let mark = if self.sort.0 != column { "" } else if self.sort.1 { " ⏶" } else { " ⏷" };
            cell(ui, area, &format!("{title}{mark}"), color, false);
            if click.clicked() {
                self.sort = (column, self.sort.0 != column || !self.sort.1);
                self.sort_entries();
            }
        }
        ui.separator();
        let shown: Vec<Entry> = self.entries.iter().filter(|e| self.shows(e)).cloned().collect();
        let mut chosen = self.keys(ui, &shown);
        if shown.is_empty() && self.problem.is_none() {
            let nothing = if self.purpose == Purpose::Export { "No folder here" } else if self.entries.is_empty() { "This folder is empty" } else { "Nothing to show here with this filter" };
            ui.weak(nothing);
        }
        let at = shown.iter().position(|e| Some(&e.name) == self.selected.as_ref());
        let mut area = egui::ScrollArea::vertical().id_salt(("files-list", &self.folder)).auto_shrink(false);
        if let Some(at) = at.filter(|_| std::mem::take(&mut self.follow)) {
            // Keeps some lines around the selected one.
            let step = height + ui.spacing().item_spacing.y;
            area = area.vertical_scroll_offset((at as f32 * step - ui.available_height() / 2.0).max(0.0));
        }
        area.show_rows(ui, height, shown.len(), |ui, rows| {
            for e in &shown[rows] {
                let row = line(ui, Some(&e.name) == self.selected.as_ref(), |ui, area| {
                    let areas = columns(area, widths);
                    let icon = if e.folder { Icon::Folder } else if e.program() { Icon::Program } else { Icon::File };
                    named(ui, areas[0], icon, &e.name);
                    let weak = ui.visuals().weak_text_color();
                    cell(ui, areas[1], &e.date(), weak, false);
                    cell(ui, areas[2], &e.kind(), weak, false);
                    cell(ui, areas[3], &e.size(), weak, true);
                });
                if row.double_clicked() {
                    chosen = chosen.take().or(self.enter_entry(e));
                } else if row.clicked() {
                    self.select(e);
                }
            }
        });
        chosen
    }

    /// The keyboard, while nothing is typed: arrows, Enter, Backspace, and the
    /// first letter of a name.
    fn keys(&mut self, ui: &Ui, shown: &[Entry]) -> Option<PathBuf> {
        if ui.ctx().egui_wants_keyboard_input() {
            return None;
        }
        let pressed = |key| ui.input(|i| i.key_pressed(key));
        let at = shown.iter().position(|e| Some(&e.name) == self.selected.as_ref());
        if pressed(Key::Backspace) {
            self.folder.parent().map(Path::to_path_buf).into_iter().for_each(|a| self.enter(a));
            return None;
        }
        if pressed(Key::Enter) {
            return at.and_then(|at| self.enter_entry(&shown[at]));
        }
        let last = shown.len().checked_sub(1)?;
        let mut to = None;
        if pressed(Key::ArrowDown) {
            to = Some(at.map_or(0, |at| (at + 1).min(last)));
        } else if pressed(Key::ArrowUp) {
            to = Some(at.map_or(last, |at| at.saturating_sub(1)));
        } else if pressed(Key::Home) {
            to = Some(0);
        } else if pressed(Key::End) {
            to = Some(last);
        }
        let typed = ui.input(|i| i.events.iter().find_map(|e| if let egui::Event::Text(t) = e { Some(t.to_lowercase()) } else { None }));
        if let Some(letter) = typed {
            // The next one that starts with it, then the first again.
            let from = at.map_or(0, |at| at + 1);
            let starts = |i: &usize| shown[*i].name.to_lowercase().starts_with(&letter);
            to = (from..shown.len()).chain(0..from).find(starts);
        }
        if let Some(to) = to {
            self.select(&shown[to]);
            self.follow = true;
        }
        None
    }

    /// The name, what is shown, and the buttons. Also says whether to cancel.
    fn bottom(&mut self, ui: &mut Ui) -> (Option<PathBuf>, bool) {
        let (mut chosen, mut cancel) = (None, false);
        ui.add_space(4.0);
        if self.purpose == Purpose::Export {
            self.settings.ui(ui, self.kind);
        }
        if let Some(p) = &self.problem {
            ui.colored_label(ui.visuals().error_fg_color, p);
        }
        ui.horizontal(|ui| {
            ui.label(if self.purpose == Purpose::Export { "New folder" } else { "File name" });
            let room = (ui.available_width() - 200.0).max(80.0);
            let line = ui.add(egui::TextEdit::singleline(&mut self.name).id(egui::Id::unique("files-name")).desired_width(room));
            if line.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && !self.purpose.writes() {
                chosen = self.accept();
            }
            match self.purpose {
                Purpose::Program | Purpose::Symbols | Purpose::Signatures => {
                    let usual = self.purpose.usual().map_or("Programs and libraries", |u| u.0);
                    let name = |programs| if programs { usual } else { "All files" };
                    egui::ComboBox::from_id_salt("files-filter").width(ui.available_width()).selected_text(name(self.programs)).show_ui(ui, |ui| {
                        for programs in [true, false] {
                            ui.selectable_value(&mut self.programs, programs, name(programs));
                        }
                    });
                }
                Purpose::Project | Purpose::SaveProject => {
                    ui.weak("Projects (.bgh)");
                }
                Purpose::Export => {}
            }
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.hidden, "Hidden items");
            let target = self.written();
            let there = self.purpose.writes() && target.as_ref().is_some_and(|t| t.1);
            if there {
                ui.colored_label(ui.visuals().warn_fg_color, "It already exists");
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let button = |text: &str| egui::Button::new(text.to_string()).min_size(vec2(84.0, 0.0));
                cancel = ui.add(button("Cancel")).clicked();
                let (text, ready) = match self.purpose.writes() {
                    true => (if there { "Replace" } else { "Save" }, target.is_some()),
                    false => ("Open", !self.name.trim().is_empty() || self.selected.is_some()),
                };
                if ui.add_enabled(ready, button(text)).clicked() {
                    chosen = self.accept();
                }
            });
        });
        ui.add_space(2.0);
        (chosen, cancel)
    }
}

/// Widths of the columns after the name. In a narrow window, the last ones go.
fn widths(all: f32) -> [f32; 3] {
    let wanted = [130.0, 120.0, 90.0];
    let mut left = all - 170.0;
    wanted.map(|w| {
        left -= w;
        if left >= 0.0 { w } else { 0.0 }
    })
}

/// The places of the columns in a line.
fn columns(line: Rect, widths: [f32; 3]) -> [Rect; 4] {
    let name = line.width() - widths.iter().sum::<f32>() - 10.0;
    let mut x = line.left();
    [name, widths[0], widths[1], widths[2]].map(|w| {
        let area = Rect::from_min_size(egui::pos2(x, line.top()), vec2(w, line.height()));
        x += w;
        area
    })
}

/// A line as wide as the list, that can be selected.
fn line(ui: &mut Ui, selected: bool, draw: impl FnOnce(&Ui, Rect)) -> egui::Response {
    let (area, response) = ui.allocate_exact_size(vec2(ui.available_width(), ui.spacing().interact_size.y), Sense::click());
    let visuals = ui.visuals();
    if selected {
        ui.painter().rect_filled(area, 3.0, visuals.selection.bg_fill.gamma_multiply(0.6));
    } else if response.hovered() {
        ui.painter().rect_filled(area, 3.0, visuals.widgets.hovered.weak_bg_fill);
    }
    draw(ui, area);
    response
}

/// Text that ends with dots when it is too long.
fn cell(ui: &Ui, area: Rect, text: &str, color: Color32, right: bool) {
    let room = area.width() - 8.0;
    if room <= 0.0 {
        return;
    }
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), TextStyle::Button.resolve(ui.style()), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(room);
    let text = ui.painter().layout_job(job);
    let x = if right { area.right() - 4.0 - text.size().x } else { area.left() + 4.0 };
    ui.painter().galley(egui::pos2(x, area.center().y - text.size().y / 2.0), text, color);
}

fn named(ui: &Ui, area: Rect, icon: Icon, name: &str) {
    draw_icon(ui, Rect::from_center_size(egui::pos2(area.left() + 13.0, area.center().y), vec2(16.0, 14.0)), icon);
    cell(ui, Rect::from_min_max(egui::pos2(area.left() + 22.0, area.top()), area.max), name, ui.visuals().widgets.inactive.text_color(), false);
}

#[derive(Clone, Copy)]
enum Icon {
    Folder,
    File,
    Program,
    Drive,
}

fn draw_icon(ui: &Ui, area: Rect, icon: Icon) {
    let painter = ui.painter();
    let part = |x0: f32, y0: f32, x1: f32, y1: f32| Rect::from_min_max(area.lerp_inside(vec2(x0, y0)), area.lerp_inside(vec2(x1, y1)));
    let yellow = Color32::from_rgb(0xff, 0xca, 0x4f);
    let blue = Color32::from_rgb(0x3b, 0x9b, 0xe5);
    let gray = Color32::from_gray(0x90);
    let paper = Color32::from_gray(0xe8);
    match icon {
        Icon::Folder => {
            painter.rect_filled(part(0.0, 0.0, 0.5, 0.5), 1.5, yellow.gamma_multiply(0.75));
            painter.rect_filled(part(0.0, 0.18, 1.0, 1.0), 1.5, yellow);
        }
        Icon::File => {
            painter.rect(part(0.15, 0.0, 0.85, 1.0), 1.0, paper, Stroke::new(1.0, gray), StrokeKind::Inside);
            for y in [0.3, 0.5, 0.7] {
                painter.hline(part(0.3, y, 0.7, y).x_range(), area.lerp_inside(vec2(0.0, y)).y, Stroke::new(1.0, gray));
            }
        }
        Icon::Program => {
            painter.rect(part(0.0, 0.05, 1.0, 0.95), 1.5, paper, Stroke::new(1.0, blue), StrokeKind::Inside);
            painter.rect_filled(part(0.0, 0.05, 1.0, 0.35), 1.5, blue);
        }
        Icon::Drive => {
            painter.rect_filled(part(0.0, 0.3, 1.0, 0.85), 2.0, gray);
            painter.circle_filled(area.lerp_inside(vec2(0.82, 0.62)), 1.3, Color32::from_rgb(0x5f, 0xd0, 0x6a));
        }
    }
}
