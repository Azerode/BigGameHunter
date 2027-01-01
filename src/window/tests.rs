//! The window without a screen: it is drawn in memory, and clicks are simulated.

use super::*;
use bgh::features::{Feature, Member};
use crate::view::{Finding, ShownCall, ShownData, ShownFunction, ShownGroup, ShownInsn};
use bgh::outline::Line;
use egui::epaint::Shape;
use egui::{pos2, vec2, Event, Pos2, RawInput, Rect};

fn function(addr: u64, name: &str, own: bool, lines: (usize, usize), code: &[(u64, &str, Option<u64>)]) -> ShownFunction {
    let code = code.iter().map(|(a, t, target)| ShownInsn { addr: *a, text: t.to_string(), target: *target }).collect();
    ShownFunction { addr, name: name.into(), found: "symbol".into(), own, lines, code }
}

fn example() -> View {
    let source = "int counter;\n\n// 0x10\nint main(void)\n{\n    helper(7);\n    puts(\"hello there\");\n}\n\nvoid helper(int a)\n{\n    counter = a;\n}\n";
    let functions = vec![
        function(0x10, "main", true, (2, 6), &[(0x10, "mov edi, 7", None), (0x15, "call 0x20  ; helper", Some(0x20)), (0x1a, "call 0x30  ; puts", Some(0x30))]),
        function(0x20, "helper", true, (9, 4), &[(0x20, "mov [0x90], edi", None), (0x26, "ret", None)]),
        function(0x30, "puts", false, (0, 0), &[(0x30, "jmp [0x80]", None)]),
    ];
    let call = |from, site, name: &str, to| ShownCall { from, site, name: name.into(), to: Some(to) };
    let member = |addr, why: &str| Member { addr, evidence: vec![why.into()], deduced: false };
    let group = |id: &str, members| Feature { id: id.into(), title: id.to_uppercase(), members };
    View {
        managed: false,
        items: Vec::new(),
        locals: Vec::new(),
        features: vec![group("text", vec![member(0x10, "calls puts at 0x1a")]), group("count", vec![member(0x20, "uses counter")])],
        triggers: vec![
            Finding { id: "menu-1-2".into(), group: "menu 1".into(), title: "File > Count".into(), places: vec![(0x20, 0x26)], ..Finding::default() },
            Finding { id: "menu-1-3".into(), group: "menu 1".into(), title: "File > Lost".into(), places: Vec::new(), ..Finding::default() },
        ],
        behaviours: vec![Finding { group: "Watches the counter".into(), title: "calls peek".into(), note: "Clocks do it too.".into(), places: vec![(0x20, 0x26)], ..Finding::default() }],
        forms: vec![
            ("Counter".into(), vec![Line { text: "Project Counter".into(), function: None }]),
            ("Main".into(), vec![Line { text: "Button Count".into(), function: None }, Line { text: "    on Click:".into(), function: Some(0x20) }]),
        ],
        classes: vec![
            ("Hierarchy".into(), vec![Line { text: "    Shape".into(), function: None }]),
            ("Shape".into(), vec![Line { text: "class Shape".into(), function: None }, Line { text: "    Creates it:".into(), function: Some(0x20) }]),
        ],
        groups: Vec::new(),
        program: (1, 2),
        summary: "Format  a test".into(),
        functions,
        source: source.into(),
        header: "struct item;\n".into(),
        links: vec![(3, vec![0x10]), (5, vec![0x10, 0x15]), (6, vec![0x1a]), (9, vec![0x20]), (11, vec![0x20])],
        strings: vec![ShownData { addr: 0x70, text: "\"hello there\"".into(), users: vec![0x10] }],
        variables: vec![ShownData { addr: 0x90, text: "counter".into(), users: vec![0x20] }],
        calls: vec![call(0x10, 0x15, "helper", 0x20), call(0x10, 0x1a, "puts", 0x30)],
    }
}

/// Writes what it was asked for instead of a program.
fn asker(open: impl Fn(&Asked, Arc<Watch>) -> Opened + Send + Sync + 'static) -> Asker {
    let export = |_: &Asked, command: Vec<String>, folder: &Path, _: Arc<Watch>| {
        crate::save(folder, &[("feature.c".to_string(), command.join(" "))], true)?;
        Ok("1 functions written.".to_string())
    };
    Asker { open: Box::new(open), export: Box::new(export) }
}

struct Screen {
    ctx: egui::Context,
    app: App,
    texts: Vec<(String, Rect)>,
}

fn texts(shape: &Shape, clip: Rect, out: &mut Vec<(String, Rect)>) {
    match shape {
        Shape::Text(t) if clip.intersects(t.visual_bounding_rect()) => out.push((t.galley.text().to_string(), t.visual_bounding_rect())),
        Shape::Vec(all) => all.iter().for_each(|s| texts(s, clip, out)),
        _ => {}
    }
}

impl Screen {
    fn new(open: impl Fn(&Asked, Arc<Watch>) -> Opened + Send + Sync + 'static) -> Screen {
        let mut screen = Screen { ctx: egui::Context::default(), app: App::new(Arc::new(asker(open))), texts: Vec::new() };
        screen.frame(Vec::new());
        screen
    }

    fn opened() -> Screen {
        let mut screen = Screen::new(|_, _| Ok((example(), Vec::new())));
        screen.open("/x/program.exe");
        screen.wait();
        screen
    }

    fn frame(&mut self, events: Vec<Event>) {
        let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0))), events, ..RawInput::default() };
        let app = &mut self.app;
        let mut out = self.ctx.run_ui(input, |ui| app.draw(ui));
        // Nothing draws the letters, and the toolkit wants to hear it.
        out.textures_delta.clear();
        self.texts.clear();
        for s in &out.shapes {
            texts(&s.shape, s.clip_rect, &mut self.texts);
        }
    }

    fn open(&mut self, file: &str) {
        self.app.open(&self.ctx.clone(), file.into(), None);
    }

    fn wait(&mut self) {
        for _ in 0..500 {
            self.frame(Vec::new());
            if self.app.loading.is_none() {
                // One more to draw what arrived, one to settle.
                self.frame(Vec::new());
                return self.frame(Vec::new());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the program was not read");
    }

    fn sees(&self, text: &str) -> bool {
        self.texts.iter().any(|t| t.0.contains(text))
    }

    fn click(&mut self, text: &str, part: &str) {
        let pos = self.find(text, part);
        self.press(pos, PointerButton::Primary);
    }

    /// Place of a part of the first text that contains another one.
    fn find(&self, text: &str, part: &str) -> Pos2 {
        let exact = self.texts.iter().find(|t| t.0 == text);
        let (whole, rect) = exact.or_else(|| self.texts.iter().find(|t| t.0.contains(text))).unwrap_or_else(|| panic!("no {text:?} in {:?}", self.texts)).clone();
        // The place of a text does not count the spaces before it.
        let whole = whole.trim_start();
        let before = whole[..whole.find(text).unwrap() + text.find(part).unwrap()].chars().count();
        let at = (before as f32 + part.chars().count() as f32 / 2.0) / whole.chars().count() as f32;
        pos2(rect.left() + rect.width() * at, rect.center().y)
    }

    fn double_click(&mut self, text: &str) {
        let pos = self.find(text, text);
        // Clicks before this one would count too.
        (0..30).for_each(|_| self.frame(Vec::new()));
        (0..2).for_each(|_| self.press(pos, PointerButton::Primary));
    }

    fn right_click(&mut self, text: &str, part: &str) {
        let pos = self.find(text, part);
        self.press(pos, PointerButton::Secondary);
    }

    fn press(&mut self, pos: Pos2, button: PointerButton) {
        let event = |pressed| Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE };
        for events in [vec![Event::PointerMoved(pos)], vec![event(true)], vec![event(false)], vec![], vec![]] {
            self.frame(events);
        }
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        let event = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
        for events in [vec![event(true)], vec![event(false)], vec![], vec![]] {
            self.frame(events);
        }
    }
}

