//! The window: functions on the left, C in the middle, machine code on the
//! right. It never reads the program itself: `Open` asks the restricted process.

mod code;
mod document;
mod files;
#[cfg(test)]
mod tests;

use crate::view::View;
use code::Kind;
use document::{Document, Hit, Page, MOST_HITS};
use eframe::egui::{self, Key, Modifiers, PointerButton, RichText, Sense, TextStyle, Ui};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Reads a program in the restricted process: what to show and warnings.
type Opened = Result<(View, Vec<String>), String>;
type Open = dyn Fn(&Files, Arc<AtomicBool>) -> Opened + Send + Sync;

/// What a view is made from.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Files {
    pub program: PathBuf,
    pub project: Option<PathBuf>,
}

/// Characters of a line that are drawn. A few lines are enormous tables.
const WIDEST: usize = 2000;

/// Opens the window and returns when it is closed.
pub fn run(files: Option<Files>, open: impl Fn(&Files, Arc<AtomicBool>) -> Opened + Send + Sync + 'static) -> Result<(), String> {
    system::leave_console();
    let viewport = egui::ViewportBuilder::default().with_title("BigGameHunter").with_app_id("biggamehunter").with_inner_size([1280.0, 800.0]);
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    let create = move |cc: &eframe::CreationContext| {
        let mut app = App::new(Arc::new(open));
        if let Some(files) = files {
            app.open(&cc.egui_ctx, files);
        }
        Ok(Box::new(app) as Box<dyn eframe::App>)
    };
    // Parts of the toolkit stop the program when a library of the system is
    // missing, as on a server.
    let shown = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| eframe::run_native("BigGameHunter", options, Box::new(create))));
    let problem = match shown {
        Ok(Ok(())) => return Ok(()),
        Ok(Err(e)) => format!("cannot open the window: {e}"),
        Err(_) => "the window stopped".to_string(),
    };
    Err(format!("{problem}. `bgh --help` lists the commands that need no window"))
}

struct Loading {
    files: Files,
    since: Instant,
    stop: Arc<AtomicBool>,
    answer: Receiver<Opened>,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Calls,
    Search,
    Messages,
}

/// What a click or a key asks for. Applied once everything is drawn.
enum Action {
    /// Shows the list of files, for a project or for a program.
    Browse(bool),
    /// A file, and whether it is a project.
    Open(PathBuf, bool),
    CloseProject,
    Stop,
    Go(Page, Option<usize>),
    /// A function, at one of its instructions.
    GoTo(usize, u64),
    Line(usize),
    Insn(u64),
    Back,
    Forward,
    Search,
}

struct App {
    opener: Arc<Open>,
    browser: files::Browser,
    loading: Option<Loading>,
    error: Option<String>,
    files: Option<Files>,
    document: Option<Document>,
    filter: String,
    show_all: bool,
    /// Functions that the list shows, and the filter they were chosen with.
    listed: Vec<usize>,
    listed_for: Option<(String, bool)>,
    page: Page,
    lines: BTreeSet<usize>,
    insns: BTreeSet<u64>,
    /// Rows to bring into view: C, machine code, list.
    show_line: Option<usize>,
    show_insn: Option<usize>,
    show_name: bool,
    history: Vec<(Page, Option<usize>)>,
    at: usize,
    tab: Tab,
    wanted: String,
    hits: Vec<Hit>,
    focus_search: bool,
}

impl App {
    fn new(opener: Arc<Open>) -> App {
        App {
            opener,
            browser: files::Browser::new(),
            loading: None,
            error: None,
            files: None,
            document: None,
            filter: String::new(),
            show_all: false,
            listed: Vec::new(),
            listed_for: None,
            page: Page::Data,
            lines: BTreeSet::new(),
            insns: BTreeSet::new(),
            show_line: None,
            show_insn: None,
            show_name: false,
            history: Vec::new(),
            at: 0,
            tab: Tab::Calls,
            wanted: String::new(),
            hits: Vec::new(),
            focus_search: false,
        }
    }

    fn open(&mut self, ctx: &egui::Context, files: Files) {
        self.stop();
        self.error = None;
        self.browser.open = false;
        let (send, answer) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let (opener, ctx, path, flag) = (self.opener.clone(), ctx.clone(), files.clone(), stop.clone());
        std::thread::spawn(move || {
            // The window may have gone on to something else.
            let _ = send.send(opener(&path, flag));
            ctx.request_repaint();
        });
        self.loading = Some(Loading { files, since: Instant::now(), stop, answer });
    }

