//! The list of files, to open one or to choose where to write.

use crate::bundle::{PART, SMALLEST};
use eframe::egui::{self, Key, Ui};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Purpose {
    Program,
    Project,
    SaveProject,
    /// A new folder for the C.
    Export,
}

impl Purpose {
    fn title(self) -> &'static str {
        match self {
            Purpose::Program => "Open a program",
            Purpose::Project => "Open a project (.bgh)",
            Purpose::SaveProject => "Save the project",
            Purpose::Export => "Export the C into a folder",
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

pub struct Browser {
    pub settings: Settings,
    pub kind: Kind,
    pub open: bool,
    purpose: Purpose,
    folder: PathBuf,
    /// Name, whether it is a folder.
    entries: Vec<(String, bool)>,
    problem: Option<String>,
    typed: String,
    /// Name of what is written.
    name: String,
}

impl Browser {
    pub fn new() -> Browser {
        let empty = String::new();
        Browser { settings: Settings::default(), kind: Kind::default(), open: false, purpose: Purpose::Program, folder: PathBuf::new(), entries: Vec::new(), problem: None, typed: empty.clone(), name: empty }
    }

    /// Shows the list, first next to a file that is already known.
    pub fn show_near(&mut self, file: Option<&Path>, purpose: Purpose, name: String) {
        self.open = true;
        self.purpose = purpose;
        self.name = name;
        let near = file.and_then(|f| std::path::absolute(f).ok()?.parent().map(Path::to_path_buf));
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
        let known = Some(self.folder.clone()).filter(|f| !f.as_os_str().is_empty());
        self.enter(near.or(known).or(home).or_else(|| std::env::current_dir().ok()).unwrap_or_else(|| "/".into()));
    }

    pub fn enter(&mut self, folder: PathBuf) {
        self.typed = folder.display().to_string();
        self.entries.clear();
        self.problem = None;
        match std::fs::read_dir(&folder) {
            Ok(list) => {
                for e in list.flatten() {
                    let name = e.file_name().to_string_lossy().into_owned();
                    // Follows links, so that a link to a folder can be entered.
                    self.entries.push((name, std::fs::metadata(e.path()).is_ok_and(|m| m.is_dir())));
                }
                self.entries.sort_by_key(|(name, dir)| (!dir, name.to_lowercase()));
            }
            Err(e) => self.problem = Some(format!("cannot read this folder: {e}")),
        }
        self.folder = folder;
    }

    fn shows(&self, name: &str, dir: bool) -> bool {
        dir || match self.purpose {
            Purpose::Program => true,
            Purpose::Project | Purpose::SaveProject => super::is_project(Path::new(name)),
            Purpose::Export => false,
        }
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

    /// Returns the path that was chosen, and what for.
    pub fn ui(&mut self, ctx: &egui::Context) -> Option<(PathBuf, Purpose)> {
        if !self.open {
            return None;
        }
        let (mut open, mut chosen, mut next) = (true, None, None);
        let entries: Vec<(String, bool)> = self.entries.iter().filter(|(name, dir)| self.shows(name, *dir)).cloned().collect();
        let window = egui::Window::new(if self.purpose == Purpose::Export && self.kind.for_ai { "Export for an AI into a folder" } else { self.purpose.title() }).id(egui::Id::unique("files"));
        window.open(&mut open).collapsible(false).default_size([560.0, 420.0]).show(ctx, |ui| {
            ui.horizontal(|ui| {
                if ui.button("Up").clicked() {
                    next = self.folder.parent().map(Path::to_path_buf);
                }
                let line = ui.add(egui::TextEdit::singleline(&mut self.typed).desired_width(f32::INFINITY));
                if line.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    let path = PathBuf::from(self.typed.trim().trim_matches('"'));
                    if path.is_dir() {
                        next = Some(path);
                    } else if path.is_file() && !self.purpose.writes() {
                        chosen = Some(path);
                    } else {
                        self.problem = Some("there is no such file or folder".into());
                    }
                }
            });
            if cfg!(windows) {
                ui.horizontal_wrapped(|ui| {
                    for drive in ('A'..='Z').map(|d| format!("{d}:\\")).filter(|d| d.starts_with('C') || Path::new(d).exists()) {
                        if ui.small_button(&drive).clicked() {
                            next = Some(drive.into());
                        }
                    }
                });
            }
            if self.purpose.writes() {
                ui.horizontal(|ui| {
                    ui.label(if self.purpose == Purpose::Export { "New folder" } else { "Name" });
                    ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(260.0));
                    let target = self.written();
                    let there = target.as_ref().is_some_and(|t| t.1);
                    if ui.add_enabled(target.is_some(), egui::Button::new(if there { "Replace" } else { "Save" })).clicked() {
                        chosen = target.map(|t| t.0);
                    }
                    if there {
                        ui.colored_label(ui.visuals().warn_fg_color, "It already exists");
                    }
                });
            }
            if self.purpose == Purpose::Export {
                self.settings.ui(ui, self.kind);
            }
            if let Some(p) = &self.problem {
                ui.colored_label(ui.visuals().error_fg_color, p);
            }
            ui.separator();
            let height = ui.spacing().interact_size.y;
            egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, height, entries.len(), |ui, rows| {
                for (name, dir) in &entries[rows] {
                    let label = if *dir { format!("{name}/") } else { name.clone() };
                    if super::left(ui, height, egui::Button::selectable(false, label).truncate()).clicked() {
                        match (dir, self.purpose.writes()) {
                            (true, _) => next = Some(self.folder.join(name)),
                            (false, true) => self.name = name.clone(),
                            (false, false) => chosen = Some(self.folder.join(name)),
                        }
                    }
                }
            });
        });
        self.open = open && chosen.is_none();
        if let Some(folder) = next {
            self.enter(folder);
        }
        chosen.map(|file| (file, self.purpose))
    }
}