#[test]
fn the_window_shows_a_program() {
    let mut s = Screen::opened();
    assert!(s.sees("int main(void)") && s.sees("mov edi, 7") && s.sees("helper(7);"));
    assert!(!s.sees("counter = a;"), "only one function is shown");
    assert!(s.sees("2 functions"));
    s.click("Also those of libraries", "Also");
    assert!(s.sees("3 functions"));
    s.click("Data and types", "Data");
    assert!(s.sees("struct item;") && s.sees("int counter;"));
}

#[test]
fn a_dotnet_program_is_shown_with_its_classes() {
    let source = "namespace Zoo\n{\n    class Dog\n    {\n        public override string Name\n        {\n            get\n            {\n                return Cry();\n            }\n        }\n\n        string Cry()\n        {\n            return \"wuff\";\n        }\n    }\n}\n";
    let mut functions = vec![
        function(0x10, "Zoo.Dog.get_Name", true, (4, 7), &[(0x10, "ldarg.0", None), (0x11, "call instance string Zoo.Dog::Cry()", Some(0x20))]),
        function(0x20, "Zoo.Dog.Cry", true, (12, 4), &[(0x20, "ldstr \"wuff\"", None)]),
    ];
    functions[1].found = "entry point".into();
    // The method of another class has the same name: only the call can tell.
    functions.push(function(0x30, "Zoo.Cat.Cry", true, (0, 0), &[]));
    let calls = vec![ShownCall { from: 0x10, site: 0x11, name: "Zoo.Dog.Cry".into(), to: Some(0x20) }];
    let view = View { managed: true, calls, links: vec![(8, vec![0x11])], functions, source: source.into(), groups: vec![ShownGroup { name: "Zoo.Dog".into(), short: "Zoo.Dog".into(), lines: (2, 15), members: vec![0x10, 0x20], ..ShownGroup::default() }], ..View::default() };
    let shown = std::sync::Mutex::new(Some(view));
    let mut s = Screen::new(move |_, _| Ok((shown.lock().unwrap().take().unwrap(), Vec::new())));
    s.open("/x/zoo.dll");
    s.wait();
    // The method where the program starts, without the margin of its class.
    assert!(s.texts.iter().any(|t| t.0.starts_with("string Cry()")) && s.sees("Intermediate code"), "{:?}", s.texts);
    assert!(!s.sees("class Dog"));
    s.click("Whole program", "Whole");
    assert!(s.sees("class Dog") && s.sees("namespace Zoo"));
    s.click("return Cry();", "Cry");
    assert_eq!(s.app.page, Page::Function(1), "a click on a name opens the method");
    s.click("Zoo.Dog", "Zoo");
    assert_eq!((s.app.page, s.app.document.as_ref().unwrap().length(s.app.page)), (Page::Class(0), 15));
    assert!(s.texts.iter().any(|t| t.0.starts_with("class Dog")) && !s.sees("namespace Zoo"));
    s.click("get_Name", "get");
    assert_eq!(s.app.page, Page::Function(0), "its methods have their short name");
    s.typed("y");
    assert!(s.sees("the types of a .NET program are known"), "{:?}", s.texts);
    let folder = Folder::new("dotnet");
    s.app.apply(&s.ctx.clone(), Action::Chosen(folder.0.clone(), Purpose::Export));
    s.wait();
    let written: Vec<_> = std::fs::read_dir(&folder.0).unwrap().map(|f| f.unwrap().file_name()).collect();
    assert_eq!(written, ["program.cs"]);
}

/// The example, where `helper` is a method.
fn with_a_class() -> View {
    let functions = vec![
        function(0x10, "main", true, (2, 6), &[(0x10, "mov edi, 7", None)]),
        function(0x20, "Shape_draw", true, (9, 4), &[(0x20, "mov [0x90], edi", None), (0x26, "ret", None)]),
    ];
    let header = "struct Shape;\n\nstruct Shape {\n    int side;\n};\n".to_string();
    let groups = vec![ShownGroup { name: "draw::Shape".into(), short: "Shape".into(), about: "class draw::Shape : Thing".into(), lines: (0, 0), members: vec![0x20] }];
    let source = example().source.replace("helper", "Shape_draw");
    View { functions, header, groups, source, ..example() }
}

#[test]
fn a_class_is_seen_whole_or_one_method_at_a_time() {
    let mut s = Screen::new(|_, _| Ok((with_a_class(), Vec::new())));
    s.open("/x/shapes");
    s.wait();
    assert_eq!(s.app.rows, [Row::Class(0, 1), Row::Function(0, false)]);
    s.click("draw::Shape", "draw");
    assert_eq!(s.app.page, Page::Class(0));
    // What it is, what it has, then its methods.
    for text in ["// class draw::Shape : Thing", "struct Shape {", "    int side;", "void Shape_draw(int a)"] {
        assert!(s.sees(text), "{text}: {:?}", s.texts);
    }
    assert!(!s.sees("int main(void)"));
    // A line of a method shows its machine code.
    assert!(!s.sees("mov [0x90], edi"));
    s.click("counter = a;", "counter");
    s.frame(Vec::new());
    assert!(s.sees("mov [0x90], edi"));
    assert_eq!((s.app.current(), &s.app.insns), (Some(1), &[0x20].into()));
    // Its arrow shows the methods, by their own name.
    let name = s.texts.iter().find(|t| t.0 == "draw::Shape").unwrap().1;
    let arrow = pos2(name.left() - 12.0, name.center().y);
    s.press(arrow, PointerButton::Primary);
    assert_eq!(s.app.rows, [Row::Class(0, 1), Row::Function(1, true), Row::Function(0, false)]);
    s.frame(Vec::new());
    s.click("draw", "draw");
    assert_eq!(s.app.page, Page::Function(1));
    assert!(!s.sees("struct Shape {"));
    s.press(arrow, PointerButton::Primary);
    assert_eq!(s.app.rows.len(), 2, "it closes again");
}

#[test]
fn a_method_opens_its_class_in_the_list() {
    let mut s = Screen::new(|_, _| Ok((with_a_class(), Vec::new())));
    s.open("/x/shapes");
    s.wait();
    s.click("Shape_draw(7);", "Shape_draw");
    assert_eq!(s.app.rows, [Row::Class(0, 1), Row::Function(1, true), Row::Function(0, false)]);
    // The name of a class finds all of it.
    s.click("Filter functions", "Filter");
    s.frame(vec![Event::Text("draw::sh".into())]);
    s.frame(Vec::new());
    assert_eq!(s.app.rows, [Row::Class(0, 1), Row::Function(1, true)]);
}