    fn stop(&mut self) {
        if let Some(l) = self.loading.take() {
            l.stop.store(true, Ordering::Relaxed);
        }
    }

    fn receive(&mut self, ctx: &egui::Context) {
        let Some(loading) = &self.loading else { return };
        let answer = match loading.answer.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Empty) => return ctx.request_repaint_after(Duration::from_millis(200)),
            Err(TryRecvError::Disconnected) => Err("the analysis stopped without an answer".to_string()),
        };
        let files = self.loading.take().map(|l| l.files).unwrap_or_default();
        match answer {
            Ok((view, warnings)) => self.show(ctx, files, Document::new(view, warnings)),
            Err(e) => self.error = Some(format!("{}: {e}", files.project.unwrap_or(files.program).display())),
        }
    }

    fn show(&mut self, ctx: &egui::Context, files: Files, document: Document) {
        let name = files.program.file_name().unwrap_or_default().to_string_lossy().into_owned();
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!("{name} - BigGameHunter")));
        // A project leaves the same function in view, maybe under another name.
        let same = self.files.as_ref().is_some_and(|f| f.program == files.program);
        let before = match (&self.document, self.page) {
            (Some(d), Page::Function(f)) if same => document.function(d.view.functions[f].addr).map(Page::Function),
            _ => None,
        };
        let start = before.unwrap_or_else(|| document.start());
        self.tab = if document.warnings.is_empty() { Tab::Calls } else { Tab::Messages };
        // Without a function of its own, a program would look empty.
        self.show_all = !document.view.functions.iter().any(|f| f.own);
        self.document = Some(document);
        self.files = Some(files);
        self.filter.clear();
        self.wanted.clear();
        self.hits.clear();
        self.listed_for = None;
        self.history.clear();
        self.at = 0;
        self.go(start, None);
    }

    /// Goes to a new place and remembers it.
    fn go(&mut self, page: Page, line: Option<usize>) {
        self.history.truncate(self.at + 1);
        if self.history.last() != Some(&(page, line)) {
            self.history.push((page, line));
        }
        self.at = self.history.len() - 1;
        self.place(page, line);
    }

    fn place(&mut self, page: Page, line: Option<usize>) {
        self.page = page;
        self.lines.clear();
        self.insns.clear();
        self.show_line = Some(line.unwrap_or(0));
        self.show_insn = Some(0);
        self.show_name = true;
        if let Some(line) = line {
            self.select_line(line);
        }
    }

    fn select_line(&mut self, line: usize) {
        let Some(d) = &self.document else { return };
        self.lines = [line].into();
        self.insns = d.addresses(self.page, line).iter().copied().collect();
        if let (Page::Function(f), Some(first)) = (self.page, self.insns.first()) {
            self.show_insn = d.view.functions[f].code.iter().position(|i| i.addr == *first);
        }
    }

    fn select_insn(&mut self, addr: u64) {
        let Some(d) = &self.document else { return };
        self.insns = [addr].into();
        self.lines = d.lines_of(self.page, addr);
        self.show_line = self.lines.first().copied().or(self.show_line);
    }

    fn apply(&mut self, ctx: &egui::Context, action: Action) {
        match action {
            Action::Browse(project) => self.browser.show_near(self.files.as_ref().map(|f| f.project.as_ref().filter(|_| project).unwrap_or(&f.program).as_path()), project),
            Action::Open(program, false) => self.open(ctx, Files { program, project: None }),
            Action::Open(project, true) => match self.files.clone() {
                Some(files) => self.open(ctx, Files { project: Some(project), ..files }),
                None => self.error = Some("open the program first, then its project".into()),
            },
            Action::CloseProject => {
                if let Some(files) = self.files.clone() {
                    self.open(ctx, Files { project: None, ..files });
                }
            }
            Action::Stop => self.stop(),
            Action::Go(page, line) => self.go(page, line),
            Action::GoTo(f, addr) => {
                let page = Page::Function(f);
                let line = self.document.as_ref().and_then(|d| d.lines_of(page, addr).first().copied());
                self.go(page, line);
                self.select_insn(addr);
                let code = self.document.as_ref().map(|d| &d.view.functions[f].code);
                self.show_insn = code.and_then(|c| c.iter().position(|i| i.addr == addr));
            }
            Action::Line(line) => {
                // Coming back finds the line that was left.
                if let Some(place) = self.history.get_mut(self.at) {
                    place.1 = Some(line);
                }
                self.select_line(line);
            }
            Action::Insn(addr) => self.select_insn(addr),
            Action::Back if self.at > 0 => self.travel(self.at - 1),
            Action::Forward if self.at + 1 < self.history.len() => self.travel(self.at + 1),
            Action::Back | Action::Forward => {}
            Action::Search => {
                self.hits = self.document.as_ref().map(|d| d.search(&self.wanted)).unwrap_or_default();
                self.tab = Tab::Search;
            }
        }
    }

    fn travel(&mut self, at: usize) {
        self.at = at;
        let (page, line) = self.history[at];
        self.place(page, line);
    }

    fn keys(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        ctx.input_mut(|i| {
            if i.consume_key(Modifiers::COMMAND, Key::O) {
                actions.push(Action::Browse(false));
            }
            if i.consume_key(Modifiers::COMMAND, Key::F) {
                self.focus_search = true;
            }
            if i.consume_key(Modifiers::ALT, Key::ArrowLeft) || i.pointer.button_pressed(PointerButton::Extra1) {
                actions.push(Action::Back);
            }
            if i.consume_key(Modifiers::ALT, Key::ArrowRight) || i.pointer.button_pressed(PointerButton::Extra2) {
                actions.push(Action::Forward);
            }
            if let Some(file) = i.raw.dropped_files.first().map(|f| f.path().to_path_buf()) {
                actions.push(Action::Open(file.clone(), is_project(&file)));
            }
        });
    }

    fn draw(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let mut actions = Vec::new();
        self.receive(&ctx);
        self.keys(&ctx, &mut actions);
        egui::Panel::top("bar").show(ui, |ui| self.bar(ui, &mut actions));
        if self.document.is_some() {
            egui::Panel::bottom("details").resizable(true).default_size(180.0).min_size(60.0).show(ui, |ui| self.details(ui, &mut actions));
            egui::Panel::left("functions").resizable(true).default_size(240.0).min_size(120.0).show(ui, |ui| self.list(ui, &mut actions));
            egui::Panel::right("machine").resizable(true).default_size(430.0).min_size(120.0).show(ui, |ui| self.machine(ui, &mut actions));
            egui::CentralPanel::default().show(ui, |ui| self.source(ui, &mut actions));
        } else {
            egui::CentralPanel::default().show(ui, |ui| self.welcome(ui, &mut actions));
        }
        actions.extend(self.browser.ui(&ctx).map(|(file, project)| Action::Open(file, project)));
        if !actions.is_empty() {
            actions.into_iter().for_each(|a| self.apply(&ctx, a));
            ctx.request_repaint();
        }
    }

    fn bar(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            ui.menu_button("File", |ui| self.menu(ui, actions));
            if ui.add_enabled(self.at > 0, egui::Button::new(RichText::new("←").monospace())).on_hover_text("Back (Alt+Left)").clicked() {
                actions.push(Action::Back);
            }
            if ui.add_enabled(self.at + 1 < self.history.len(), egui::Button::new(RichText::new("→").monospace())).on_hover_text("Forward (Alt+Right)").clicked() {
                actions.push(Action::Forward);
            }
            if self.document.is_some() {
                let field = ui.add(egui::TextEdit::singleline(&mut self.wanted).hint_text("Search names, strings and C").desired_width(260.0));
                if std::mem::take(&mut self.focus_search) {
                    field.request_focus();
                }
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if ui.button("Search").clicked() || enter {
                    actions.push(Action::Search);
                }
            }
            if let Some(project) = self.files.as_ref().and_then(|f| f.project.as_ref()) {
                ui.label(format!("Project: {}", project.file_name().unwrap_or_default().to_string_lossy())).on_hover_text(project.display().to_string());
            }
            self.progress(ui, actions);
            if let Some(e) = self.error.clone() {
                if ui.small_button("Hide").clicked() {
                    self.error = None;
                }
                ui.add(egui::Label::new(RichText::new(&e).color(ui.visuals().error_fg_color)).truncate()).on_hover_text(e);
            }
        });
    }

    fn menu(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        if ui.add(egui::Button::new("Open a program…").shortcut_text("Ctrl+O")).clicked() {
            actions.push(Action::Browse(false));
        }
        let project = self.files.as_ref().and_then(|f| f.project.as_ref());
        if ui.add_enabled(self.files.is_some(), egui::Button::new("Open a project…")).clicked() {
            actions.push(Action::Browse(true));
        }
        if ui.add_enabled(project.is_some(), egui::Button::new("Close the project")).clicked() {
            actions.push(Action::CloseProject);
        }
    }

    fn progress(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        if let Some(l) = &self.loading {
            ui.spinner();
            let name = l.files.program.file_name().unwrap_or_default().to_string_lossy();
            ui.label(format!("Reading {name}, {} s", l.since.elapsed().as_secs()));
            if ui.button("Stop").clicked() {
                actions.push(Action::Stop);
            }
        }
    }

    fn welcome(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() / 3.0);
            ui.heading("BigGameHunter");
            ui.label("Drop a Windows or Linux program here, or choose one.");
            ui.add_space(8.0);
            if self.loading.is_none() && ui.button("Choose a program").clicked() {
                actions.push(Action::Browse(false));
            }
        });
    }

    fn list(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let Some(d) = &self.document else { return };
        ui.add_space(4.0);
        ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("Filter functions").desired_width(f32::INFINITY));
        ui.checkbox(&mut self.show_all, "Also those of libraries");
        let asked = (self.filter.to_lowercase(), self.show_all);
        if self.listed_for.as_ref() != Some(&asked) {
            let functions = d.view.functions.iter().enumerate();
            let kept = functions.filter(|(_, f)| (f.own || asked.1) && (f.name.to_lowercase().contains(&asked.0) || format!("0x{:x}", f.addr).contains(&asked.0)));
            self.listed = kept.map(|(i, _)| i).collect();
            self.listed_for = Some(asked);
        }
        ui.label(RichText::new(format!("{} functions", self.listed.len())).weak());
        if ui.selectable_label(self.page == Page::Data, "Data and types").clicked() {
            actions.push(Action::Go(Page::Data, None));
        }
        ui.separator();
        ui.spacing_mut().item_spacing.y = 0.0;
        let height = ui.text_style_height(&TextStyle::Monospace) + 4.0;
        let mut area = egui::ScrollArea::vertical().id_salt("list").auto_shrink(false);
        if std::mem::take(&mut self.show_name) {
            let row = self.listed.iter().position(|f| self.page == Page::Function(*f));
            if let Some(row) = row {
                let (id, room) = (ui.make_persistent_id("list seen"), ui.available_height());
                let top = ui.data(|m| m.get_temp::<f32>(id)).unwrap_or(0.0);
                let y = row as f32 * height;
                if y < top || y + height > top + room {
                    area = area.vertical_scroll_offset((y - room / 3.0).max(0.0));
                }
            }
        }
        let seen = ui.make_persistent_id("list seen");
        let out = area.show_rows(ui, height, self.listed.len(), |ui, rows| {
            for &f in &self.listed[rows] {
                let function = &d.view.functions[f];
                let mut name = RichText::new(&function.name).monospace();
                if !function.own {
                    name = name.weak();
                }
                let button = egui::Button::selectable(self.page == Page::Function(f), name).truncate();
                let answer = left(ui, height, button);
                if answer.on_hover_text(format!("0x{:x}, found by: {}", function.addr, function.found)).clicked() {
                    actions.push(Action::Go(Page::Function(f), None));
                }
            }
        });
        ui.data_mut(|m| m.insert_temp(seen, out.state.clamped_offset().y));
    }

    fn source(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let Some(d) = &self.document else { return };
        let count = d.length(self.page);
        ui.horizontal(|ui| {
            ui.strong(d.name(self.page));
            if count > 0 && ui.small_button("Copy").clicked() {
                let text: Vec<&str> = (0..count).map(|l| d.line(self.page, l)).collect();
                ui.ctx().copy_text(text.join("\n"));
            }
        });
        ui.separator();
        if count == 0 {
            ui.label("This function belongs to a library or to the compiler, so no C is made for it. Its machine code is on the right.");
            return;
        }
        let is_function = |w: &str| d.named(w).is_some();
        let digits = count.to_string().len();
        let (page, lines) = (self.page, &self.lines);
        rows(ui, ("c", page_id(page)), count, self.show_line.take(), |ui, line| {
            let text = shortened(d.line(page, line));
            let parts = code::parts(&text, &is_function);
            let clicked = row(ui, &format!("{:>digits$}", line + 1), &parts, lines.contains(&line))?;
            let target = clicked.and_then(|c| code::word_at(&parts, c)).and_then(|w| d.named(&w));
            // The name of the function in its own first line leads nowhere.
            actions.push(match target {
                Some(f) if page != Page::Function(f) => Action::Go(Page::Function(f), None),
                _ => Action::Line(line),
            });
            Some(())
        });
    }

    fn machine(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let Some(d) = &self.document else { return };
        let Page::Function(f) = self.page else {
            ui.label("Machine code appears here for functions.");
            return;
        };
        let function = &d.view.functions[f];
        ui.horizontal(|ui| {
            ui.strong("Machine code");
            ui.label(RichText::new(format!("0x{:x}, found by: {}", function.addr, function.found)).weak());
        });
        ui.separator();
        let insns = &self.insns;
        rows(ui, ("machine", f), function.code.len(), self.show_insn.take(), |ui, i| {
            let insn = &function.code[i];
            let text = shortened(&insn.text);
            let parts = code::insn_parts(&text);
            let clicked = row(ui, &format!("{:x}", insn.addr), &parts, insns.contains(&insn.addr))?;
            let target = clicked.and_then(|c| code::word_at(&parts, c)).and(insn.target).and_then(|t| d.function(t));
            actions.push(target.map_or(Action::Insn(insn.addr), |f| Action::Go(Page::Function(f), None)));
            Some(())
        });
    }

    fn details(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let Some(d) = &self.document else { return };
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.tab, Tab::Calls, "Calls");
            ui.selectable_value(&mut self.tab, Tab::Search, "Search results");
            let title = if d.warnings.is_empty() { "Program".to_string() } else { format!("Program ({} warnings)", d.warnings.len()) };
            ui.selectable_value(&mut self.tab, Tab::Messages, title);
        });
        ui.separator();
        match self.tab {
            Tab::Calls => calls(ui, d, self.page, actions),
            Tab::Search => results(ui, d, &self.hits, actions),
            Tab::Messages => {
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    for w in &d.warnings {
                        ui.colored_label(ui.visuals().warn_fg_color, w);
                    }
                    ui.monospace(&d.view.summary);
                });
            }
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.draw(ui);
    }
}

