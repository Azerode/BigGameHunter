//! The window: functions on the left, C in the middle, machine code on the
//! right. It never reads the program itself: `Open` asks the restricted process.

mod code;
mod document;
mod edit;
mod files;
mod graph;
mod list;
mod places;
mod recent;
mod select;
#[cfg(test)]
mod tests;

use crate::sandbox::Watch;
use crate::view::{Finding, View};
use bgh::outline::Line;
use bgh::packs::MANAGED_SOURCE;
use bgh::project::Project;
use code::{Kind, Word};
use document::{Document, Hit, Page, MOST_HITS};
use edit::{Editing, Question, Target};
use eframe::egui::{self, Key, Modifiers, PointerButton, RichText, Sense, TextStyle, Ui};
use files::Purpose;
use list::{class_row, function_row, listed_rows, Listed, Row};
use recent::{Memory, Recent};
use select::{Picker, Selection, Side};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Reads a program in the restricted process: what to show and warnings.
type Opened = Result<(View, Vec<String>), String>;
type Open = dyn Fn(&Asked, Arc<Watch>) -> Opened + Send + Sync;
/// Writes what a command gives into a folder, and says what was written.
type Export = dyn Fn(&Asked, Vec<String>, &Path, Arc<Watch>) -> Result<String, String> + Send + Sync;

/// What the restricted process does for the window.
pub struct Asker {
    pub open: Box<Open>,
    pub export: Box<Export>,
}

/// A part of a program that is exported alone.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    /// The option of `bgh export`, and its value.
    /// Both are empty for the whole program.
    pub option: &'static str,
    pub value: String,
    /// In small parts, with explanations for an AI.
    pub for_ai: bool,
}

impl Part {
    /// The command that exports it.
    fn command(&self, settings: &files::Settings) -> Vec<String> {
        let whole = self.option.is_empty();
        let mut out = vec![if whole && !self.for_ai { "decompile" } else { "export" }.to_string()];
        if !whole {
            out.extend([self.option.to_string(), self.value.clone()]);
            if settings.near {
                out.extend(["--depth".to_string(), settings.depth.to_string()]);
            }
        }
        if self.for_ai {
            out.extend(["--for-ai".to_string(), "--part-size".to_string(), settings.size.to_string()]);
        } else if settings.asm {
            out.push("--asm".to_string());
        }
        out
    }
}

/// What a view is made from.
#[derive(Debug, Clone, Default)]
pub struct Asked {
    pub program: PathBuf,
    pub project: Option<Project>,
    /// Chosen in the window, not found next to the program.
    pub symbols: Option<PathBuf>,
    /// More libraries to recognise.
    pub signatures: Vec<PathBuf>,
}

/// Characters of a line that are drawn. A few lines are enormous tables.
const WIDEST: usize = 2000;