#[test]
fn the_whole_program_is_one_page() {
    let mut s = Screen::opened();
    assert_eq!(s.app.rows, [Row::Function(0, false), Row::Function(1, false)]);
    s.click("Whole program", "Whole");
    for text in ["struct item;", "int counter;", "int main(void)", "void helper(int a)"] {
        assert!(s.sees(text), "{text}: {:?}", s.texts);
    }
    s.click("counter = a;", "counter");
    s.frame(Vec::new());
    assert!(s.sees("mov [0x90], edi"));
    s.click("mov [0x90], edi", "mov");
    // The header has one line, and an empty one is under it.
    assert_eq!(s.app.lines, [11, 13].into());
    let d = Document::new(example(), Vec::new());
    assert_eq!(d.home(Page::Whole, 13), (Page::Function(1), 2));
    assert_eq!(d.home(Page::Whole, 0), (Page::Data, 0));
    assert_eq!(d.home(Page::Whole, 2), (Page::Data, 2));
    let text = |p| (0..d.length(p)).map(|l| d.line(p, l)).collect::<Vec<_>>().join("\n");
    assert_eq!(text(Page::Whole), format!("{}\n{}", d.view.header, d.view.source).trim_end());
}

#[test]
fn a_click_shows_the_other_side() {
    let mut s = Screen::opened();
    s.click("puts(\"hello there\");", "hello");
    assert_eq!((&s.app.lines, &s.app.insns), (&[4].into(), &[0x1a].into()));
    s.click("mov edi, 7", "mov");
    assert_eq!((&s.app.lines, &s.app.insns), (&[1, 3].into(), &[0x10].into()));
}

#[test]
fn calls_can_be_followed_and_left() {
    let mut s = Screen::opened();
    s.click("helper(7);", "helper");
    assert!(s.sees("counter = a;"));
    s.click("counter = a;", "counter");
    s.key(Key::ArrowLeft, Modifiers::ALT);
    assert!(s.sees("int main(void)"));
    s.key(Key::ArrowRight, Modifiers::ALT);
    assert!(s.sees("counter = a;"));
    assert_eq!(s.app.lines, [2].into(), "the line is found again");
    s.press(pos2(600.0, 300.0), PointerButton::Extra1);
    s.click("call 0x20  ; helper", "helper");
    assert!(s.sees("counter = a;"));
    // Its only caller, at the instruction that calls it.
    s.click("at 0x15", "at");
    let main = s.texts.iter().filter(|t| t.0 == "main").max_by(|a, b| a.1.top().total_cmp(&b.1.top())).unwrap().1;
    s.press(main.center(), PointerButton::Primary);
    assert!(s.sees("int main(void)"));
    assert_eq!(s.app.insns, [0x15].into());
}

#[test]
fn search_finds_names_strings_and_lines() {
    let mut s = Screen::opened();
    s.key(Key::F, Modifiers::COMMAND);
    s.frame(vec![Event::Text("HELLO".into())]);
    s.key(Key::Enter, Modifiers::NONE);
    assert_eq!(s.app.hits.iter().map(|h| (h.kind, h.line)).collect::<Vec<_>>(), [("string", Some(4)), ("line", Some(4))]);
    s.click("Data and types", "Data");
    let hit = s.texts.iter().find(|t| t.0.starts_with("line ")).unwrap().1;
    s.press(hit.center(), PointerButton::Primary);
    assert_eq!((s.app.page, &s.app.lines), (Page::Function(0), &[4].into()));

    let d = Document::new(example(), Vec::new());
    let kinds = |w| d.search(w).iter().map(|h| h.kind).collect::<Vec<_>>();
    assert_eq!(kinds("counter"), ["variable", "line"]);
    assert_eq!(kinds("main"), ["function"]);
    assert!(kinds("  ").is_empty() && kinds("nothing like it").is_empty());
}

#[test]
fn the_list_can_be_filtered() {
    let mut s = Screen::opened();
    s.click("Filter functions", "Filter");
    s.frame(vec![Event::Text("0x2".into())]);
    s.frame(Vec::new());
    assert_eq!(s.app.listed, [1]);
}

#[test]
fn a_function_without_c_says_so() {
    let mut s = Screen::opened();
    s.click("call 0x30  ; puts", "puts");
    assert!(s.sees("no C is made for it") && s.sees("jmp [0x80]"));
}

#[test]
fn errors_leave_the_window_usable() {
    let mut s = Screen::new(|asked, _| if asked.program.ends_with("bad") { Err("not a program".into()) } else { Ok((example(), vec!["odd".into()])) });
    assert!(s.sees("Choose a program"));
    s.open("/x/bad");
    s.wait();
    assert!(s.sees("not a program"));
    s.open("/x/good");
    s.wait();
    assert!(s.sees("int main(void)") && s.sees("odd") && !s.sees("not a program"));
    // An error does not close the program that is open.
    s.open("/x/bad");
    s.wait();
    assert!(s.sees("int main(void)") && s.sees("not a program"));
}

#[test]
fn a_long_reading_can_be_stopped() {
    let mut s = Screen::new(|_, watch| {
        watch.percent.store(42, Ordering::Relaxed);
        while !watch.stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(2));
        }
        Err("stopped".into())
    });
    s.open("/x/slow");
    s.frame(Vec::new());
    s.frame(Vec::new());
    assert!(s.sees("Reading slow"));
    let shown = (0..1000).any(|_| {
        s.frame(Vec::new());
        s.sees("Reading slow, 42 %")
    });
    assert!(shown, "the progress is not shown");
    s.click("Stop", "Stop");
    assert!(s.app.loading.is_none() && s.sees("Choose a program"));
}