/// Closing the window ends the analysis too: the process is stopped by the
/// thread that waits for it, which needs a moment.
impl Drop for App {
    fn drop(&mut self) {
        if let Some(l) = self.loading.take() {
            l.stop.store(true, Ordering::Relaxed);
            let _ = l.answer.recv_timeout(Duration::from_secs(2));
        }
    }
}

/// Adds a button as wide as the list, with its text on the left.
fn left(ui: &mut Ui, height: f32, button: egui::Button) -> egui::Response {
    let layout = egui::Layout::left_to_right(egui::Align::Center).with_main_justify(true).with_main_align(egui::Align::Min);
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), height), layout, |ui| ui.add(button)).inner
}

fn is_project(file: &Path) -> bool {
    file.extension().is_some_and(|e| e.eq_ignore_ascii_case("bgh"))
}

fn page_id(page: Page) -> usize {
    match page {
        Page::Function(f) => f + 1,
        Page::Data => 0,
    }
}

fn shortened(line: &str) -> String {
    match line.char_indices().nth(WIDEST) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line.to_string(),
    }
}

/// Draws the visible rows of a long list, and brings one into view if asked.
fn rows(ui: &mut Ui, id: impl std::hash::Hash + std::fmt::Debug, count: usize, show: Option<usize>, mut draw: impl FnMut(&mut Ui, usize) -> Option<()>) {
    ui.spacing_mut().item_spacing.y = 0.0;
    let height = ui.text_style_height(&TextStyle::Monospace) + 2.0;
    let room = ui.available_height();
    let key = ui.make_persistent_id(&id).with("top");
    let mut area = egui::ScrollArea::both().id_salt(&id).auto_shrink(false);
    if let Some(row) = show {
        // A row that can already be seen does not move the text.
        let top = ui.data(|m| m.get_temp::<f32>(key));
        let y = row as f32 * height;
        if top.is_none_or(|top| y < top || y + 2.0 * height > top + room) {
            area = area.vertical_scroll_offset((y - room / 3.0).max(0.0));
        }
    }
    let out = area.show_rows(ui, height, count, |ui, visible| {
        for i in visible {
            draw(ui, i);
        }
    });
    ui.data_mut(|m| m.insert_temp(key, out.state.clamped_offset().y));
}