/// Opens the window and returns when it is closed.
pub fn run(files: Option<(PathBuf, Option<PathBuf>)>, asker: Asker) -> Result<(), String> {
    system::leave_console();
    let memory = Memory::load();
    let (width, height) = memory.size.unwrap_or((1280, 800));
    let viewport = egui::ViewportBuilder::default().with_title("BigGameHunter").with_app_id("biggamehunter");
    let viewport = viewport.with_inner_size([width as f32, height as f32]).with_maximized(memory.maximized);
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    let create = move |cc: &eframe::CreationContext| {
        let mut app = App::new(Arc::new(asker));
        app.memory = memory;
        if let Some((program, project)) = files {
            app.open(&cc.egui_ctx, program, project);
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

/// Files that say more about the program that is open.
#[derive(Debug, Clone, Default, PartialEq)]
struct Extras {
    symbols: Option<PathBuf>,
    signatures: Vec<PathBuf>,
}

struct Loading {
    asked: Asked,
    /// The file of the project.
    path: Option<PathBuf>,
    /// The same program again, after a change.
    again: bool,
    /// The symbols and signatures before these ones, which may be wrong.
    before: Option<Extras>,
    since: Instant,
    watch: Arc<Watch>,
    answer: Receiver<Opened>,
}

/// An export that is being written.
struct Exporting {
    since: Instant,
    watch: Arc<Watch>,
    answer: Receiver<Result<String, String>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Calls,
    Features,
    Triggers,
    Forms,
    Classes,
    Behaviours,
    Search,
    Messages,
}

/// What a click or a key asks for. Applied once everything is drawn.
enum Action {
    /// Shows the list of files, for a project or for a program.
    Browse(Purpose),
    /// Chooses where to export a part of the program.
    Alone(Part),
    /// Something that the list of files gave.
    Chosen(PathBuf, Purpose),
    /// One of the last programs.
    Again(Recent),
    /// Forgets the last programs.
    Forget,
    /// Reads the program without the symbols and signatures that were chosen.
    WithoutExtras,
    CloseProject,
    Close,
    Save,
    Update,
    Ask(Question),
    /// The declaration of a parameter is that of its function.
    Refuse(&'static str),
    Structures,
    Undo,
    Redo,
    Stop,
    Go(Page, Option<usize>),
    /// A function, at one of its instructions.
    GoTo(usize, u64),
    /// The graph of the calls, from this function.
    Graph(usize),
    Line(usize),
    Insn(u64),
    Back,
    Forward,
    Search,
    Copy,
    SelectAll,
}

struct App {
    asker: Arc<Asker>,
    browser: files::Browser,
    loading: Option<Loading>,
    /// What the next export writes, when it is not everything.
    part: Option<Part>,
    exporting: Option<Exporting>,
    /// What the last export wrote.
    exported: Option<String>,
    error: Option<String>,
    program: Option<PathBuf>,
    extras: Extras,
    memory: Memory,
    /// The program that was open when the user asked to forget the last ones.
    forgotten: Option<PathBuf>,
    /// The part of the text that is selected.
    selection: Option<Selection>,
    edit: Editing,
    /// The last changes are not in the C yet.
    stale: bool,
    /// The problem in `error` comes from the last change.
    can_undo: bool,
    /// What waits for an answer about unsaved changes, or for their saving.
    leaving: Option<Action>,
    after_save: Option<Action>,
    closing: bool,
    /// Title of the window now.
    titled: String,
    document: Option<Document>,
    filter: String,
    show_all: bool,
    /// Functions that the list shows, and the filter they were chosen with.
    listed: Vec<usize>,
    /// What the list shows of them, with the classes.
    rows: Vec<Row>,
    graph: graph::Graph,
    /// Names of the classes that are open in the list.
    open: BTreeSet<String>,
    listed_for: Option<Listed>,
    /// The group that the list is limited to.
    feature: Option<String>,
    /// The page of the forms that is shown.
    form: usize,
    /// The class that is shown.
    class: usize,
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
    /// The name that was clicked last, and the line where a menu was opened.
    word: Option<Word>,
    menu: Option<(usize, Option<Word>)>,
}

impl App {
    fn new(asker: Arc<Asker>) -> App {
        App {
            asker,
            browser: files::Browser::new(),
            loading: None,
            part: None,
            exporting: None,
            exported: None,
            error: None,
            program: None,
            extras: Extras::default(),
            memory: Memory::default(),
            forgotten: None,
            selection: None,
            edit: Editing::default(),
            stale: false,
            can_undo: false,
            leaving: None,
            after_save: None,
            closing: false,
            titled: String::new(),
            document: None,
            filter: String::new(),
            show_all: false,
            listed: Vec::new(),
            rows: Vec::new(),
            graph: graph::Graph::default(),
            open: BTreeSet::new(),
            listed_for: None,
            feature: None,
            form: 0,
            class: 0,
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
            word: None,
            menu: None,
        }
    }

    fn open(&mut self, ctx: &egui::Context, program: PathBuf, path: Option<PathBuf>) {
        self.error = None;
        self.can_undo = false;
        let project = match path.as_deref().map(read_project).transpose() {
            Ok(project) => project,
            Err(e) => return self.error = Some(e),
        };
        self.browser.open = false;
        self.start(ctx, Asked { program, project, ..Asked::default() }, path, false);
    }

    /// Reads the same program again with the changes.
    fn update(&mut self, ctx: &egui::Context) {
        if let Some(program) = self.program.clone() {
            self.stale = true;
            let Extras { symbols, signatures } = self.extras.clone();
            self.start(ctx, Asked { program, project: Some(self.edit.project.clone()), symbols, signatures }, None, true);
        }
    }

    /// Reads the program again with other symbols or signatures.
    fn use_extras(&mut self, ctx: &egui::Context, extras: Extras) {
        self.browser.open = false;
        if self.document.is_none() || extras == self.extras {
            return;
        }
        // Those of a reading that is not over were not tried yet.
        let tried = self.loading.as_mut().and_then(|l| l.before.take());
        let before = tried.unwrap_or_else(|| self.extras.clone());
        self.error = None;
        self.extras = extras;
        self.update(ctx);
        if let Some(l) = &mut self.loading {
            l.before = Some(before);
        }
    }

    /// Opens one of the last programs, with the files that it was read with.
    fn open_again(&mut self, ctx: &egui::Context, recent: Recent) {
        self.error = None;
        self.can_undo = false;
        if !recent.program.is_file() {
            self.memory.recent.retain(|r| r.program != recent.program);
            self.memory.save();
            return self.error = Some(format!("{} is not there any more", recent.program.display()));
        }
        // What was deleted since is left out, and said.
        let (project, lost) = match recent.project.as_deref().map(read_project).transpose() {
            Ok(project) => (project, None),
            Err(e) => (None, Some(e)),
        };
        let path = recent.project.filter(|_| lost.is_none());
        let there = |f: &PathBuf| f.is_file();
        let (symbols, signatures) = (recent.symbols.filter(there), recent.signatures.into_iter().filter(there).collect());
        self.browser.open = false;
        self.start(ctx, Asked { program: recent.program, project, symbols, signatures }, path, false);
        self.error = lost;
    }

    /// Remembers the program that is open, and where the user is in it.
    fn remember(&mut self) {
        let (Some(d), Some(program)) = (&self.document, &self.program) else { return };
        if self.forgotten.as_ref() == Some(program) {
            return;
        }
        let known = self.memory.find(program).and_then(|r| r.place);
        let place = if let Page::Function(f) = self.page { Some(d.view.functions[f].addr) } else { known };
        let Extras { symbols, signatures } = self.extras.clone();
        self.memory.add(Recent { program: program.clone(), project: self.edit.path.clone(), symbols, signatures, place });
        self.memory.save();
    }

    fn start(&mut self, ctx: &egui::Context, asked: Asked, path: Option<PathBuf>, again: bool) {
        self.stop();
        let (send, answer) = mpsc::channel();
        let watch = Arc::new(Watch::default());
        let (asker, ctx, copy, flag) = (self.asker.clone(), ctx.clone(), asked.clone(), watch.clone());
        std::thread::spawn(move || {
            // The window may have gone on to something else.
            let _ = send.send((asker.open)(&copy, flag));
            ctx.request_repaint();
        });
        self.loading = Some(Loading { asked, path, again, before: None, since: Instant::now(), watch, answer });
    }

    fn stop(&mut self) {
        if let Some(l) = self.loading.take() {
            l.watch.stop.store(true, Ordering::Relaxed);
        }
    }

    fn receive(&mut self, ctx: &egui::Context) {
        let Some(loading) = &self.loading else { return };
        let answer = match loading.answer.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Empty) => return ctx.request_repaint_after(Duration::from_millis(200)),
            Err(TryRecvError::Disconnected) => Err("the analysis stopped without an answer".to_string()),
        };
        let Some(loading) = self.loading.take() else { return };
        match answer {
            Ok((view, warnings)) if loading.again => self.refresh(Document::new(view, warnings)),
            Ok((view, warnings)) => self.show(loading, Document::new(view, warnings)),
            Err(e) => {
                self.can_undo = loading.again && loading.before.is_none();
                if let Some(before) = loading.before {
                    // What is shown was made with the ones before.
                    self.extras = before;
                    self.stale = false;
                }
                self.error = Some(format!("{}: {e}", loading.path.unwrap_or(loading.asked.program).display()));
            }
        }
    }

    fn show(&mut self, loading: Loading, document: Document) {
        // A project leaves the same function in view, maybe under another name.
        let same = self.program.as_ref() == Some(&loading.asked.program);
        let before = match (&self.document, self.page) {
            (Some(d), Page::Function(f)) if same => document.function(d.view.functions[f].addr).map(Page::Function),
            _ => None,
        };
        self.remember();
        let last = self.memory.find(&loading.asked.program).and_then(|r| document.function(r.place?)).map(Page::Function);
        let start = before.or(last).unwrap_or_else(|| document.start());
        self.tab = if document.warnings.is_empty() { Tab::Calls } else { Tab::Messages };
        // Without a function of its own, a program would look empty.
        self.show_all = !document.view.functions.iter().any(|f| f.own);
        let project = loading.asked.project.unwrap_or_else(|| Project { program: document.view.program, ..Project::default() });
        self.edit = Editing::new(project, loading.path);
        self.document = Some(document);
        self.extras = Extras { symbols: loading.asked.symbols, signatures: loading.asked.signatures };
        self.program = Some(loading.asked.program);
        self.stale = false;
        self.exported = None;
        self.filter.clear();
        self.feature = None;
        self.form = 0;
        self.class = 0;
        self.wanted.clear();
        self.hits.clear();
        self.listed_for = None;
        self.open.clear();
        self.graph = graph::Graph::default();
        self.history.clear();
        self.at = 0;
        self.go(start, None);
        self.forgotten = None;
        self.remember();
    }

    /// Shows the same program after a change, at the same place.
    fn refresh(&mut self, document: Document) {
        let Some(old) = self.document.take() else { return };
        self.stale = false;
        let new: Vec<&String> = document.warnings.iter().filter(|w| !old.warnings.contains(w)).collect();
        if let Some(w) = new.first() {
            self.error = Some(w.trim_start_matches("the project says something that cannot be used: ").to_string());
            self.can_undo = true;
        }
        let moved = |page: Page| match page {
            Page::Function(f) => document.function(old.view.functions[f].addr).map_or(Page::Data, Page::Function),
            Page::Class(c) => {
                let c = &old.view.groups[c];
                let named = document.view.groups.iter().position(|g| g.name == c.name);
                // With another name, it still has the same methods.
                let same = || c.members.iter().find_map(|m| document.class_of(document.function(*m)?));
                named.or_else(same).map_or(Page::Data, Page::Class)
            }
            Page::Data | Page::Whole | Page::Graph => page,
        };
        let last = |page: Page, line: Option<usize>| line.map(|l| l.min(document.length(page).saturating_sub(1)));
        self.graph.refresh(&document);
        self.page = moved(self.page);
        for (page, line) in &mut self.history {
            *page = moved(*page);
            *line = last(*page, *line);
        }
        // A new comment moves the lines, but not the instructions.
        self.lines = match self.insns.first() {
            Some(first) => document.lines_of(self.page, *first),
            None => self.lines.iter().filter(|l| **l < document.length(self.page)).copied().collect(),
        };
        self.hits = if self.hits.is_empty() { Vec::new() } else { document.search(&self.wanted) };
        self.listed_for = None;
        self.document = Some(document);
    }

    fn change(&mut self, ctx: &egui::Context, (project, rename): edit::Change) {
        if self.loading.as_ref().is_some_and(|l| !l.again) {
            return self.error = Some("another program is being read: the change was not made".into());
        }
        self.edit.change(project, rename.as_ref());
        self.preview(rename);
        self.update(ctx);
    }

    /// Shows a new name before the analysis does.
    fn preview(&mut self, rename: Option<edit::Rename>) {
        self.error = None;
        self.can_undo = false;
        if let Some(r) = rename.filter(|r| r.old != r.new) {
            self.document = self.document.take().map(|d| d.renamed(&r));
            if let Some(w) = self.word.as_mut().filter(|w| w.text == r.old) {
                w.text = r.new;
            }
            self.listed_for = None;
        }
    }

    fn write(&mut self, ctx: &egui::Context, path: PathBuf) {
        let path = if is_project(&path) { path } else { path.with_extension("bgh") };
        match crate::replace(&path, self.edit.project.write().as_bytes()) {
            Ok(()) => {
                self.edit.is_saved(path);
                self.remember();
                self.error = None;
                if let Some(action) = self.after_save.take() {
                    self.proceed(ctx, action);
                }
            }
            Err(e) => {
                self.after_save = None;
                self.error = Some(e);
            }
        }
    }

    fn export(&mut self, ctx: &egui::Context, folder: PathBuf) {
        let Some(d) = &self.document else { return };
        self.exported = None;
        let settings = &self.browser.settings;
        // The window already has the C without machine code.
        let whole = settings.asm.then(|| Part { option: "", value: String::new(), for_ai: false });
        if let (Some(part), Some(program)) = (self.part.take().or(whole), self.program.clone()) {
            let command = part.command(settings);
            self.stop_export();
            self.error = None;
            let (send, answer) = mpsc::channel();
            let watch = Arc::new(Watch::default());
            let Extras { symbols, signatures } = self.extras.clone();
            let asked = Asked { program, project: Some(self.edit.project.clone()), symbols, signatures };
            let (asker, ctx, flag) = (self.asker.clone(), ctx.clone(), watch.clone());
            std::thread::spawn(move || {
                let done = (asker.export)(&asked, command, &folder, flag);
                let _ = send.send(done.map(|text| format!("{text}\nIn {}", folder.display())));
                ctx.request_repaint();
            });
            self.exporting = Some(Exporting { since: Instant::now(), watch, answer });
            return;
        }
        let mut files = if d.view.managed {
            vec![(MANAGED_SOURCE.1.to_string(), d.view.source.clone())]
        } else {
            vec![("program.c".to_string(), d.view.source.clone()), ("program.h".to_string(), d.view.header.clone())]
        };
        let name = |a: u64| d.function(a).map_or(format!("0x{a:x}"), |f| d.view.functions[f].name.clone());
        if !d.view.forms.is_empty() {
            files.push((crate::commands::FORMS.to_string(), bgh::outline::text(&d.view.forms, &name)));
        }
        if !d.view.classes.is_empty() {
            files.push((crate::commands::CLASSES.to_string(), bgh::outline::text(&d.view.classes, &name)));
        }
        self.error = crate::save(&folder, &files, true).err();
        if self.error.is_none() {
            self.exported = Some(format!("The {} was written\nIn {}", language(d), folder.display()));
        }
    }

    fn stop_export(&mut self) {
        if let Some(e) = self.exporting.take() {
            e.watch.stop.store(true, Ordering::Relaxed);
        }
    }

    fn receive_export(&mut self, ctx: &egui::Context) {
        let Some(exporting) = &self.exporting else { return };
        match exporting.answer.try_recv() {
            Err(TryRecvError::Empty) => return ctx.request_repaint_after(Duration::from_millis(200)),
            Ok(Ok(text)) => self.exported = Some(text),
            Ok(Err(e)) => self.error = Some(format!("nothing was exported: {e}")),
            Err(TryRecvError::Disconnected) => self.error = Some("the export stopped without an answer".into()),
        }
        self.can_undo = false;
        self.exporting = None;
    }

    fn browse(&mut self, purpose: Purpose) {
        let program = self.program.as_deref();
        let name = program.and_then(Path::file_name).unwrap_or_default().to_string_lossy().into_owned();
        let name = match purpose {
            Purpose::Export => match &self.part {
                Some(p) if p.value.is_empty() => format!("{name}-for-ai"),
                Some(p) => format!("{name}-{}{}", p.value.chars().map(|c| if c.is_ascii_alphanumeric() || "-_.".contains(c) { c } else { '-' }).collect::<String>(), if p.for_ai { "-for-ai" } else { "" }),
                None => format!("{name}-src"),
            },
            Purpose::Symbols | Purpose::Signatures => String::new(),
            _ => format!("{name}.bgh"),
        };
        let near = self.edit.path.as_deref().filter(|_| purpose != Purpose::Program).or(program);
        let part = self.part.as_ref();
        self.browser.kind = files::Kind { for_ai: part.is_some_and(|p| p.for_ai), alone: part.is_some_and(|p| !p.option.is_empty()) };
        self.browser.show_near(near, purpose, name);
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
        self.word = None;
        self.selection = None;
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
        if let (Some(f), Some(first)) = (d.method(self.page, line), self.insns.first()) {
            self.show_insn = d.view.functions[f].code.iter().position(|i| i.addr == *first);
        }
    }

    fn select_insn(&mut self, addr: u64) {
        let Some(d) = &self.document else { return };
        self.insns = [addr].into();
        self.lines = d.lines_of(self.page, addr);
        self.show_line = self.lines.first().copied().or(self.show_line);
    }

    /// The function that the machine code and the calls are about: that of the
    /// page, or that of the chosen line.
    fn current(&self) -> Option<usize> {
        let d = self.document.as_ref()?;
        match self.page {
            Page::Function(f) => Some(f),
            Page::Graph => self.graph.chosen(d),
            _ => self.lines.first().and_then(|&l| d.method(self.page, l)),
        }
    }

    fn apply(&mut self, ctx: &egui::Context, action: Action) {
        let leaves = matches!(action, Action::Chosen(_, Purpose::Program | Purpose::Project) | Action::CloseProject | Action::Close | Action::Again(_));
        if leaves && self.edit.unsaved() {
            self.leaving = Some(action);
        } else {
            self.proceed(ctx, action);
        }
    }

    fn proceed(&mut self, ctx: &egui::Context, action: Action) {
        let managed = self.document.as_ref().is_some_and(|d| d.view.managed);
        let action = match action {
            Action::Structures if managed => Action::Refuse(KNOWN_TYPES),
            a => a,
        };
        match action {
            Action::Browse(purpose) => {
                self.after_save = None;
                self.part = None;
                self.browse(purpose);
            }
            Action::Alone(part) => {
                self.after_save = None;
                self.part = Some(part);
                self.browse(Purpose::Export);
            }
            Action::Chosen(program, Purpose::Program) => self.open(ctx, program, None),
            Action::Chosen(project, Purpose::Project) => match self.program.clone() {
                Some(program) => self.open(ctx, program, Some(project)),
                None => self.error = Some("open the program first, then its project".into()),
            },
            Action::Chosen(path, Purpose::SaveProject) => self.write(ctx, path),
            Action::Chosen(folder, Purpose::Export) => self.export(ctx, folder),
            Action::Chosen(file, Purpose::Symbols) => self.use_extras(ctx, Extras { symbols: Some(file), ..self.extras.clone() }),
            Action::Chosen(file, Purpose::Signatures) => {
                let mut extras = self.extras.clone();
                extras.signatures.retain(|f| *f != file);
                extras.signatures.push(file);
                self.use_extras(ctx, extras);
            }
            Action::WithoutExtras => self.use_extras(ctx, Extras::default()),
            Action::Again(recent) => self.open_again(ctx, recent),
            Action::Forget => {
                self.memory.recent.clear();
                self.memory.save();
                self.forgotten = self.program.clone();
            }
            Action::CloseProject => {
                if let Some(program) = self.program.clone() {
                    self.open(ctx, program, None);
                }
            }
            Action::Close => {
                self.closing = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Action::Save => match self.edit.path.clone() {
                Some(path) => self.write(ctx, path),
                None if self.document.is_some() => self.browse(Purpose::SaveProject),
                None => {}
            },
            Action::Update => self.update(ctx),
            Action::Ask(question) => {
                if let Some(d) = &self.document {
                    self.edit.ask(question, d);
                }
            }
            Action::Refuse(why) => {
                self.can_undo = false;
                self.error = Some(why.into());
            }
            Action::Structures => self.edit.structures = Some(edit::Structures::default()),
            Action::Undo | Action::Redo => {
                if let Some(rename) = self.edit.travel(matches!(action, Action::Undo)) {
                    self.preview(rename);
                    self.update(ctx);
                }
            }
            Action::Stop => {
                self.stop();
                self.stop_export();
            }
            Action::Go(page, line) => self.go(page, line),
            Action::Graph(f) => {
                if let Some(d) = &self.document {
                    self.graph.start(d, f);
                }
                self.go(Page::Graph, None);
            }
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
            Action::Copy => {
                if let Some(text) = self.selected() {
                    ctx.copy_text(text);
                }
            }
            Action::SelectAll => {
                let count = self.document.as_ref().map_or(0, |d| d.length(self.page));
                self.selection = (count > 0).then(|| Selection::lines(Side::Source, count));
            }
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

    /// The text to copy: what is selected, or else the line of the last click.
    fn selected(&self) -> Option<String> {
        let d = self.document.as_ref()?;
        let Some(s) = self.selection.as_ref().filter(|s| !s.is_empty()) else {
            let lines: Vec<&str> = self.lines.iter().map(|&l| d.line(self.page, l)).collect();
            return (!lines.is_empty()).then(|| lines.join("\n"));
        };
        let f = self.current();
        Some(match s.side {
            Side::Source => s.text(|l| d.line(self.page, l)),
            Side::Graph => s.text(|l| d.line(Page::Function(f.unwrap_or_default()), l)),
            Side::Machine => {
                let code = f.map_or(&[][..], |f| &d.view.functions[f].code);
                s.text(|l| code.get(l).map_or("", |i| &i.text))
            }
        })
    }

    fn keys(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let typing = ctx.egui_wants_keyboard_input();
        ctx.input_mut(|i| {
            if i.consume_key(Modifiers::COMMAND, Key::O) {
                actions.push(Action::Browse(Purpose::Program));
            }
            if i.consume_key(Modifiers::COMMAND, Key::S) {
                actions.push(Action::Save);
            }
            if !typing && !self.browser.open {
                if i.events.iter().any(|e| matches!(e, egui::Event::Copy)) {
                    actions.push(Action::Copy);
                }
                if i.consume_key(Modifiers::COMMAND, Key::A) {
                    actions.push(Action::SelectAll);
                }
            }
            if i.consume_key(Modifiers::COMMAND, Key::F) {
                self.focus_search = true;
            }
            let back = i.consume_key(Modifiers::ALT, Key::ArrowLeft) || i.pointer.button_pressed(PointerButton::Extra1);
            let forward = i.consume_key(Modifiers::ALT, Key::ArrowRight) || i.pointer.button_pressed(PointerButton::Extra2);
            for (asked, action) in [(back, Action::Back), (forward, Action::Forward)] {
                if asked && self.browser.open {
                    self.browser.travel(back);
                } else if asked {
                    actions.push(action);
                }
            }
            if let Some(file) = i.raw.dropped_files.first().map(|f| f.path().to_path_buf()) {
                let end = file.extension().unwrap_or_default().to_ascii_lowercase();
                let purpose = match end.to_str() {
                    Some("bgh") => Purpose::Project,
                    Some("pdb" | "debug" | "tlb" | "olb") if self.document.is_some() => Purpose::Symbols,
                    Some("sig") if self.document.is_some() => Purpose::Signatures,
                    _ => Purpose::Program,
                };
                actions.push(Action::Chosen(file, purpose));
            }
        });
        // A field that is being filled in keeps its own keys.
        if self.document.is_none() || self.browser.open || self.edit.dialog.is_some() || self.leaving.is_some() || ctx.egui_wants_keyboard_input() {
            return;
        }
        ctx.input_mut(|i| {
            if i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z) || i.consume_key(Modifiers::COMMAND, Key::Y) {
                actions.push(Action::Redo);
            }
            if i.consume_key(Modifiers::COMMAND, Key::Z) {
                actions.push(Action::Undo);
            }
            // The place of `;` changes with the keyboard, but not what it types.
            let typed = |t: &str| i.events.iter().any(|e| matches!(e, egui::Event::Text(x) if x.eq_ignore_ascii_case(t)));
            let asked = [typed("n"), typed("y"), typed(";")];
            if let Some(d) = &self.document {
                let line = self.lines.first().copied().unwrap_or(0);
                let [rename, declare, comment] = asked;
                let wanted = wishes(d, self.page, line, self.word.as_ref(), &self.edit.project);
                actions.extend(wanted.rename.filter(|_| rename).map(Action::Ask));
                actions.extend(wanted.declare.filter(|_| declare));
                let insn = self.insns.first().filter(|_| self.insns.len() == 1).copied();
                actions.extend(insn.or(wanted.comment).filter(|_| comment).map(|a| Action::Ask(Question::Comment(a))));
            }
        });
    }

    fn draw(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let mut actions = Vec::new();
        self.receive(&ctx);
        self.receive_export(&ctx);
        self.keys(&ctx, &mut actions);
        if ctx.input(|i| i.viewport().close_requested()) && !self.closing && self.edit.unsaved() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            actions.push(Action::Close);
        }
        self.title(&ctx);
        self.measure(&ctx);
        egui::Panel::top("bar").show(ui, |ui| self.bar(ui, &mut actions));
        if self.document.is_some() {
            egui::Panel::bottom("details").resizable(true).default_size(180.0).min_size(60.0).show(ui, |ui| self.details(ui, &mut actions));
            egui::Panel::left("functions").resizable(true).default_size(240.0).min_size(120.0).show(ui, |ui| self.list(ui, &mut actions));
            egui::Panel::right("machine").resizable(true).default_size(430.0).min_size(120.0).show(ui, |ui| self.machine(ui, &mut actions));
            egui::CentralPanel::default().show(ui, |ui| self.source(ui, &mut actions));
        } else {
            egui::CentralPanel::default().show(ui, |ui| self.welcome(ui, &mut actions));
        }
        actions.extend(self.browser.ui(&ctx).map(|(file, purpose)| Action::Chosen(file, purpose)));
        self.leave(&ctx);
        let change = self.document.as_ref().and_then(|d| self.edit.ui(&ctx, d));
        if let Some(change) = change {
            self.change(&ctx, change);
        }
        if !actions.is_empty() {
            actions.into_iter().for_each(|a| self.apply(&ctx, a));
            ctx.request_repaint();
        }
    }

    /// The name of the program, with a star for unsaved changes.
    fn title(&mut self, ctx: &egui::Context) {
        let Some(program) = &self.program else { return };
        let name = program.file_name().unwrap_or_default().to_string_lossy();
        let title = format!("{}{name} - BigGameHunter", if self.edit.unsaved() { "*" } else { "" });
        if self.titled != title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.titled = title;
        }
    }

    /// Follows the size of the window, for the next time.
    fn measure(&mut self, ctx: &egui::Context) {
        let (size, maximized) = ctx.input(|i| (i.viewport().inner_rect.map(|r| r.size()), i.viewport().maximized));
        self.memory.maximized = maximized.unwrap_or(self.memory.maximized);
        if let Some(size) = size.filter(|s| !self.memory.maximized && s.x >= 1.0 && s.y >= 1.0) {
            self.memory.size = Some((size.x.round() as u32, size.y.round() as u32));
        }
    }

    /// Asks what to do with unsaved changes.
    fn leave(&mut self, ctx: &egui::Context) {
        if self.leaving.is_none() {
            return;
        }
        let (mut save, mut lose, mut stay) = (false, false, ctx.input(|i| i.key_pressed(Key::Escape)));
        egui::Modal::new(egui::Id::unique("leave")).show(ctx, |ui| {
            ui.heading("Save the changes to the project?");
            ui.label("Names, declarations and comments would be lost otherwise.");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                save = ui.button("Save").clicked();
                lose = ui.button("Do not save").clicked();
                stay |= ui.button("Cancel").clicked();
            });
        });
        if save {
            self.after_save = self.leaving.take();
            // `Save` alone would forget what comes after when it asks where.
            self.proceed(ctx, Action::Save);
        } else if lose {
            if let Some(action) = self.leaving.take() {
                self.proceed(ctx, action);
            }
        } else if stay {
            self.leaving = None;
        }
    }

    fn bar(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            ui.menu_button("File", |ui| self.file_menu(ui, actions));
            ui.menu_button("Edit", |ui| self.edit_menu(ui, actions));
            if ui.add_enabled(self.at > 0, egui::Button::new(RichText::new("←").monospace())).on_hover_text("Back (Alt+Left)").clicked() {
                actions.push(Action::Back);
            }
            if ui.add_enabled(self.at + 1 < self.history.len(), egui::Button::new(RichText::new("→").monospace())).on_hover_text("Forward (Alt+Right)").clicked() {
                actions.push(Action::Forward);
            }
            if self.document.is_some() {
                let field = ui.add(egui::TextEdit::singleline(&mut self.wanted).hint_text("Search names, strings and source").desired_width(260.0));
                if std::mem::take(&mut self.focus_search) {
                    field.request_focus();
                }
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if ui.button("Search").clicked() || enter {
                    actions.push(Action::Search);
                }
            }
            if let Some(project) = &self.edit.path {
                let star = if self.edit.unsaved() { "*" } else { "" };
                ui.label(format!("Project: {}{star}", project.file_name().unwrap_or_default().to_string_lossy())).on_hover_text(project.display().to_string());
            } else if self.edit.unsaved() {
                ui.label("New project*").on_hover_text("Ctrl+S saves the changes");
            }
            self.progress(ui, actions);
            if let Some(e) = self.error.clone() {
                if ui.small_button("Hide").clicked() {
                    self.error = None;
                }
                if self.can_undo && ui.small_button("Undo the change").clicked() {
                    actions.push(Action::Undo);
                }
                ui.add(egui::Label::new(RichText::new(&e).color(ui.visuals().error_fg_color)).truncate()).on_hover_text(e);
            }
        });
    }

    fn file_menu(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let open = self.document.is_some();
        let project = self.edit.path.is_some() || self.edit.unsaved();
        let mut entry = |on: bool, text: &str, keys: &str, action: Action| {
            if ui.add_enabled(on, egui::Button::new(text).shortcut_text(keys)).clicked() {
                actions.push(action);
            }
        };
        entry(true, "Open a program…", "Ctrl+O", Action::Browse(Purpose::Program));
        entry(open, "Open a project…", "", Action::Browse(Purpose::Project));
        entry(open, "Save the project", "Ctrl+S", Action::Save);
        entry(open, "Save the project as…", "", Action::Browse(Purpose::SaveProject));
        entry(project, "Close the project", "", Action::CloseProject);
        let export = format!("Export the {}…", self.document.as_ref().map_or("C", language));
        entry(open && !self.stale, &export, "", Action::Browse(Purpose::Export));
        entry(open, "Open symbols…", "", Action::Browse(Purpose::Symbols));
        entry(self.document.as_ref().is_some_and(|d| !d.view.managed), "Add signatures of a library…", "", Action::Browse(Purpose::Signatures));
        entry(self.extras != Extras::default(), "Remove the symbols and signatures", "", Action::WithoutExtras);
        entry(open && !self.stale, "Export for an AI…", "", Action::Alone(Part { option: "", value: String::new(), for_ai: true }));
        ui.add_enabled_ui(!self.memory.recent.is_empty(), |ui| {
            ui.menu_button("Last programs", |ui| {
                self.last(ui, actions);
                ui.separator();
                if ui.button("Forget them").on_hover_text("The list is only on this computer").clicked() {
                    actions.push(Action::Forget);
                }
            })
        });
    }

    /// The last programs, by name.
    fn last(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        for r in &self.memory.recent {
            let name = |f: &Path| f.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let project = r.project.as_ref().map_or(String::new(), |p| format!("  ({})", name(p)));
            let button = ui.button(shortened(&format!("{}{project}", name(&r.program))));
            if button.on_hover_text(r.program.display().to_string()).clicked() {
                actions.push(Action::Again(r.clone()));
            }
        }
    }

    fn edit_menu(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let mut entry = |on: bool, text: &str, keys: &str, action: Action| {
            if ui.add_enabled(on, egui::Button::new(text).shortcut_text(keys)).clicked() {
                actions.push(action);
            }
        };
        entry(self.edit.can_undo(), "Undo", "Ctrl+Z", Action::Undo);
        entry(self.edit.can_redo(), "Redo", "Ctrl+Y", Action::Redo);
        let selected = self.selection.as_ref().is_some_and(|s| !s.is_empty());
        entry(selected || !self.lines.is_empty(), "Copy", "Ctrl+C", Action::Copy);
        entry(self.document.is_some(), "Select all the text", "Ctrl+A", Action::SelectAll);
        entry(self.document.as_ref().is_some_and(|d| !d.view.managed), "Structures…", "", Action::Structures);
        ui.weak("Right click on a name, an instruction\nor a function to change it.");
    }

    fn progress(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        if self.stale && self.loading.is_none() && ui.button(format!("Update the {}", self.document.as_ref().map_or("C", language))).on_hover_text("The last changes are not in it yet").clicked() {
            actions.push(Action::Update);
        }
        if let Some(e) = &self.exporting {
            ui.spinner();
            ui.label(format!("Exporting, {} s", e.since.elapsed().as_secs()));
            if self.loading.is_none() && ui.button("Stop").clicked() {
                actions.push(Action::Stop);
            }
        } else if let Some(text) = self.exported.as_ref().filter(|_| self.loading.is_none()) {
            ui.add(egui::Label::new(RichText::new(text.lines().next().unwrap_or_default()).weak()).truncate()).on_hover_text(text);
        }
        if let Some(l) = &self.loading {
            ui.spinner();
            let name = l.asked.program.file_name().unwrap_or_default().to_string_lossy();
            let what = if l.again { "Updating" } else { "Reading" };
            let percent = l.watch.percent.load(Ordering::Relaxed);
            let done = if percent > 0 { format!("{percent} %, ") } else { String::new() };
            ui.label(format!("{what} {name}, {done}{} s", l.since.elapsed().as_secs()));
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
                actions.push(Action::Browse(Purpose::Program));
            }
            if self.loading.is_none() && !self.memory.recent.is_empty() {
                ui.add_space(16.0);
                ui.weak("Last programs");
                self.last(ui, actions);
            }
        });
    }

    fn list(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let Some(d) = &self.document else { return };
        let mut all = false;
        ui.add_space(4.0);
        ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("Filter functions").desired_width(f32::INFINITY));
        ui.checkbox(&mut self.show_all, "Also those of libraries");
        let group = self.feature.as_ref().and_then(|id| d.view.features.iter().find(|g| g.id == *id));
        if let Some(g) = group {
            ui.horizontal(|ui| {
                all = ui.small_button("All").on_hover_text("Shows all the functions again").clicked();
                ui.add(egui::Label::new(format!("Only: {}", g.title)).truncate());
            });
        }
        let asked = (self.filter.to_lowercase(), self.show_all, group.map(|g| g.id.clone()));
        if self.listed_for.as_ref() != Some(&asked) {
            let functions = d.view.functions.iter().enumerate();
            let members: Option<BTreeSet<u64>> = group.map(|g| g.members.iter().map(|m| m.addr).collect());
            let grouped = |addr: u64| members.as_ref().is_none_or(|m| m.contains(&addr));
            let of_class = |f: usize| d.class_of(f).is_some_and(|c| d.view.groups[c].name.to_lowercase().contains(&asked.0));
            let kept = functions.filter(|(i, f)| (f.own || asked.1) && grouped(f.addr) && (of_class(*i) || f.name.to_lowercase().contains(&asked.0) || format!("0x{:x}", f.addr).contains(&asked.0)));
            self.listed = kept.map(|(i, _)| i).collect();
            // What was looked for must be seen.
            if !asked.0.is_empty() {
                let found = self.listed.iter().filter_map(|f| d.class_of(*f));
                self.open = found.map(|c| d.view.groups[c].name.clone()).collect();
            }
            self.rows = listed_rows(d, &self.listed, &asked, &self.open);
            self.listed_for = Some(asked);
        }
        ui.label(RichText::new(format!("{} functions", self.listed.len())).weak());
        if ui.selectable_label(self.page == Page::Data, d.everything()).clicked() {
            actions.push(Action::Go(Page::Data, None));
        }
        if !d.view.managed && ui.selectable_label(self.page == Page::Whole, d.name(Page::Whole)).clicked() {
            actions.push(Action::Go(Page::Whole, None));
        }
        if ui.selectable_label(self.page == Page::Graph, d.name(Page::Graph)).clicked() {
            // It stays as the user left it.
            let first = || (0..d.view.functions.len()).find(|f| d.view.functions[*f].own && d.calls_something(*f));
            let start = if let Page::Function(f) = d.start() { Some(f) } else { first() };
            actions.push(match start.filter(|_| self.graph.is_empty()) {
                Some(f) => Action::Graph(f),
                None => Action::Go(Page::Graph, None),
            });
        }
        ui.separator();
        ui.spacing_mut().item_spacing.y = 0.0;
        let height = ui.text_style_height(&TextStyle::Monospace) + 4.0;
        let mut area = egui::ScrollArea::vertical().id_salt("list").auto_shrink(false);
        if std::mem::take(&mut self.show_name) {
            // The class of the function opens when it hides it.
            let class = if let Page::Function(f) = self.page { d.class_of(f).filter(|_| self.listed.binary_search(&f).is_ok()) } else { None };
            if class.is_some_and(|c| self.open.insert(d.view.groups[c].name.clone())) {
                if let Some(asked) = &self.listed_for {
                    self.rows = listed_rows(d, &self.listed, asked, &self.open);
                }
            }
            let row = self.rows.iter().position(|r| r.page() == self.page);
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
        let mut turned = None;
        let out = area.show_rows(ui, height, self.rows.len(), |ui, rows| {
            for r in &self.rows[rows] {
                match *r {
                    Row::Class(c, count) => {
                        let open = self.open.contains(&d.view.groups[c].name);
                        if class_row(ui, height, d, (c, count), (open, self.page == Page::Class(c)), actions) {
                            turned = Some(c);
                        }
                    }
                    Row::Function(f, inside) => function_row(ui, height, d, (f, inside), (self.page == Page::Function(f), &self.edit.project), actions),
                }
            }
        });
        ui.data_mut(|m| m.insert_temp(seen, out.state.clamped_offset().y));
        if let (Some(c), Some(asked)) = (turned, &self.listed_for) {
            let name = &d.view.groups[c].name;
            if !self.open.remove(name) {
                self.open.insert(name.clone());
            }
            self.rows = listed_rows(d, &self.listed, asked, &self.open);
        }
        if all {
            self.feature = None;
        }
    }

    fn source(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let Some(d) = &self.document else { return };
        if self.page == Page::Graph {
            return self.graph.ui(ui, d, actions);
        }
        let count = d.length(self.page);
        ui.horizontal(|ui| {
            ui.strong(d.name(self.page));
            if count > 0 && ui.small_button("Copy").clicked() {
                let text: Vec<&str> = (0..count).map(|l| d.line(self.page, l)).collect();
                ui.ctx().copy_text(text.join("\n"));
            }
            if let Page::Function(f) = self.page {
                if d.calls_something(f) && ui.small_button("Graph of its calls").clicked() {
                    actions.push(Action::Graph(f));
                }
            }
        });
        ui.separator();
        if count == 0 {
            ui.label(if d.view.managed {
                "The compiler added this method by itself, so it is not in the source. Its code is on the right."
            } else {
                "This function belongs to a library or to the compiler, so no C is made for it. Its machine code is on the right."
            });
            return;
        }
        let digits = count.to_string().len();
        let (page, lines) = (self.page, &self.lines);
        let selection = &mut self.selection;
        let (word, opened, project) = (&mut self.word, &mut self.menu, &self.edit.project);
        rows(ui, ("c", page_id(page)), count, self.show_line.take(), |ui, line| {
            let text = shortened(d.line(page, line));
            let parts = code::parts_of(&text, d.view.managed, &|w| d.target(page, line, w).is_some());
            let marked = word.as_ref().filter(|w| !w.member).map(|w| w.text.as_str());
            let (answer, under) = row(ui, &format!("{:>digits$}", line + 1), &parts, lines.contains(&line), marked, Some(Picker { selection, side: Side::Source, line }));
            let name = under.and_then(|c| code::name_at(&parts, c));
            if answer.secondary_clicked() {
                *word = name.clone();
                *opened = Some((line, name.clone()));
                actions.push(Action::Line(line));
            }
            answer.context_menu(|ui| {
                if let Some((line, word)) = opened.as_ref() {
                    let title = word.as_ref().map_or("", |w| &w.text);
                    menu(ui, wishes(d, page, *line, word.as_ref(), project), d.view.managed, title, actions);
                }
            });
            if answer.clicked() {
                let target = name.as_ref().filter(|w| !w.member || d.view.managed).and_then(|w| d.target(page, line, &w.text));
                // The name of the function in its own first line leads nowhere.
                actions.push(match target {
                    Some(f) if page != Page::Function(f) => Action::Go(Page::Function(f), None),
                    _ => Action::Line(line),
                });
                *word = name;
            }
        });
    }

    fn machine(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let Some(d) = &self.document else { return };
        if self.page == Page::Graph {
            return beside_the_graph(ui, d, self.graph.chosen(d), &mut self.selection, actions);
        }
        let Some(f) = self.current() else {
            ui.label("Machine code appears here for functions. Choose a line of one.");
            return;
        };
        let function = &d.view.functions[f];
        ui.horizontal(|ui| {
            ui.strong(if d.view.managed { "Intermediate code" } else { "Machine code" });
            ui.label(RichText::new(format!("0x{:x}, found by: {}", function.addr, function.found)).weak());
        });
        ui.separator();
        let (insns, selection) = (&self.insns, &mut self.selection);
        rows(ui, ("machine", f), function.code.len(), self.show_insn.take(), |ui, i| {
            let insn = &function.code[i];
            let text = shortened(&insn.text);
            let parts = code::insn_parts(&text);
            let (answer, under) = row(ui, &format!("{:x}", insn.addr), &parts, insns.contains(&insn.addr), None, Some(Picker { selection, side: Side::Machine, line: i }));
            answer.context_menu(|ui| {
                if ui.add(egui::Button::new("Comment…").shortcut_text(";")).clicked() {
                    actions.push(Action::Ask(Question::Comment(insn.addr)));
                }
            });
            if answer.clicked() {
                let target = under.and_then(|c| code::word_at(&parts, c)).and(insn.target).and_then(|t| d.function(t));
                actions.push(target.map_or(Action::Insn(insn.addr), |f| Action::Go(Page::Function(f), None)));
            }
        });
    }

    fn details(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let Some(d) = &self.document else { return };
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.tab, Tab::Calls, "Calls");
            ui.selectable_value(&mut self.tab, Tab::Features, format!("Features ({})", d.view.features.len()));
            ui.selectable_value(&mut self.tab, Tab::Triggers, format!("Menus and exports ({})", d.view.triggers.len()));
            if !d.view.forms.is_empty() {
                ui.selectable_value(&mut self.tab, Tab::Forms, "Forms");
            }
            if !d.view.classes.is_empty() {
                ui.selectable_value(&mut self.tab, Tab::Classes, format!("Classes ({})", d.view.classes.len() - 1));
            }
            ui.selectable_value(&mut self.tab, Tab::Behaviours, format!("Behaviours ({})", d.view.behaviours.len()));
            ui.selectable_value(&mut self.tab, Tab::Search, "Search results");
            let title = if d.warnings.is_empty() { "Program".to_string() } else { format!("Program ({} warnings)", d.warnings.len()) };
            ui.selectable_value(&mut self.tab, Tab::Messages, title);
        });
        ui.separator();
        match self.tab {
            Tab::Calls => calls(ui, d, self.current(), actions),
            Tab::Features => features(ui, d, &mut self.feature, actions),
            Tab::Triggers if d.view.triggers.is_empty() => {
                ui.label("No menu, button or exported function was found in this program.");
            }
            Tab::Triggers => findings(ui, d, &d.view.triggers, true, actions),
            Tab::Forms => pages(ui, d, &d.view.forms, &mut self.form, actions),
            Tab::Classes => pages(ui, d, &d.view.classes, &mut self.class, actions),
            Tab::Behaviours if d.view.behaviours.is_empty() => {
                ui.label("No behaviour of the list was found. That does not mean that the program is safe.");
            }
            Tab::Behaviours => {
                ui.weak("Honest programs do these things too: this is a list of places to read, not a verdict. Hover over a group to know more.");
                findings(ui, d, &d.view.behaviours, false, actions);
            }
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
        self.remember();
        self.memory.save();
        if let Some(l) = self.loading.take() {
            l.watch.stop.store(true, Ordering::Relaxed);
            let _ = l.answer.recv_timeout(Duration::from_secs(2));
        }
        if let Some(e) = self.exporting.take() {
            e.watch.stop.store(true, Ordering::Relaxed);
            let _ = e.answer.recv_timeout(Duration::from_secs(2));
        }
    }
}