#[test]
fn files_can_be_chosen() {
    let folder = std::env::temp_dir().join(format!("bgh-window-{}", std::process::id()));
    std::fs::create_dir_all(folder.join("inside")).unwrap();
    std::fs::write(folder.join("inside/some.exe"), "x".repeat(3000)).unwrap();
    std::fs::write(folder.join("inside/notes.txt"), "x").unwrap();
    std::fs::write(folder.join("inside/zebra.dll"), "x").unwrap();
    let mut s = Screen::new(|asked, _| if asked.program.ends_with("some.exe") { Ok((example(), Vec::new())) } else { Err("another file".into()) });
    s.key(Key::O, Modifiers::COMMAND);
    s.app.browser.enter(folder.clone());
    (0..3).for_each(|_| s.frame(Vec::new()));
    assert!(s.sees("Home") && s.sees("Date modified") && s.sees("Folder"));
    s.click("inside", "inside");
    assert!(!s.sees("some.exe"), "one click only selects");
    s.click("Open", "Open");
    assert!(s.sees("some.exe") && s.sees("3 KB") && s.sees("Windows library"), "{:?}", s.texts);

    // Back and up, with the buttons and the keyboard.
    // The first one is for the source, behind.
    let back = s.texts.iter().rfind(|t| t.0 == "←").unwrap().1.center();
    s.press(back, PointerButton::Primary);
    assert!(!s.sees("some.exe"));
    s.key(Key::ArrowRight, Modifiers::ALT);
    assert!(s.sees("some.exe"));
    s.key(Key::Backspace, Modifiers::NONE);
    assert!(!s.sees("some.exe"));
    s.typed("i");
    s.key(Key::Enter, Modifiers::NONE);

    // Filter, search and order.
    s.app.browser.programs_only(true);
    s.frame(Vec::new());
    assert!(s.sees("some.exe") && !s.sees("notes.txt"));
    s.app.browser.programs_only(false);
    s.frame(Vec::new());
    let place = |s: &Screen, name: &str| s.find(name, name).y;
    assert!(place(&s, "notes.txt") < place(&s, "zebra.dll"));
    s.click("Name", "Name");
    assert!(place(&s, "notes.txt") > place(&s, "zebra.dll"));
    s.click("Search in inside", "Search");
    s.typed("ZEB");
    assert!(s.sees("zebra.dll") && !s.sees("some.exe"));
    s.app.browser.enter(folder.join("inside"));
    (0..2).for_each(|_| s.frame(Vec::new()));

    // A path that does not exist, then the file.
    s.key(Key::L, Modifiers::COMMAND);
    s.typed("/nothing");
    s.key(Key::Enter, Modifiers::NONE);
    assert!(s.sees("there is no such file or folder"), "{:?}", s.texts);
    s.double_click("some.exe");
    std::fs::remove_dir_all(&folder).unwrap();
    s.wait();
    assert!(s.sees("int main(void)"));
}

#[test]
fn an_empty_or_odd_program_is_shown() {
    let long = "x".repeat(50_000);
    let source = format!("int f(void)\n{{\n    {long};\n}}\n");
    let odd = move || View { functions: vec![function(1, "f", true, (0, 4), &[(1, &long, None)])], source: source.clone(), links: vec![(2, vec![1, 5])], ..View::default() };
    let mut s = Screen::new(move |asked, _| Ok((if asked.program.ends_with("odd") { odd() } else { View::default() }, Vec::new())));
    for name in ["/x/empty", "/x/odd"] {
        s.open(name);
        s.wait();
    }
    s.click("int f(void)", "int");
    assert!(s.sees("xxx"));
}

/// Does with a project what the analysis does, for the program of the example.
fn applied(project: &Project) -> (View, Vec<String>) {
    let mut view = example();
    let mut warnings = Vec::new();
    let mut document = Document::new(view, Vec::new());
    for (at, text) in project.functions.iter().chain(&project.variables) {
        let old = match at {
            0x10 => "main",
            0x20 => "helper",
            _ => "counter",
        };
        let name = text.split('(').next().unwrap().split([' ', '*']).next_back().unwrap();
        document = document.renamed(&edit::Rename { function: None, old: old.into(), new: name.into() });
    }
    for (at, names) in &project.locals {
        for (old, new) in names {
            if old == "a" {
                document = document.renamed(&edit::Rename { function: Some(*at), old: old.clone(), new: new.clone() });
            } else {
                warnings.push(format!("the project says something that cannot be used: no variable `{old}`"));
            }
        }
    }
    view = document.view;
    (view, warnings)
}

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let folder = std::env::temp_dir().join(format!("bgh-window-{name}-{}", std::process::id()));
        drop(std::fs::remove_dir_all(&folder));
        std::fs::create_dir_all(&folder).unwrap();
        Folder(folder)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        drop(std::fs::remove_dir_all(&self.0));
    }
}

fn editable(program: &Path) -> Screen {
    let mut s = Screen::new(|asked, _| Ok(asked.project.as_ref().map_or_else(|| applied(&Project::default()), applied)));
    s.app.open(&s.ctx.clone(), program.into(), None);
    s.wait();
    s
}

impl Screen {
    /// Types something in the place of what a field contains.
    fn answer(&mut self, text: &str) {
        self.frame(Vec::new());
        if text.is_empty() {
            self.key(Key::Delete, Modifiers::NONE);
        } else {
            self.frame(vec![Event::Text(text.into())]);
        }
        self.key(Key::Enter, Modifiers::NONE);
        self.wait();
    }

    fn typed(&mut self, text: &str) {
        self.frame(vec![Event::Text(text.into())]);
        (0..2).for_each(|_| self.frame(Vec::new()));
    }

    fn project(&self) -> String {
        let text = self.app.edit.project.write();
        text.lines().skip(2).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("; ")
    }

    /// Clicks on an entry of a menu of the bar.
    fn choose(&mut self, menu: &str, entry: &str) {
        self.click(menu, menu);
        self.click(entry, entry);
    }
}

#[test]
fn names_can_be_changed_and_changed_back() {
    let mut s = editable(Path::new("/x/program.exe"));
    s.click("helper(7);", "helper");
    // A parameter, with the menu of the mouse.
    s.right_click("counter = a;", "a");
    s.click("Rename a…", "Rename");
    s.answer("amount");
    assert!(s.sees("void helper(int amount)") && s.sees("counter = amount;"), "{:?}", s.texts);
    assert_eq!(s.project(), "local 0x20 a amount");
    // Again, from the name that is shown now, then with the keyboard.
    s.click("counter = amount;", "amount");
    s.typed("n");
    s.answer("size");
    assert_eq!(s.project(), "local 0x20 a size");
    s.click("counter = size;", "counter");
    s.typed("n");
    s.answer("total");
    assert!(s.sees("total = size;"));
    assert_eq!(s.project(), "local 0x20 a size; variable 0x90 total");
    s.right_click("void helper(int size)", "helper");
    s.click("Rename helper…", "Rename");
    s.answer("add");
    s.key(Key::ArrowLeft, Modifiers::ALT);
    assert!(s.sees("add(7);") && s.sees("call 0x20  ; add"));

    for _ in 0..4 {
        s.key(Key::Z, Modifiers::COMMAND);
        s.wait();
    }
    assert!(s.project().is_empty() && s.sees("helper(7);") && !s.app.edit.unsaved());
    s.key(Key::Y, Modifiers::COMMAND);
    s.wait();
    assert_eq!(s.project(), "local 0x20 a amount");
    // An empty name gives the first one back.
    s.click("helper(7);", "helper");
    s.click("counter = amount;", "amount");
    s.typed("n");
    s.answer("");
    assert!(s.project().is_empty() && s.sees("counter = a;"), "{} {:?}", s.project(), s.texts);
}

#[test]
fn wrong_names_are_explained() {
    let mut s = editable(Path::new("/x/program.exe"));
    s.typed("n");
    s.answer("two words");
    assert!(s.sees("a name has only letters") && s.app.edit.dialog.is_some());
    s.answer("counter");
    assert!(s.sees("already the name of something else"));
    s.key(Key::Escape, Modifiers::NONE);
    assert!(s.app.edit.dialog.is_none() && s.project().is_empty());
    // The analysis refuses this one, because it knows no such variable.
    s.app.apply(&s.ctx.clone(), Action::Ask(Question::Rename(Target::Local(0x10, "zz".into()), "zz".into())));
    s.answer("other");
    assert!(s.sees("no variable `zz`"));
    s.click("Undo the change", "Undo");
    s.wait();
    assert!(s.project().is_empty() && !s.sees("no variable"));
}