/// Draws one line with its number or address. When it is clicked, returns the
/// character that was under the pointer, if there is one.
fn row(ui: &mut Ui, label: &str, parts: &[(Kind, &str)], selected: bool) -> Option<Option<usize>> {
    let font = TextStyle::Monospace.resolve(ui.style());
    let height = ui.text_style_height(&TextStyle::Monospace) + 2.0;
    let weak = ui.visuals().weak_text_color();
    let label = ui.painter().layout_no_wrap(label.to_string(), font.clone(), weak);
    let text = ui.painter().layout_job(code::job(parts, &font, ui.visuals()));
    let margin = label.size().x + 14.0;
    let width = (margin + text.size().x + 8.0).max(ui.available_width());
    let (rect, answer) = ui.allocate_exact_size(egui::vec2(width, height), Sense::click());
    let start = rect.min + egui::vec2(margin, 1.0);
    let under = |p: egui::Pos2| {
        let inside = p.x >= start.x && p.x < start.x + text.size().x;
        // The cursor goes to the nearest gap: half a letter back gives the letter.
        let half = font.size * 0.25;
        inside.then(|| text.cursor_from_pos(egui::vec2((p.x - start.x - half).max(0.0), height / 2.0)).index.into())
    };
    if selected {
        ui.painter().rect_filled(rect, 0.0, ui.visuals().selection.bg_fill.gamma_multiply(0.45));
    } else if answer.hovered() {
        ui.painter().rect_filled(rect, 0.0, ui.visuals().widgets.hovered.weak_bg_fill.gamma_multiply(0.4));
    }
    let over = answer.hover_pos().and_then(under).and_then(|c| code::word_at(parts, c));
    if over.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    ui.painter().galley(rect.min + egui::vec2(4.0, 1.0), label, weak);
    let plain = ui.visuals().text_color();
    ui.painter().galley(start, text.clone(), plain);
    answer.clicked().then(|| answer.interact_pointer_pos().and_then(under))
}