/// Adds a button as wide as the list, with its text on the left.
fn left(ui: &mut Ui, height: f32, button: egui::Button) -> egui::Response {
    let layout = egui::Layout::left_to_right(egui::Align::Center).with_main_justify(true).with_main_align(egui::Align::Min);
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), height), layout, |ui| ui.add(button)).inner
}

/// What can be changed at a place.
#[derive(Default)]
struct Wishes {
    rename: Option<Question>,
    declare: Option<Action>,
    comment: Option<u64>,
    /// The function whose group can be chosen.
    feature: Option<u64>,
    /// The function that can be exported alone.
    alone: Option<u64>,
}

const KNOWN_TYPES: &str = "the types of a .NET program are known, and cannot be changed";

/// The language of the source that the window shows.
fn language(d: &Document) -> &'static str {
    if d.view.managed { MANAGED_SOURCE.0 } else { "C" }
}

fn wishes(d: &Document, page: Page, line: usize, word: Option<&Word>, project: &Project) -> Wishes {
    let title = d.name(page);
    let (page, line) = d.home(page, line);
    if d.view.managed {
        return managed_wishes(d, page, line, word, project);
    }
    let own = match page {
        Page::Function(f) => Some(Target::Function(d.view.functions[f].addr)),
        _ => None,
    };
    // Without a name, it is about the function itself.
    let target = match word {
        Some(w) => edit::target(d, page, line, w),
        None => own.clone(),
    };
    let name = word.map_or_else(|| title.to_string(), |w| w.text.clone());
    let parameter = matches!((&target, page), (Some(Target::Local(_, n)), Page::Function(f)) if d.is_parameter(f, n));
    let declare = match &target {
        Some(Target::Local(..)) if parameter => own.map(|t| Action::Ask(Question::Declare(t))),
        Some(Target::Local(..)) => Some(Action::Refuse("the type of a local variable cannot be changed yet, only those of parameters")),
        Some(t) => Some(Action::Ask(Question::Declare(t.clone()))),
        None => None,
    };
    let comment = match &target {
        Some(Target::Variable(a)) if page == Page::Data => Some(*a),
        _ => d.commented(page, line, |a| project.comments.contains_key(&a)),
    };
    let feature = match (&target, page) {
        (Some(Target::Function(a)), _) => Some(*a),
        (_, Page::Function(f)) => Some(d.view.functions[f].addr),
        _ => None,
    };
    let alone = feature.filter(|a| d.function(*a).is_some_and(|f| d.view.functions[f].own));
    Wishes { feature, alone, rename: target.map(|t| Question::Rename(t, name)), declare, comment }
}