#[test]
fn declarations_comments_and_structures_are_decisions() {
    let mut s = editable(Path::new("/x/program.exe"));
    s.click("helper(7);", "helper");
    s.click("counter = a;", "a");
    s.typed("n");
    s.answer("size");
    // The declaration starts from what is shown, and has the name now.
    s.typed("y");
    assert_eq!(s.app.edit.dialog.as_ref().map(|d| d.text()), Some("void helper(int size)"));
    s.answer("int helper(struct item *size);");
    assert_eq!(s.project(), "function 0x20 int helper(struct item *size)");
    s.click("mov [0x90], edi", "mov");
    s.typed(";");
    s.answer("  keeps   it ");
    assert!(s.project().contains("comment 0x20 keeps it"));
    s.typed(";");
    s.answer("");
    assert!(!s.project().contains("comment"));

    s.choose("Edit", "Structures…");
    s.click("New", "New");
    s.app.edit.structures.as_mut().unwrap().set("struct item {\n  int a;\n  char *b;\n}");
    s.click("Apply", "Apply");
    s.wait();
    assert!(s.project().starts_with("struct item { int a; char *b; };"), "{}", s.project());
    s.app.edit.structures.as_mut().unwrap().set("struct thing { int a; };");
    s.click("Apply", "Apply");
    s.wait();
    assert!(s.project().starts_with("struct thing { int a; };; function"), "{}", s.project());
    s.click("Remove", "Remove");
    s.wait();
    assert!(!s.project().contains("thing"));
}

#[test]
fn a_project_is_saved_and_never_lost_silently() {
    let folder = Folder::new("save");
    let program = folder.0.join("program.exe");
    std::fs::write(&program, "x").unwrap();
    let mut s = editable(&program);
    s.typed("n");
    s.answer("start");
    assert!(s.sees("New project*"));
    // Something else would lose the change: it is saved first.
    s.app.apply(&s.ctx.clone(), Action::Chosen(program.clone(), Purpose::Program));
    (0..3).for_each(|_| s.frame(Vec::new()));
    s.click("Cancel", "Cancel");
    assert!(s.app.leaving.is_none() && s.app.edit.unsaved());
    s.app.apply(&s.ctx.clone(), Action::Chosen(program.clone(), Purpose::Program));
    (0..3).for_each(|_| s.frame(Vec::new()));
    let save = s.texts.iter().filter(|t| t.0 == "Save").map(|t| t.1).next().unwrap();
    s.press(save.center(), PointerButton::Primary);
    assert!(s.sees("program.exe.bgh"));
    let save = s.texts.iter().filter(|t| t.0 == "Save").map(|t| t.1).next().unwrap();
    s.press(save.center(), PointerButton::Primary);
    s.wait();
    let file = folder.0.join("program.exe.bgh");
    assert!(std::fs::read_to_string(&file).unwrap().contains("function 0x10 start"));
    assert!(s.sees("int main(void)") && s.app.edit.path.is_none(), "the program was opened again, without project");

    s.app.apply(&s.ctx.clone(), Action::Chosen(file.clone(), Purpose::Project));
    s.wait();
    assert!(s.sees("int start(void)") && !s.app.edit.unsaved());
    s.typed("n");
    s.answer("begin");
    s.key(Key::S, Modifiers::COMMAND);
    assert!(std::fs::read_to_string(&file).unwrap().contains("function 0x10 begin") && !s.app.edit.unsaved());

    s.choose("File", "Export the C…");
    s.click("Save", "Save");
    let source = std::fs::read_to_string(folder.0.join("program.exe-src/program.c")).unwrap();
    assert!(source.contains("int begin(void)"));
    s.choose("File", "Export the C…");
    assert!(s.sees("Replace") && s.sees("It already exists"));
}

#[test]
fn a_change_during_a_long_reading_is_kept() {
    let slow = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = slow.clone();
    let mut s = Screen::new(move |asked, watch| {
        while flag.load(Ordering::Relaxed) && !watch.stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(asked.project.as_ref().map_or_else(|| applied(&Project::default()), applied))
    });
    s.open("/x/program.exe");
    s.wait();
    slow.store(true, Ordering::Relaxed);
    s.app.apply(&s.ctx.clone(), Action::Ask(Question::Rename(Target::Function(0x10), "main".into())));
    s.frame(Vec::new());
    s.typed("start");
    s.key(Key::Enter, Modifiers::NONE);
    // The name is there before the analysis ends, and a second change too.
    assert!(s.sees("int start(void)") && s.sees("Updating"));
    s.typed("n");
    s.typed("begin");
    s.key(Key::Enter, Modifiers::NONE);
    assert!(s.sees("int begin(void)"));
    s.click("Stop", "Stop");
    assert!(s.sees("Update the C"));
    slow.store(false, Ordering::Relaxed);
    s.click("Update the C", "Update");
    s.wait();
    assert!(s.sees("int begin(void)") && !s.sees("Update the C"));
    assert_eq!(s.project(), "function 0x10 begin");
}

#[test]
fn a_project_can_be_opened_and_closed() {
    let folder = Folder::new("project");
    let project = |name: &str| format!("BigGameHunter project 1\nprogram 1 2\nfunction 0x20 {name}\n");
    for (name, text) in [("names.bgh", project("renamed")), ("other.txt", "x".into()), ("wrong.bgh", project("wrong")), ("damaged.bgh", "x".into())] {
        std::fs::write(folder.0.join(name), text).unwrap();
    }
    let mut s = Screen::new(|asked, _| match &asked.project {
        Some(p) if p.functions[&0x20] == "wrong" => Err("made for another program".into()),
        Some(p) => Ok(applied(p)),
        None => Ok(applied(&Project::default())),
    });
    s.app.apply(&s.ctx.clone(), Action::Chosen(folder.0.join("names.bgh"), Purpose::Project));
    s.frame(Vec::new());
    assert!(s.sees("open the program first"));

    s.open("/x/program.exe");
    s.wait();
    s.click("helper(7);", "helper");
    for (name, seen) in [("names.bgh", "renamed"), ("wrong.bgh", "made for another program"), ("damaged.bgh", "this is not a project")] {
        s.choose("File", "Open a project…");
        s.app.browser.enter(folder.0.clone());
        (0..3).for_each(|_| s.frame(Vec::new()));
        assert!(!s.sees("other.txt"));
        s.double_click(name);
        s.wait();
        assert!(s.sees(seen) && s.sees("Project: names.bgh") && s.sees("counter = a;"), "{:?}", s.texts);
        s.app.browser.open = false;
    }
    s.choose("File", "Close the project");
    s.wait();
    assert!(!s.sees("renamed") && !s.sees("Project: ") && s.sees("counter = a;"));
}