fn calls(ui: &mut Ui, d: &Document, page: Page, actions: &mut Vec<Action>) {
    let Page::Function(f) = page else {
        ui.label("Choose a function to see its calls.");
        return;
    };
    ui.columns(2, |sides| {
        let lists = [("Called by", d.callers(f), true), ("Calls", d.callees(f), false)];
        for (ui, (title, list, up)) in sides.iter_mut().zip(lists) {
            ui.label(RichText::new(format!("{title} ({})", list.len())).strong());
            let height = ui.text_style_height(&TextStyle::Monospace) + 4.0;
            egui::ScrollArea::vertical().id_salt(title).auto_shrink(false).show_rows(ui, height, list.len(), |ui, rows| {
                for (name, to, site) in &list[rows] {
                    ui.horizontal(|ui| {
                        let text = RichText::new(name).monospace();
                        match to {
                            Some(to) if ui.link(text.clone()).clicked() => actions.push(if up { Action::GoTo(*to, *site) } else { Action::Go(Page::Function(*to), None) }),
                            Some(_) => {}
                            None => {
                                ui.label(text);
                            }
                        }
                        ui.label(RichText::new(format!("at 0x{site:x}")).weak());
                    });
                }
            });
        }
    });
}

fn results(ui: &mut Ui, d: &Document, hits: &[Hit], actions: &mut Vec<Action>) {
    if hits.is_empty() {
        ui.label("Nothing found.");
        return;
    }
    let shown = hits.len().min(MOST_HITS);
    let more = if hits.len() > MOST_HITS { ", only the first ones are shown" } else { "" };
    ui.label(RichText::new(format!("{shown} results{more}")).weak());
    let (count, functions) = (shown, |w: &str| d.named(w).is_some());
    rows(ui, "hits", count, None, |ui, i| {
        let hit = &hits[i];
        let label = format!("{:<9}{:<36.35}", hit.kind, hit.place);
        let text = shortened(&hit.text.replace('\n', " "));
        row(ui, &label, &code::parts(&text, &functions), false)?;
        actions.push(Action::Go(hit.page, hit.line));
        Some(())
    });
}

#[cfg(not(windows))]
mod system {
    pub fn leave_console() {}
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod system {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
        fn FreeConsole() -> i32;
    }

    /// Closes the console that Windows opens for a double click. One that was
    /// there before has another process in it, and stays.
    pub fn leave_console() {
        let mut list = [0u32; 2];
        // SAFETY: the list has room for the two entries that are announced.
        unsafe {
            if GetConsoleProcessList(list.as_mut_ptr(), 2) == 1 {
                FreeConsole();
            }
        }
    }
}