/// The same for a .NET program, where the types are known.
fn managed_wishes(d: &Document, page: Page, line: usize, word: Option<&Word>, project: &Project) -> Wishes {
    let own = if let Page::Function(f) = page { d.whole_item(f) } else { None };
    let (target, name) = match word {
        Some(w) => (edit::target(d, page, line, w), w.text.clone()),
        None => (own.map(edit::item), own.map(|i| i.name.clone()).unwrap_or_default()),
    };
    let named = if let Some(Target::Function(a)) = target { d.function(a) } else { None };
    let feature = named.or_else(|| d.method(page, line)).map(|f| d.view.functions[f].addr);
    Wishes {
        rename: target.map(|t| Question::Rename(t, name)),
        declare: Some(Action::Refuse(KNOWN_TYPES)),
        comment: d.commented(page, line, |a| project.comments.contains_key(&a)),
        feature,
        alone: feature.filter(|a| d.function(*a).is_some_and(|f| d.view.functions[f].own)),
    }
}

fn menu(ui: &mut Ui, wishes: Wishes, managed: bool, name: &str, actions: &mut Vec<Action>) {
    let rename = if name.is_empty() { "Rename the function…".to_string() } else { format!("Rename {name}…") };
    let entries = [
        (rename, "N", wishes.rename.map(Action::Ask)),
        ("Change the declaration…".to_string(), "Y", wishes.declare.filter(|a| !matches!(a, Action::Refuse(_)))),
        ("Comment…".to_string(), ";", wishes.comment.map(|a| Action::Ask(Question::Comment(a)))),
        ("Feature…".to_string(), "", wishes.feature.map(|a| Action::Ask(Question::Feature(a)))),
        ("Export with what it needs…".to_string(), "", wishes.alone.map(|a| Action::Alone(Part { option: "--function", value: format!("0x{a:x}"), for_ai: false }))),
        ("Structures…".to_string(), "", Some(Action::Structures).filter(|_| !managed)),
    ];
    for (text, keys, action) in entries {
        if ui.add_enabled(action.is_some(), egui::Button::new(text).shortcut_text(keys)).clicked() {
            actions.extend(action);
        }
    }
}

