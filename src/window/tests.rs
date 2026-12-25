//! The window without a screen: it is drawn in memory, and clicks are simulated.

use super::*;
use crate::view::{ShownCall, ShownData, ShownFunction, ShownInsn};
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
    View {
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
    fn new(open: impl Fn(&Files, Arc<AtomicBool>) -> Opened + Send + Sync + 'static) -> Screen {
        let mut screen = Screen { ctx: egui::Context::default(), app: App::new(Arc::new(open)), texts: Vec::new() };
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
        self.app.open(&self.ctx.clone(), Files { program: file.into(), project: None });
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

    /// Clicks on a part of the first text that contains another one.
    fn click(&mut self, text: &str, part: &str) {
        let (whole, rect) = self.texts.iter().find(|t| t.0.contains(text)).unwrap_or_else(|| panic!("no {text:?} in {:?}", self.texts)).clone();
        let before = whole[..whole.find(text).unwrap() + text.find(part).unwrap()].chars().count();
        let at = (before as f32 + part.chars().count() as f32 / 2.0) / whole.chars().count() as f32;
        self.press(pos2(rect.left() + rect.width() * at, rect.center().y), PointerButton::Primary);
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
    let mut s = Screen::new(|files, _| if files.program.ends_with("bad") { Err("not a program".into()) } else { Ok((example(), vec!["odd".into()])) });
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
    let mut s = Screen::new(|_, stop| {
        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(2));
        }
        Err("stopped".into())
    });
    s.open("/x/slow");
    s.frame(Vec::new());
    s.frame(Vec::new());
    assert!(s.sees("Reading slow"));
    s.click("Stop", "Stop");
    assert!(s.app.loading.is_none() && s.sees("Choose a program"));
}

#[test]
fn files_can_be_chosen() {
    let folder = std::env::temp_dir().join(format!("bgh-window-{}", std::process::id()));
    std::fs::create_dir_all(folder.join("inside")).unwrap();
    std::fs::write(folder.join("inside/some.exe"), "x").unwrap();
    let mut s = Screen::new(|files, _| if files.program.ends_with("some.exe") { Ok((example(), Vec::new())) } else { Err("another file".into()) });
    s.key(Key::O, Modifiers::COMMAND);
    s.app.browser.enter(folder.clone());
    (0..3).for_each(|_| s.frame(Vec::new()));
    s.click("inside/", "inside");
    s.click("some.exe", "some");
    std::fs::remove_dir_all(&folder).unwrap();
    s.wait();
    assert!(s.sees("int main(void)"));
}

#[test]
fn an_empty_or_odd_program_is_shown() {
    let long = "x".repeat(50_000);
    let source = format!("int f(void)\n{{\n    {long};\n}}\n");
    let odd = move || View { functions: vec![function(1, "f", true, (0, 4), &[(1, &long, None)])], source: source.clone(), links: vec![(2, vec![1, 5])], ..View::default() };
    let mut s = Screen::new(move |files, _| Ok((if files.program.ends_with("odd") { odd() } else { View::default() }, Vec::new())));
    for name in ["/x/empty", "/x/odd"] {
        s.open(name);
        s.wait();
    }
    s.click("int f(void)", "int");
    assert!(s.sees("xxx"));
}

#[test]
fn a_project_can_be_opened_and_closed() {
    let folder = std::env::temp_dir().join(format!("bgh-window-project-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    for name in ["names.bgh", "other.txt", "wrong.bgh"] {
        std::fs::write(folder.join(name), "x").unwrap();
    }
    let mut s = Screen::new(|files, _| {
        let mut view = example();
        match files.project.as_ref().map(|p| p.ends_with("names.bgh")) {
            Some(true) => view.functions[1].name = "renamed".into(),
            Some(false) => return Err("made for another program".into()),
            None => {}
        }
        Ok((view, Vec::new()))
    });
    s.app.apply(&s.ctx.clone(), Action::Open(folder.join("names.bgh"), true));
    s.frame(Vec::new());
    assert!(s.sees("open the program first"));

    s.open("/x/program.exe");
    s.wait();
    s.click("helper(7);", "helper");
    for (name, seen) in [("names.bgh", "renamed"), ("wrong.bgh", "made for another program")] {
        s.click("File", "File");
        s.click("Open a project…", "project");
        s.app.browser.enter(folder.clone());
        (0..3).for_each(|_| s.frame(Vec::new()));
        assert!(!s.sees("other.txt"));
        s.click(name, name);
        s.wait();
        assert!(s.sees(seen) && s.sees("Project: names.bgh") && s.sees("counter = a;"), "{:?}", s.texts);
    }
    std::fs::remove_dir_all(&folder).unwrap();
    s.click("File", "File");
    s.click("Close the project", "Close");
    s.wait();
    assert!(!s.sees("renamed") && !s.sees("Project: ") && s.sees("counter = a;"));
}