/// The same with the real analysis, and what the command line then says.
#[test]
fn a_real_program_can_be_changed() {
    use crate::links::tests::common;
    let Some(cc) = common::compiler() else { return };
    let folder = Folder::new("real");
    let (source, program) = (folder.0.join("a.c"), folder.0.join("a.exe"));
    let text = "#include <stdio.h>\nint count;\n__attribute__((noinline)) int twice(int x) { count++; return x * 2 + count; }\nint main(int c, char **v) { printf(\"%d\\n\", twice(c)); return 0; }\n";
    std::fs::write(&source, text).unwrap();
    common::compile(cc, &["-O1", "-g0"], &source, &program).unwrap();
    let mut s = Screen::new(|asked, _| {
        let image = bgh::image::Image::load(&std::fs::read(&asked.program).unwrap()).unwrap();
        let project = asked.project.clone().unwrap_or_else(|| Project::new(&std::fs::read(&asked.program).unwrap()));
        let program = bgh::model::Program::with_project(image, Vec::new(), project);
        let (view, refused, _) = crate::links::view(&program, bgh::decompile::Decompiler::new(&program, None), String::new());
        Ok((View::decode(&view.encode())?, program.refused.iter().cloned().chain(refused).collect()))
    });
    s.app.open(&s.ctx.clone(), program.clone(), None);
    s.wait();
    let d = s.app.document.as_ref().unwrap();
    let f = d.named("twice").unwrap();
    let at = d.view.functions[f].addr;
    s.app.apply(&s.ctx.clone(), Action::Go(Page::Function(f), None));
    s.app.apply(&s.ctx.clone(), Action::Ask(Question::Declare(Target::Function(at))));
    s.answer("int add_twice(int amount)");
    assert!(s.sees("int add_twice(int amount)") && s.app.error.is_none(), "{:?} {:?}", s.app.error, s.texts);
    let line = (0..20).find(|l| s.app.document.as_ref().unwrap().line(s.app.page, *l).contains("return")).unwrap();
    s.app.apply(&s.ctx.clone(), Action::Line(line));
    s.typed(";");
    // `return` can come from several instructions: the first one is taken.
    s.answer("the result");
    assert!(s.sees("// the result"), "{:?}", s.texts);
    s.typed("n");
    s.answer("grow");
    assert!(s.sees("int grow(int amount)"));
    let file = folder.0.join("a.bgh");
    s.app.apply(&s.ctx.clone(), Action::Chosen(file.clone(), Purpose::SaveProject));
    let project = Project::parse(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(project.functions[&at], "int grow(int amount)");
    assert_eq!(project.comments.len(), 1);
    assert!(!s.app.edit.unsaved());
}

/// Names, comments and features of a real .NET program, and what is saved.
#[test]
fn a_real_dotnet_program_can_be_changed() {
    use crate::links::tests::common;
    let Some(compiler) = common::DotNet::all().into_iter().next() else { return };
    let folder = Folder::new("real-dotnet");
    let program = folder.0.join("zoo.exe");
    compiler.compile(&common::dotnet_source("Objects"), &program, true).unwrap();
    let mut s = Screen::new(|asked, _| {
        let mut input = std::fs::read(&asked.program).unwrap();
        let mut request = vec!["view".to_string()];
        if let Some(project) = asked.project.as_ref().map(Project::write) {
            request.extend([crate::commands::PROJECT.to_string(), project.len().to_string()]);
            input.extend(project.as_bytes());
        }
        let answer = crate::commands::answer(&input, &request, None, &mut None)?;
        Ok((View::decode(&answer.data)?, answer.warning.into_iter().collect()))
    });
    s.app.open(&s.ctx.clone(), program.clone(), None);
    s.wait();
    let d = s.app.document.as_ref().unwrap();
    assert!(d.warnings.is_empty());
    let add = d.view.functions.iter().position(|f| f.name == "Zoo.Cage`1.Add").unwrap();
    s.app.apply(&s.ctx.clone(), Action::Go(Page::Function(add), None));
    s.frame(Vec::new());
    // A field, a parameter, the method itself, then its class.
    s.click("content[count++] = one;", "count");
    s.typed("n");
    s.answer("filled");
    s.click("content[filled++] = one;", "one");
    s.typed("n");
    s.answer("guest");
    assert!(s.sees("content[filled++] = guest;") && s.sees("public void Add(T guest)"), "{:?}", s.texts);
    s.typed(";");
    s.answer("one more");
    assert!(s.sees("// one more"));
    s.click("Whole program", "Whole");
    let line = |s: &Screen, text: &str| (0..).find(|l| s.app.document.as_ref().unwrap().line(Page::Data, *l).contains(text)).unwrap();
    for (text, word, new) in [("class Cage<", "Cage", "Pen"), ("IEnumerator<T> GetEnumerator()", "GetEnumerator", "Walk")] {
        let line = line(&s, text);
        let word = Word { text: word.into(), member: false };
        let question = wishes(s.app.document.as_ref().unwrap(), Page::Data, line, Some(&word), &s.app.edit.project).rename.unwrap();
        s.app.apply(&s.ctx.clone(), Action::Ask(question));
        s.answer(new);
    }
    let d = s.app.document.as_ref().unwrap();
    assert!(d.view.source.contains("class Pen<T>") && d.view.source.contains("private int filled;"));
    // The language needs this one.
    assert!(d.warnings.iter().any(|w| w.contains("GetEnumerator") || w.contains("Walk")), "{:?}", d.warnings);
    let file = folder.0.join("zoo.bgh");
    s.app.apply(&s.ctx.clone(), Action::Chosen(file.clone(), Purpose::SaveProject));
    let project = Project::parse(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!((project.types.len(), project.variables.len(), project.functions.len(), project.comments.len(), project.locals.len()), (1, 1, 1, 1, 1));
}

#[test]
fn features_limit_the_list_and_can_be_corrected() {
    let mut s = editable(Path::new("/x/program.exe"));
    s.click("Features (2)", "Features");
    s.click("COUNT (1)", "COUNT");
    assert!(s.sees("uses counter") && s.sees("Only: COUNT") && s.app.listed == [1]);
    let link = s.texts.iter().filter(|t| t.0 == "helper").max_by(|a, b| a.1.top().total_cmp(&b.1.top())).unwrap().1;
    s.press(link.center(), PointerButton::Primary);
    assert!(s.sees("counter = a;"));
    s.click("All", "All");
    assert_eq!(s.app.listed, [0, 1]);
    s.right_click("void helper(int a)", "helper");
    s.click("Feature…", "Feature");
    s.answer("Licence check");
    assert_eq!(s.project(), "feature 0x20 Licence check");
    s.right_click("TEXT (1)", "TEXT");
    s.click("Rename the group…", "Rename");
    s.answer("Messages");
    assert_eq!(s.project(), "group text Messages; feature 0x20 Licence check");
    s.right_click("TEXT (1)", "TEXT");
    s.click("Rename the group…", "Rename");
    s.answer("");
    assert_eq!(s.project(), "feature 0x20 Licence check");
}

#[test]
fn menus_lead_to_code_that_is_exported_alone() {
    let folder = Folder::new("alone");
    let program = folder.0.join("program.exe");
    std::fs::write(&program, "").unwrap();
    let mut s = editable(&program);
    let written = |name: &str| std::fs::read_to_string(folder.0.join(name).join("feature.c")).unwrap();
    s.click("Menus and exports (2)", "Menus");
    assert!(s.sees("menu 1") && s.sees("no code was found for it"));
    s.click("File > Count", "Count");
    assert!(s.sees("counter = a;") && s.app.insns == [0x26].into());

    let export = |s: &mut Screen, entry: &str| {
        if !entry.is_empty() {
            s.click(entry, entry);
        }
        s.click("Save", "Save");
        for _ in 0..500 {
            s.frame(Vec::new());
            if s.app.exporting.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        s.frame(Vec::new());
        assert!(s.sees("1 functions written.") && s.app.error.is_none(), "{:?} {:?}", s.app.error, s.texts);
    };
    s.right_click("File > Count", "Count");
    export(&mut s, "Export alone…");
    assert_eq!(written("program.exe-menu-1-2"), "export --trigger menu-1-2");
    s.right_click("void helper(int a)", "helper");
    export(&mut s, "Export with what it needs…");
    assert_eq!(written("program.exe-0x20"), "export --function 0x20");
    s.click("Features (2)", "Features");
    s.right_click("COUNT (1)", "COUNT");
    export(&mut s, "Export alone…");
    assert_eq!(written("program.exe-count"), "export --feature count");
    s.right_click("COUNT (1)", "COUNT");
    export(&mut s, "Export alone for an AI…");
    assert_eq!(written("program.exe-count-for-ai"), "export --feature count --for-ai --part-size 40000");
    s.choose("File", "Export for an AI…");
    export(&mut s, "");
    assert_eq!(written("program.exe-for-ai"), "export --for-ai --part-size 40000");
    // The whole program is still there.
    s.choose("File", "Export the C…");
    s.click("Save", "Save");
    assert!(folder.0.join("program.exe-src/program.c").exists());
}

#[test]
fn behaviours_lead_to_their_code() {
    let folder = Folder::new("behaviours");
    let program = folder.0.join("program.exe");
    std::fs::write(&program, "").unwrap();
    let mut s = editable(&program);
    s.click("Behaviours (1)", "Behaviours");
    assert!(s.sees("Watches the counter") && s.sees("not a verdict"));
    s.click("calls peek", "peek");
    assert!(s.sees("counter = a;") && s.app.insns == [0x26].into());
}

#[test]
fn forms_lead_to_their_code() {
    let folder = Folder::new("forms");
    let program = folder.0.join("program.exe");
    std::fs::write(&program, "").unwrap();
    let mut s = editable(&program);
    s.click("Forms", "Forms");
    assert!(s.sees("Project Counter"));
    s.click("Main", "Main");
    assert!(s.sees("Button Count") && !s.sees("Project Counter"));
    // The list of functions has the same name, further to the left.
    let link = s.texts.iter().filter(|t| t.0 == "helper").map(|t| t.1.center()).max_by(|a, b| a.y.total_cmp(&b.y)).unwrap();
    s.press(link, PointerButton::Primary);
    assert!(s.sees("counter = a;"));
    s.choose("File", "Export the C…");
    s.click("Save", "Save");
    let written = std::fs::read_to_string(folder.0.join("program.exe-src/forms.txt")).unwrap();
    assert_eq!(written, "Project Counter\n\nButton Count\n    on Click: helper\n");
}

#[test]
fn classes_lead_to_their_code() {
    let folder = Folder::new("classes");
    let program = folder.0.join("program.exe");
    std::fs::write(&program, "").unwrap();
    let mut s = editable(&program);
    s.click("Classes (1)", "Classes");
    assert!(s.sees("    Shape") && !s.sees("class Shape"));
    s.click("Shape", "Shape");
    assert!(s.sees("class Shape"));
    let link = s.texts.iter().filter(|t| t.0 == "helper").map(|t| t.1.center()).max_by(|a, b| a.y.total_cmp(&b.y)).unwrap();
    s.press(link, PointerButton::Primary);
    assert!(s.sees("counter = a;"));
    s.choose("File", "Export the C…");
    s.click("Save", "Save");
    let written = std::fs::read_to_string(folder.0.join("program.exe-src/classes.txt")).unwrap();
    assert_eq!(written, "    Shape\n\nclass Shape\n    Creates it: helper\n");
}

#[test]
fn an_export_has_settings() {
    let folder = Folder::new("settings");
    let program = folder.0.join("program.exe");
    std::fs::write(&program, "").unwrap();
    let mut s = editable(&program);
    let save = |s: &mut Screen, name: &str| {
        s.click("Save", "Save");
        for _ in 0..500 {
            s.frame(Vec::new());
            if s.app.exporting.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        std::fs::read_to_string(folder.0.join(name).join("feature.c")).unwrap()
    };
    // Only what makes sense is shown.
    s.choose("File", "Export for an AI…");
    assert!(s.sees("Size of each part") && s.sees("about 13300 tokens") && !s.sees("Machine code under") && !s.sees("calls away"));
    s.click("40000", "40000");
    s.answer("12000");
    assert!(s.sees("about 4000 tokens"), "{:?}", s.texts);
    assert_eq!(save(&mut s, "program.exe-for-ai"), "export --for-ai --part-size 12000");
    s.right_click("int main(void)", "main");
    s.click("Export with what it needs…", "Export");
    assert!(!s.sees("Size of each part"));
    s.click("Machine code under each line of C", "Machine");
    s.click("Leave out the functions", "Leave");
    assert_eq!(save(&mut s, "program.exe-0x10"), "export --function 0x10 --depth 1 --asm");
    // The choices stay for the next export.
    s.choose("File", "Export the C…");
    assert_eq!(save(&mut s, "program.exe-src"), "decompile --asm");
}

/// `main` calls `helper` twice, which calls itself and `puts`.
fn with_calls() -> View {
    let call = |from, site, name: &str, to| ShownCall { from, site, name: name.into(), to };
    let calls = vec![call(0x10, 0x15, "helper", Some(0x20)), call(0x10, 0x17, "helper", Some(0x20)), call(0x10, 0x1a, "exit", None), call(0x20, 0x21, "helper", Some(0x20)), call(0x20, 0x24, "puts", Some(0x30))];
    View { calls, ..example() }
}

#[test]
fn the_graph_opens_one_level_at_a_time() {
    let mut s = Screen::new(|_, _| Ok((with_calls(), Vec::new())));
    s.open("/x/program.exe");
    s.wait();
    s.click("Graph of the calls", "Graph");
    assert_eq!(s.app.page, Page::Graph);
    // It starts at `main`, open, with its source on the side.
    assert!(s.sees("helper  ×2") && s.sees("exit") && s.sees("int main(void)"), "{:?}", s.texts);
    assert_eq!(s.app.graph.names(), ["main", "helper", "exit"]);
    let before = s.find("helper  ×2", "helper");
    s.click("helper  ×2", "helper");
    s.frame(Vec::new());
    assert_eq!(s.app.graph.names(), ["main", "helper", "helper", "puts", "exit"]);
    assert!(s.sees("void helper(int a)"), "{:?}", s.texts);
    assert!(s.sees("↑"), "a function that calls itself does not open again");
    let after = s.find("helper  ×2", "helper");
    assert_eq!(before, after, "a box stays where it is");
    // Two fast clicks would show the source.
    (0..30).for_each(|_| s.frame(Vec::new()));
    s.press(after, PointerButton::Primary);
    s.frame(Vec::new());
    assert_eq!(s.app.graph.names(), ["main", "helper", "exit"], "a second click closes it");
    s.click("Open one more level", "Open");
    s.frame(Vec::new());
    assert_eq!(s.app.graph.names().len(), 5);
    s.click("Without the libraries", "Without");
    s.frame(Vec::new());
    assert_eq!(s.app.graph.names(), ["main", "helper"]);
    s.double_click("helper  ×2");
    assert_eq!(s.app.page, Page::Function(1));
    // Back to the graph, then from this function.
    s.key(Key::ArrowLeft, Modifiers::ALT);
    assert_eq!(s.app.page, Page::Graph);
    s.key(Key::ArrowRight, Modifiers::ALT);
    s.click("Graph of its calls", "Graph");
    assert!(s.sees("Start from main"), "{:?}", s.texts);
}

impl Screen {
    /// Moves the mouse from one place to another with the button down.
    fn drag(&mut self, from: Pos2, to: Pos2) {
        let event = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let middle = from + (to - from) / 2.0;
        for events in [vec![Event::PointerMoved(from)], vec![event(from, true)], vec![Event::PointerMoved(middle)], vec![Event::PointerMoved(to)], vec![event(to, false)], vec![]] {
            self.frame(events);
        }
    }

    /// What Ctrl+C copies.
    fn copied(&mut self) -> Option<String> {
        let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0))), events: vec![Event::Copy], ..RawInput::default() };
        let app = &mut self.app;
        let mut out = self.ctx.run_ui(input, |ui| app.draw(ui));
        out.textures_delta.clear();
        out.platform_output.commands.into_iter().find_map(|c| if let egui::OutputCommand::CopyText(t) = c { Some(t) } else { None })
    }
}