/// Largest project that is read.
const LARGEST_PROJECT: u64 = 64 << 20;

fn read_project(path: &Path) -> Result<Project, String> {
    let failed = |e: String| format!("{}: {e}", path.display());
    if std::fs::metadata(path).map_err(|e| failed(e.to_string()))?.len() > LARGEST_PROJECT {
        return Err(failed("this file is too large for a project".into()));
    }
    let text = std::fs::read(path).map_err(|e| failed(e.to_string()))?;
    let text = String::from_utf8(text).map_err(|_| failed("the project is not a text file in UTF-8".into()))?;
    Project::parse(&text).map_err(failed)
}

fn is_project(file: &Path) -> bool {
    file.extension().is_some_and(|e| e.eq_ignore_ascii_case("bgh"))
}

fn page_id(page: Page) -> (&'static str, usize) {
    match page {
        Page::Function(f) => ("function", f),
        Page::Class(c) => ("class", c),
        Page::Data => ("data", 0),
        Page::Whole => ("whole", 0),
        Page::Graph => ("graph", 0),
    }
}

fn shortened(line: &str) -> String {
    match line.char_indices().nth(WIDEST) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line.to_string(),
    }
}

/// Draws the visible rows of a long list, and brings one into view if asked.
fn rows(ui: &mut Ui, id: impl std::hash::Hash + std::fmt::Debug, count: usize, show: Option<usize>, mut draw: impl FnMut(&mut Ui, usize)) {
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

/// Draws one line with its number or address, and returns the character under
/// the pointer, if there is one.
fn row(ui: &mut Ui, label: &str, parts: &[(Kind, &str)], selected: bool, marked: Option<&str>, picker: Option<Picker>) -> (egui::Response, Option<usize>) {
    let font = TextStyle::Monospace.resolve(ui.style());
    let height = ui.text_style_height(&TextStyle::Monospace) + 2.0;
    let weak = ui.visuals().weak_text_color();
    let label = ui.painter().layout_no_wrap(label.to_string(), font.clone(), weak);
    let text = ui.painter().layout_job(code::job(parts, &font, ui.visuals(), marked));
    let margin = label.size().x + 14.0;
    let width = (margin + text.size().x + 8.0).max(ui.available_width());
    let sense = if picker.is_some() { Sense::click_and_drag() } else { Sense::click() };
    let (rect, answer) = ui.allocate_exact_size(egui::vec2(width, height), sense);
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
    if let Some(mut picker) = picker {
        picker.row(ui, &answer, start, &text);
    }
    ui.painter().galley(rect.min + egui::vec2(4.0, 1.0), label, weak);
    let plain = ui.visuals().text_color();
    ui.painter().galley(start, text.clone(), plain);
    let character = answer.interact_pointer_pos().and_then(under);
    (answer, character)
}

/// The source of the function whose box is chosen.
fn beside_the_graph(ui: &mut Ui, d: &Document, chosen: Option<usize>, selection: &mut Option<Selection>, actions: &mut Vec<Action>) {
    let Some(f) = chosen else {
        ui.label("Choose a box to see its source here.");
        return;
    };
    let page = Page::Function(f);
    ui.horizontal(|ui| {
        ui.strong(d.name(page));
        if ui.small_button("Open").clicked() {
            actions.push(Action::Go(page, None));
        }
    });
    ui.separator();
    if d.length(page) == 0 {
        ui.label("This function has no source here: it belongs to a library or to the compiler.");
        return;
    }
    let digits = d.length(page).to_string().len();
    rows(ui, ("beside", f), d.length(page), None, |ui, line| {
        let text = shortened(d.line(page, line));
        let parts = code::parts_of(&text, d.view.managed, &|w| d.target(page, line, w).is_some());
        let (answer, _) = row(ui, &format!("{:>digits$}", line + 1), &parts, false, None, Some(Picker { selection, side: Side::Graph, line }));
        if answer.clicked() {
            actions.push(Action::Go(page, Some(line)));
        }
    });
}

fn calls(ui: &mut Ui, d: &Document, function: Option<usize>, actions: &mut Vec<Action>) {
    let Some(f) = function else {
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

/// Two ways to export a part of the program.
const EXPORTS: [(&str, bool); 2] = [("Export alone…", false), ("Export alone for an AI…", true)];

/// Groups on one side, functions of the chosen one and why on the other.
fn features(ui: &mut Ui, d: &Document, chosen: &mut Option<String>, actions: &mut Vec<Action>) {
    if d.view.features.is_empty() {
        ui.label("No known feature was found in this program.");
        return;
    }
    ui.columns(2, |sides| {
        let [left, right] = sides else { return };
        egui::ScrollArea::vertical().id_salt("groups").auto_shrink(false).show(left, |ui| {
            for g in &d.view.features {
                let on = chosen.as_ref() == Some(&g.id);
                let answer = ui.selectable_label(on, format!("{} ({})", g.title, g.members.len()));
                answer.context_menu(|ui| {
                    if ui.button("Rename the group…").clicked() {
                        actions.push(Action::Ask(Question::Group(g.id.clone())));
                    }
                    for (text, for_ai) in EXPORTS {
                        if ui.button(text).clicked() {
                            actions.push(Action::Alone(Part { option: "--feature", value: g.id.clone(), for_ai }));
                        }
                    }
                });
                if answer.clicked() {
                    *chosen = if on { None } else { Some(g.id.clone()) };
                }
            }
        });
        let Some(g) = chosen.as_ref().and_then(|id| d.view.features.iter().find(|g| g.id == *id)) else {
            right.label("Choose a feature to see its functions, and why they are there.");
            return;
        };
        let height = right.text_style_height(&TextStyle::Monospace) + 4.0;
        egui::ScrollArea::vertical().id_salt("members").auto_shrink(false).show_rows(right, height, g.members.len(), |ui, rows| {
            for m in &g.members[rows] {
                ui.horizontal(|ui| {
                    let function = d.function(m.addr);
                    let name = function.map_or("", |f| &d.view.functions[f].name);
                    if ui.link(RichText::new(name).monospace()).clicked() {
                        actions.extend(function.map(|f| Action::Go(Page::Function(f), None)));
                    }
                    let why = RichText::new(m.evidence.join(", ")).weak();
                    ui.add(egui::Label::new(why).truncate()).on_hover_text(m.evidence.join("\n"));
                });
            }
        });
    });
}

/// The windows of the program, or its classes, on one side, and the chosen one
/// on the other.
fn pages(ui: &mut Ui, d: &Document, all: &[(String, Vec<Line>)], chosen: &mut usize, actions: &mut Vec<Action>) {
    let Some((_, lines)) = all.get(*chosen).or(all.first()) else {
        ui.label("This program says nothing about this.");
        return;
    };
    egui::Panel::left("forms").show(ui, |ui| {
        let height = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical().id_salt("titles").auto_shrink(false).show_rows(ui, height, all.len(), |ui, rows| {
            for (i, (title, _)) in all.iter().enumerate().skip(rows.start).take(rows.len()) {
                ui.selectable_value(chosen, i, shortened(title));
            }
        });
    });
    ui.spacing_mut().item_spacing.y = 0.0;
    let height = ui.text_style_height(&TextStyle::Monospace) + 4.0;
    egui::ScrollArea::both().id_salt(("form", *chosen)).auto_shrink(false).show_rows(ui, height, lines.len(), |ui, rows| {
        for l in &lines[rows] {
            ui.horizontal(|ui| {
                ui.monospace(shortened(&l.text));
                if let Some(f) = l.function.and_then(|a| d.function(a)) {
                    if ui.link(RichText::new(&d.view.functions[f].name).monospace()).clicked() {
                        actions.push(Action::Go(Page::Function(f), None));
                    }
                }
            });
        }
    });
}

/// Things found in the program, by group, and their code. Triggers can be
/// exported alone.
fn findings(ui: &mut Ui, d: &Document, all: &[Finding], export: bool, actions: &mut Vec<Action>) {
    let height = ui.text_style_height(&TextStyle::Body) + 4.0;
    egui::ScrollArea::vertical().id_salt(("findings", export)).auto_shrink(false).show_rows(ui, height, all.len(), |ui, rows| {
        for (i, t) in all.iter().enumerate().take(rows.end).skip(rows.start) {
            ui.horizontal(|ui| {
                // The name of a group is only shown once.
                let first = i == rows.start || all[i - 1].group != t.group;
                let group = RichText::new(if first { t.group.as_str() } else { "" }).weak();
                let label = ui.add_sized([180.0, height], egui::Label::new(group).truncate());
                if !t.note.is_empty() {
                    label.on_hover_text(format!("{}\n{}", t.group, t.note));
                }
                let known = t.places.iter().filter_map(|p| Some((d.function(p.0)?, p.1)));
                let places: Vec<(usize, u64)> = known.collect();
                let title = if t.title.is_empty() { t.id.as_str() } else { t.title.as_str() };
                let answer = ui.add_enabled(!places.is_empty(), egui::Button::new(shortened(title)).frame(false));
                if export {
                    answer.context_menu(|ui| {
                        for (text, for_ai) in EXPORTS {
                            if ui.button(text).clicked() {
                                actions.push(Action::Alone(Part { option: "--trigger", value: t.id.clone(), for_ai }));
                            }
                        }
                    });
                }
                if let Some((f, at)) = places.first().filter(|_| answer.clicked()) {
                    actions.push(Action::GoTo(*f, *at));
                }
                for (f, at) in &places {
                    if ui.link(RichText::new(&d.view.functions[*f].name).monospace()).on_hover_text(format!("0x{at:x}")).clicked() {
                        actions.push(Action::GoTo(*f, *at));
                    }
                }
                if places.is_empty() {
                    ui.weak("no code was found for it");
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
        if row(ui, &label, &code::parts_of(&text, d.view.managed, &functions), false, None, None).0.clicked() {
            actions.push(Action::Go(hit.page, hit.line));
        }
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
