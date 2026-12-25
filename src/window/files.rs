//! The list of files to open a program from.

use eframe::egui;
use std::path::{Path, PathBuf};

pub struct Browser {
    pub open: bool,
    /// Looks for a project, not for a program.
    project: bool,
    folder: PathBuf,
    /// Name, whether it is a folder.
    entries: Vec<(String, bool)>,
    problem: Option<String>,
    typed: String,
}

impl Browser {
    pub fn new() -> Browser {
        Browser { open: false, project: false, folder: PathBuf::new(), entries: Vec::new(), problem: None, typed: String::new() }
    }

    /// Shows the list, first next to a file that is already known.
    pub fn show_near(&mut self, file: Option<&Path>, project: bool) {
        self.open = true;
        self.project = project;
        if self.folder.as_os_str().is_empty() || file.is_some() {
            let near = file.and_then(|f| std::path::absolute(f).ok()?.parent().map(Path::to_path_buf));
            let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
            self.enter(near.or(home).or_else(|| std::env::current_dir().ok()).unwrap_or_else(|| "/".into()));
        }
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

    /// Returns the file that was chosen, and whether it is a project.
    pub fn ui(&mut self, ctx: &egui::Context) -> Option<(PathBuf, bool)> {
        if !self.open {
            return None;
        }
        let (mut open, mut chosen, mut next) = (true, None, None);
        let title = if self.project { "Open a project (.bgh)" } else { "Open a program" };
        let kept = |e: &&(String, bool)| e.1 || !self.project || super::is_project(Path::new(&e.0));
        let entries: Vec<(String, bool)> = self.entries.iter().filter(kept).cloned().collect();
        egui::Window::new(title).id(egui::Id::unique("files")).open(&mut open).collapsible(false).default_size([560.0, 420.0]).show(ctx, |ui| {
            ui.horizontal(|ui| {
                if ui.button("Up").clicked() {
                    next = self.folder.parent().map(Path::to_path_buf);
                }
                let line = ui.add(egui::TextEdit::singleline(&mut self.typed).desired_width(f32::INFINITY));
                if line.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    let path = PathBuf::from(self.typed.trim().trim_matches('"'));
                    if path.is_dir() {
                        next = Some(path);
                    } else if path.is_file() {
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
            if let Some(p) = &self.problem {
                ui.colored_label(ui.visuals().error_fg_color, p);
            }
            ui.separator();
            let height = ui.spacing().interact_size.y;
            egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, height, entries.len(), |ui, rows| {
                for (name, dir) in &entries[rows] {
                    let label = if *dir { format!("{name}/") } else { name.clone() };
                    if super::left(ui, height, egui::Button::selectable(false, label).truncate()).clicked() {
                        let path = self.folder.join(name);
                        if *dir { next = Some(path) } else { chosen = Some(path) }
                    }
                }
            });
        });
        self.open = open && chosen.is_none();
        if let Some(folder) = next {
            self.enter(folder);
        }
        chosen.map(|file| (file, self.project))
    }
}