#[test]
fn a_part_of_the_text_can_be_copied() {
    let mut s = Screen::opened();
    // From the middle of a line to the middle of another one.
    let start = s.find("int main(void)", "m") - vec2(4.0, 0.0);
    let end = s.find("helper(7);", "7") + vec2(5.0, 0.0);
    s.drag(start, end);
    assert_eq!(s.copied().as_deref(), Some("main(void)\n{\n    helper(7"));
    assert_eq!(s.app.page, Page::Function(0), "moving over a name does not follow it");
    s.drag(end, start);
    assert_eq!(s.copied().as_deref(), Some("main(void)\n{\n    helper(7"), "upwards too");
    // Machine code is a text of its own.
    let start = s.find("mov edi, 7", "edi") - vec2(12.0, 0.0);
    s.drag(start, start + vec2(400.0, 0.0));
    assert_eq!(s.copied().as_deref(), Some("edi, 7"));
    s.key(Key::A, Modifiers::COMMAND);
    assert!(s.copied().unwrap().starts_with("// 0x10\nint main(void)\n{"));
    // Without a selection, the line that was clicked.
    s.click("puts(\"hello there\");", "hello");
    assert!(s.app.selection.is_none());
    assert_eq!(s.copied().as_deref(), Some("    puts(\"hello there\");"));
    // A field has its own text.
    s.click("Filter functions", "Filter");
    assert_eq!(s.copied(), None);
}

#[test]
fn the_last_programs_are_remembered() {
    let folder = Folder::new("recent");
    let [a, b, project] = ["a.exe", "b.exe", "a.bgh"].map(|n| folder.0.join(n));
    [&a, &b].into_iter().for_each(|f| std::fs::write(f, "x").unwrap());
    std::fs::write(&project, "BigGameHunter project 1\nprogram 1 2\nfunction 0x20 renamed\n").unwrap();
    let memory = Memory { file: Some(folder.0.join("settings/window.txt")), ..Memory::default() };
    let screen = |memory: &Memory| {
        let mut s = Screen::new(|asked, _| Ok(applied(asked.project.as_ref().unwrap_or(&Project::default()))));
        s.app.memory = memory.clone();
        s.frame(Vec::new());
        s
    };
    let mut s = screen(&memory);
    assert!(!s.sees("Last programs"));
    s.app.open(&s.ctx.clone(), a.clone(), Some(project.clone()));
    s.wait();
    s.click("renamed(7);", "renamed");
    s.open(b.to_str().unwrap());
    s.wait();
    let memory = s.app.memory.clone();
    drop(s);
    let mut s = screen(&memory);
    assert!(s.sees("Last programs") && s.sees("b.exe"));
    s.click("a.exe  (a.bgh)", "a.exe");
    s.wait();
    assert!(s.sees("void renamed(int a)") && s.app.edit.path.as_ref() == Some(&project), "the same function, with its project: {:?}", s.texts);
    // A program that is gone leaves the list.
    std::fs::remove_file(&b).unwrap();
    s.app.apply(&s.ctx.clone(), Action::Again(memory.recent[0].clone()));
    s.frame(Vec::new());
    assert!(s.sees("is not there any more") && s.app.memory.recent.len() == 1);
    s.app.apply(&s.ctx.clone(), Action::Forget);
    let file = memory.file.clone().unwrap();
    drop(s);
    assert!(!std::fs::read_to_string(file).unwrap().contains("a.exe"), "what is forgotten stays so");
}

#[test]
fn symbols_and_signatures_can_be_added() {
    let mut s = Screen::new(|asked, _| match &asked.symbols {
        Some(f) if f.ends_with("other.pdb") => Err("these symbols are of another program".into()),
        Some(_) => Ok(applied(&{
            let mut p = Project::default();
            p.set("function 0x20 real_name").unwrap();
            p
        })),
        None => Ok(applied(&Project::default())),
    });
    s.open("/x/program.exe");
    s.wait();
    s.choose("File", "Open symbols…");
    assert!(s.sees("Open the symbols of the program"));
    s.app.apply(&s.ctx.clone(), Action::Chosen("/x/program.pdb".into(), Purpose::Symbols));
    s.wait();
    assert!(s.sees("real_name(7);") && !s.app.browser.open);
    // Wrong ones change nothing.
    s.app.apply(&s.ctx.clone(), Action::Chosen("/x/other.pdb".into(), Purpose::Symbols));
    s.wait();
    assert!(s.sees("of another program") && s.sees("real_name(7);") && !s.sees("Update the C"));
    assert_eq!(s.app.extras.symbols, Some("/x/program.pdb".into()));
    for name in ["/x/a.sig", "/x/b.sig", "/x/a.sig"] {
        s.app.apply(&s.ctx.clone(), Action::Chosen(name.into(), Purpose::Signatures));
        s.wait();
    }
    assert_eq!(s.app.extras.signatures, [PathBuf::from("/x/b.sig"), "/x/a.sig".into()]);
    s.choose("File", "Remove the symbols and signatures");
    s.wait();
    assert!(s.sees("helper(7);") && s.app.extras == Extras::default());
    // Another program has its own.
    s.app.apply(&s.ctx.clone(), Action::Chosen("/x/program.pdb".into(), Purpose::Symbols));
    s.wait();
    s.open("/x/second.exe");
    s.wait();
    assert!(s.app.extras == Extras::default() && s.sees("helper(7);"));
}
