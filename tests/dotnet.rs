//! .NET programs: what the commands say about them, and programs that do the
//! same once decompiled and compiled again.

mod common;

use common::DotNet;
use std::path::{Path, PathBuf};
use std::process::Command;

fn bgh(args: &[&str]) -> (bool, String, String) {
    let done = Command::new(env!("CARGO_BIN_EXE_bgh")).args(args).output().unwrap();
    let text = |b: Vec<u8>| String::from_utf8_lossy(&b).into_owned();
    (done.status.success(), text(done.stdout), text(done.stderr))
}

fn build(test: &str, name: &str) -> Option<PathBuf> {
    let compiler = DotNet::all().into_iter().next()?;
    let out = common::scratch(test).join("program.exe");
    compiler.compile(&common::dotnet_source(name), &out, true).unwrap();
    Some(out)
}

/// The programs of the tests, and whether the compiler of Mono knows enough of
/// the language for them.
const PROGRAMS: [(&str, bool); 16] = [
    ("Flow", true),
    ("Jumps", true),
    ("Values", true),
    ("Objects", true),
    ("Unsafe", true),
    ("Lambdas", true),
    ("Sugar", true),
    ("Local", false),
    ("Machines", false),
    ("Made", false),
    ("Modern", false),
    ("Dynamic", false),
    ("Long", false),
    ("Waits", false),
    ("Tuples", false),
    ("Patterns", false),
];

/// How to compile a program.
#[derive(Clone, Copy, Debug)]
struct How {
    release: bool,
    symbols: &'static str,
}

/// Compiles, decompiles, compiles again, and compares what both programs write.
fn round_trip(dir: &Path, compiler: &DotNet, last: &DotNet, name: &str, how: How) -> Result<(), String> {
    let How { release, symbols } = how;
    let dir = dir.join(format!("{name}-{}-{release}-{symbols}", compiler.name));
    std::fs::create_dir_all(&dir).unwrap();
    let (first, second) = (dir.join("first.exe"), dir.join("second.exe"));
    compiler.compile_with(&common::dotnet_source(name), &first, release, symbols)?;
    let expected = DotNet::run(&first);
    if !expected.ends_with("Some(0)") {
        return Err(format!("the test program does not work: {expected}"));
    }
    let (ok, _, error) = bgh(&["decompile", first.to_str().unwrap(), "--out", dir.to_str().unwrap()]);
    let source = dir.join("program.cs");
    let text = std::fs::read_to_string(&source).map_err(|_| error.clone())?;
    // `goto case` is how C# goes from one section of a `switch` to another.
    // C# has no other way to start an outer loop again, as `Jumps` does.
    let allowed = if name == "Jumps" { 2 } else { 0 };
    if !ok || text.matches("goto label").count() > allowed {
        return Err(format!("{error}{} jumps", text.matches("goto label").count()));
    }
    last.compile(&source, &second, release)?;
    let found = DotNet::run(&second);
    if found == expected { Ok(()) } else { Err(format!("expected:\n{expected}\nfound:\n{found}")) }
}

#[test]
fn programs_do_the_same_once_compiled_again() {
    let dir = common::scratch("dotnet-round-trip");
    let compilers = DotNet::all();
    let mut cases = Vec::new();
    for c in &compilers {
        for (name, _) in PROGRAMS.iter().filter(|p| p.1 || !c.is_old()) {
            cases.extend([true, false].map(|release| (c, *name, How { release, symbols: "none" })));
            if !c.is_old() {
                cases.extend([(true, "embedded"), (false, "portable")].map(|(release, symbols)| (c, *name, How { release, symbols })));
            }
        }
    }
    let mut failures = Vec::new();
    for some in cases.chunks(4) {
        std::thread::scope(|s| {
            let started: Vec<_> = some.iter().map(|&(c, n, how)| s.spawn({
                let (dir, last) = (&dir, &compilers[0]);
                move || round_trip(dir, c, last, n, how).map_err(|e| format!("{n}, {}, {how:?}\n{e}", c.name))
            })).collect();
            failures.extend(started.into_iter().filter_map(|t| t.join().unwrap().err()));
        });
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// What a method needs comes with it: the start of a program brings all that
/// the program does.
#[test]
fn a_method_works_alone() {
    let dir = common::scratch("dotnet-alone");
    let Some(compiler) = DotNet::all().into_iter().next() else { return };
    let mut failures = Vec::new();
    for some in PROGRAMS.chunks(4) {
        std::thread::scope(|s| {
            let started: Vec<_> = some.iter().map(|(name, _)| s.spawn({
                let (dir, compiler) = (dir.join(name), &compiler);
                move || {
                    std::fs::create_dir_all(&dir).unwrap();
                    let (first, second) = (dir.join("first.exe"), dir.join("second.exe"));
                    compiler.compile(&common::dotnet_source(name), &first, true)?;
                    let (_, list, _) = bgh(&["functions", first.to_str().unwrap()]);
                    let main = list.split_whitespace().find(|w| *w == "Main" || w.ends_with(".Main")).ok_or("no start")?;
                    let (ok, _, error) = bgh(&["export", first.to_str().unwrap(), "--function", main, "--out", dir.to_str().unwrap()]);
                    if !ok {
                        return Err(error);
                    }
                    compiler.compile(&dir.join("program.cs"), &second, true).map_err(|e| format!("{name}: {e}"))?;
                    if DotNet::run(&first) == DotNet::run(&second) { Ok(()) } else { Err(format!("{name} does something else")) }
                }
            })).collect();
            failures.extend(started.into_iter().filter_map(|t| t.join().unwrap().err()));
        });
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn commands_answer_for_dotnet_programs() {
    let Some(file) = build("dotnet-commands", "Objects") else { return };
    let file = file.to_str().unwrap();
    let (ok, text, _) = bgh(&["identify", file]);
    assert!(ok && text.contains("Language      C# ") && text.contains("Entry point   Zoo.Program.Main"), "{text}");
    let (ok, text, _) = bgh(&["functions", file]);
    assert!(ok && text.contains("Zoo.Animals.Animal.Describe"), "{text}");
    let (ok, text, _) = bgh(&["disasm", file, "--function", "Zoo.Tools.Twice"]);
    assert!(ok && text.contains("call string string::Concat(string, string)") && !text.contains("Main"), "{text}");
    let (ok, text, _) = bgh(&["decompile", file, "--function", "Zoo.Tools.Twice"]);
    assert!(ok && text.contains("public static string Twice(this string ") && !text.contains("Largest"), "{text}");
    let (ok, text, _) = bgh(&["calls", file, "--function", "Zoo.Animals.Animal.get_Name"]);
    assert!(ok && text.contains("called by  Zoo.Animals.Animal.Describe at 0x"), "{text}");
    let (ok, text, _) = bgh(&["search", file, "tweety"]);
    let used = text.lines().any(|l| l.starts_with("string") && l.ends_with("(used by Zoo.Program.Main)"));
    assert!(ok && used && text.lines().any(|l| l.starts_with("line") && l.ends_with("in Zoo.Program.Main)")), "{text}");
    for command in [&["identify", file][..], &["functions", file], &["disasm", file], &["decompile", file], &["calls", file], &["search", file, "a"], &["features", file], &["triggers", file], &["behaviours", file]] {
        let (ok, text, _) = bgh(&[command, &["--json"]].concat());
        assert!(ok && text.starts_with(['{', '[']) && text.trim_end().ends_with(['}', ']']), "{command:?}: {text}");
    }
}

/// Names of what the libraries declare come from a list inside the program.
#[test]
fn sources_have_names_of_the_libraries() {
    let Some(file) = build("dotnet-libraries", "Values") else { return };
    let (ok, text, _) = bgh(&["decompile", file.to_str().unwrap()]);
    assert!(ok && text.contains(".IndexOf(\"b\", StringComparison.OrdinalIgnoreCase)"), "{text}");
}

/// Compilers cut some statements into pieces. The source has the statements.
#[test]
fn sources_read_as_they_were_written() {
    let dir = common::scratch("dotnet-written");
    let Some(compiler) = DotNet::all().into_iter().next() else { return };
    for (name, expected) in [
        ("Lambdas", &["return n * factor + total + calls;", "() => total", "Items.ForEach(x => "][..]),
        ("Machines", &["yield break;", "yield return n * 2;", "await Task.Yield();", "async n =>", ".ConfigureAwait(false)", "using (Resource "]),
        ("Dynamic", &["box.Size += 4;", "box.Opened += ", "if (a > b || a == b)", "if (a != null && a < 100)", "await (dynamic)Task.Delay(1);", "public required string Name { get; init; }"]),
        ("Sugar", &["foreach (DictionaryEntry ", "lock (gate)", "lock (typeof(Program))", "using (new Door(\"one\"))", "using (Key "]),
        ("Made", &[
            "{(n > 3 ? \"many\" : \"few\")}",
            "record Person(string Name, int Age)",
            " with { Age = 31, Town = \"Nice\" }",
            "new { Name = \"x\", Size = 3 }",
            "?.Year}",
            "int.TryParse(s, out int ",
            ".Where(x => x.Odd)",
        ]),
        ("Local", &["foreach (int ", ".Where("]),
        ("Jumps", &["case 1200:", "goto case 2;", "catch (InvalidOperationException "]),
        ("Long", &["switch (", "case \"red\":", "await foreach (int ", "is Circle "]),
        ("Waits", &["throw;", "yield break;", "await using (", " when (", "finally\n"]),
        ("Tuples", &[
            "(int min, int max) = Shop.Limits(all);",
            "(a[i], a[j]) = (a[j], a[i]);",
            "foreach ((string text, int num) in d)",
            "public List<(string key, double value)> rows",
            "p => p.at > 0",
            ".Limits(all).max",
        ]),
        ("Patterns", &[" is int num", " is Circle ", " Largest<T>(T a, T b) where T : IComparable<T>", "T Choose<K>(K x, K y) where K : T"]),
    ] {
        for release in [true, false] {
            let program = dir.join(format!("{name}-{release}.exe"));
            compiler.compile(&common::dotnet_source(name), &program, release).unwrap();
            let (ok, text, _) = bgh(&["decompile", program.to_str().unwrap()]);
            assert!(ok);
            for e in expected {
                assert!(text.contains(e), "{name}, optimised: {release}: no `{e}` in\n{text}");
            }
            // Names that only compilers can give, and the methods of machines.
            for hidden in ["<>", "DisplayClass", "MoveNextAsync", "__builder", "b__"] {
                assert!(!text.contains(hidden), "{name}, optimised: {release}: `{hidden}` in\n{text}");
            }
        }
    }
}

/// The methods under a title, until the next empty line.
fn under<'a>(text: &'a str, title: &str) -> Vec<&'a str> {
    text.split("\n\n").find(|p| p.starts_with(title)).map_or(Vec::new(), |p| p.lines().skip(1).collect())
}

#[test]
fn features_and_behaviours_are_found() {
    let dir = common::scratch("dotnet-features");
    for c in DotNet::all() {
        let file = dir.join(format!("{}.exe", c.name));
        c.compile(&common::dotnet_source("Features"), &file, true).unwrap();
        let (_, text, _) = bgh(&["features", file.to_str().unwrap()]);
        for (feature, methods) in [
            ("Files and folders", &["Notes.Load", "Notes.Save", "Program.Lock"][..]),
            ("Network", &["Program.Update", "Program.Talk"]),
            ("Cryptography", &["Hasher.Mix", "Program.Lock"]),
            ("Settings and registry", &["Program.Install"]),
            ("Processes", &["Program.Update", "Program.Talk"]),
            ("Threads", &["Program.Keys", "Program.Alone"]),
            ("Search by pattern", &["Notes.Load"]),
        ] {
            let found = under(&text, feature);
            for m in methods {
                assert!(found.iter().any(|l| l.ends_with(&format!(" {m}"))), "{}: no {m} in {feature}\n{text}", c.name);
            }
        }
        let (_, text, _) = bgh(&["behaviours", file.to_str().unwrap()]);
        for (behaviour, methods) in [
            ("Starts with the system", &["Program.Install"][..]),
            ("Downloads and runs", &["Program.Update"]),
            ("Makes code in memory", &["Program.Hidden", "Program.Room"]),
            ("Watches the keyboard", &["Program.Keys"]),
            ("Encrypts many files", &["Program.Lock"]),
            ("Gives commands to somebody else", &["Program.Talk"]),
            ("Hides its files", &["Program.Talk"]),
        ] {
            let found: Vec<&str> = under(&text, behaviour).into_iter().filter(|l| l.starts_with("  0x")).filter_map(|l| l.split_whitespace().nth(1)).collect();
            assert_eq!(found, methods, "{}: {behaviour}\n{text}", c.name);
        }
        for trace in ["http://updates.example.com/new.exe   (Program.Update)", "control.example.net   (Program.Talk)", "port 4444   (Program.Talk)", "Global\\only-me   (Program.Alone)", "/etc/notes.conf   (Notes..ctor, Notes.Load, Notes.Save)"] {
            assert!(text.contains(trace), "{}: no {trace} in\n{text}", c.name);
        }
    }
}

#[test]
fn triggers_are_found() {
    let dir = common::scratch("dotnet-triggers");
    for c in DotNet::all() {
        let file = dir.join(format!("{}.exe", c.name));
        c.compile_window(&file).unwrap();
        let (_, text, _) = bgh(&["triggers", file.to_str().unwrap()]);
        let lines: Vec<&str> = text.lines().collect();
        for (id, title, method) in [
            ("menu-MainForm.open", "File > Open... (Ctrl+O)", "Notes.MainForm.OnOpen"),
            ("menu-MainForm.save", "File > Save (Ctrl+S)", "Notes.MainForm.OnSave"),
            ("menu-MainForm.Exit", "File > Exit", "Notes.MainForm.InitializeComponent"),
            ("event-MainForm.Load", "Load", "Notes.MainForm.OnLoaded"),
            ("event-MainForm.More-more.Click", "Button \"More & more\", Click", "Notes.MainForm..ctor, calls Notes.MainForm.Read"),
            ("event-MainForm.clock.Tick", "Timer clock, Tick", "Notes.MainForm.OnTick"),
            ("event-MainForm.text.TextChanged", "TextBox text, TextChanged", "Notes.MainForm.OnText"),
            ("web-post-version", "POST /version", "Notes.Program.Main, calls Notes.Program.Version"),
            ("web-Notes.All", "GET /api/Notes", "Notes.NotesController.All"),
            ("web-Notes.One", "GET /api/Notes/{id}", "Notes.NotesController.One"),
        ] {
            let at = lines.iter().position(|l| l.split_whitespace().next() == Some(id) && l.ends_with(&format!(" {title}")));
            assert!(at.is_some_and(|i| lines[i + 1].ends_with(&format!(" in {method}"))), "{}: {id}\n{text}", c.name);
        }
        assert!(text.contains("window Notes.MainForm \"My notes\"") && !text.contains("Help"), "{text}");
        same_lines(&windows(&file), include_str!("dotnet/Window.txt"));
        // The item of a menu alone, with only what it needs.
        let (ok, source, error) = bgh(&["export", file.to_str().unwrap(), "--trigger", "menu-MainForm.open"]);
        assert!(ok && ["void OnOpen(", "void Read(", "string Name = ", "TextBox text;"].iter().all(|t| source.contains(t)), "{source}{error}");
        assert!(["void Write(", "InitializeComponent", "NotesController", "Button go"].iter().all(|t| !source.contains(t)), "{source}");
        let (_, source, _) = bgh(&["export", file.to_str().unwrap(), "--trigger", "menu-MainForm.open", "--depth", "0"]);
        assert!(source.contains("void Read()\n        {\n            throw null;"), "{source}");
        // Two answers for one button.
        let go = lines.iter().position(|l| l.contains("Button \"Go\", Click")).unwrap();
        assert!(lines[go + 1].contains("0x") && lines[go + 2].contains("0x"), "{text}");
    }
}

/// What `bgh forms` shows of the windows of a program.
fn windows(file: &Path) -> String {
    let (_, text, _) = bgh(&["forms", file.to_str().unwrap()]);
    // The first page has the names of the windows.
    text.split_once("\n\n").unwrap_or_else(|| panic!("{text}")).1.to_string()
}

fn same_lines(found: &str, expected: &str) {
    assert!(found.lines().eq(expected.lines()), "{found}");
}

/// The description of a window that is in a file: its elements, and what
/// answers their events.
#[test]
fn windows_in_files_are_shown() {
    let dir = common::scratch("dotnet-markup");
    for c in DotNet::all() {
        let file = c.compile_markup(&dir).unwrap();
        same_lines(&windows(&file), include_str!("dotnet/Markup.txt"));
        let (_, text, _) = bgh(&["triggers", file.to_str().unwrap()]);
        for line in ["  menu-MainWindow.Open     File > Open", "  event-MainWindow.more.Click Button more, Click"] {
            assert!(text.lines().any(|l| l == line), "{}: {line}\n{text}", c.name);
        }
    }
}

/// A method that waits is in a machine that the compiler made. What it does is
/// still said of the method.
#[test]
fn pieces_of_a_method_belong_to_it() {
    let Some(file) = build("dotnet-pieces", "Machines") else { return };
    let file = file.to_str().unwrap();
    let (_, text, _) = bgh(&["calls", file, "--function", "Program.Endless"]);
    assert!(text.contains("called by  Program.Main at 0x"), "{text}");
    let (_, text, _) = bgh(&["search", file, "end"]);
    assert!(text.lines().any(|l| l.starts_with("string") && l.ends_with("\"end\"  (used by Program.Files)")), "{text}");
}

/// Symbols give their names back to the local variables.
#[test]
fn symbols_name_the_variables() {
    let dir = common::scratch("dotnet-symbols");
    let Some(compiler) = DotNet::all().into_iter().next() else { return };
    let source = common::dotnet_source("Flow");
    let names = ["int steps = 0;", "bool prime = true;", "List<int> found = new List<int>();"];
    for symbols in ["none", "portable", "embedded"] {
        let program = dir.join(format!("{symbols}.exe"));
        compiler.compile_with(&source, &program, true, symbols).unwrap();
        let (ok, text, _) = bgh(&["decompile", program.to_str().unwrap()]);
        assert!(ok);
        for n in names {
            assert_eq!(text.contains(n), symbols != "none", "{symbols}: `{n}` in\n{text}");
        }
        let (_, text, _) = bgh(&["identify", program.to_str().unwrap()]);
        let expected = if symbols == "none" { "Symbols       none" } else { "Symbols       names of the local variables" };
        assert!(text.contains(expected), "{text}");
    }
    // Those of another program are not used.
    let (program, other) = (dir.join("none.exe"), dir.join("portable.pdb"));
    let (ok, _, error) = bgh(&["decompile", program.to_str().unwrap(), "--symbols", other.to_str().unwrap()]);
    assert!(!ok && error.contains("belong to another program"), "{error}");
}

/// A project that gives another name to all that has one, with a comment on
/// each.
fn all_renamed(program: &Path) -> bgh::project::Project {
    use bgh::dotnet::{given::Item, Assembly};
    let bytes = std::fs::read(program).unwrap();
    let image = bgh::image::Image::load(&bytes).unwrap();
    let a = Assembly::load(&image).unwrap();
    let mut project = bgh::project::Project::new(&bytes);
    let word = |n: &str| n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    for item in a.items() {
        let (at, name) = (a.item_address(item), a.item_name(item));
        if !word(name) || a.part_of(item) != item {
            continue;
        }
        let list = match item {
            Item::Type(_) => &mut project.types,
            Item::Method(_) => &mut project.functions,
            _ => &mut project.variables,
        };
        list.insert(at, format!("{name}Zq"));
        project.comments.insert(at, format!("Here is {name}."));
    }
    for (at, names) in bgh::packs::managed(&a).0.write(&a, None).locals {
        project.locals.insert(at, names.into_iter().filter(|n| word(n)).map(|n| (n.clone(), format!("{n}Zq"))).collect());
    }
    project
}

/// Every name of a program can change, and it still does the same.
#[test]
fn names_can_change() {
    let dir = common::scratch("dotnet-names");
    let Some(compiler) = DotNet::all().into_iter().next() else { return };
    let mut failures = Vec::new();
    for some in PROGRAMS.chunks(4) {
        std::thread::scope(|s| {
            let started: Vec<_> = some.iter().map(|(name, _)| s.spawn({
                let (dir, compiler) = (dir.join(name), &compiler);
                move || {
                    std::fs::create_dir_all(&dir).unwrap();
                    let (first, second) = (dir.join("first.exe"), dir.join("second.exe"));
                    compiler.compile(&common::dotnet_source(name), &first, true)?;
                    let project = all_renamed(&first);
                    std::fs::write(dir.join("names.txt"), project.write()).unwrap();
                    let (ok, _, error) = bgh(&["decompile", first.to_str().unwrap(), "--project", dir.join("names.txt").to_str().unwrap(), "--out", dir.to_str().unwrap()]);
                    std::fs::write(dir.join("warnings.txt"), &error).unwrap();
                    if !ok {
                        return Err(error);
                    }
                    let text = std::fs::read_to_string(dir.join("program.cs")).unwrap();
                    if text.matches("Zq").count() < 20 || text.matches("// Here is ").count() < 10 {
                        return Err(format!("{name}: few names changed"));
                    }
                    compiler.compile(&dir.join("program.cs"), &second, true).map_err(|e| format!("{name}: {e}"))?;
                    // Some programs write their names.
                    let (expected, found) = (DotNet::run(&first), DotNet::run(&second).replace("Zq", ""));
                    if expected == found { Ok(()) } else { Err(format!("{name}, expected:\n{expected}\nfound:\n{found}")) }
                }
            })).collect();
            failures.extend(started.into_iter().filter_map(|t| t.join().unwrap().err()));
        });
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// Data as `inflate` accepts it, although nothing is smaller.
fn stored(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let count = data.chunks(0xffff).count();
    for (i, c) in data.chunks(0xffff).enumerate() {
        out.push(u8::from(i + 1 == count));
        out.extend((c.len() as u16).to_le_bytes());
        out.extend((!(c.len() as u16)).to_le_bytes());
        out.extend(c);
    }
    out
}

/// A program published as one file, as .NET 6 and later write it.
fn one_file(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    const MARK: &str = "8b1202b96a612038727b930214d7a03213f5b9e6efae3318ee3b2dce24b36aae";
    let mut out = b"\x7fELF".to_vec();
    out.resize(64, 0);
    let place = out.len();
    out.extend([0; 8]);
    out.extend((0..32).map(|i| u8::from_str_radix(&MARK[2 * i..2 * i + 2], 16).unwrap()));
    let mut list = Vec::new();
    for n in [6u32, 0, files.len() as u32] {
        list.extend(n.to_le_bytes());
    }
    list.extend(b"\x04test");
    list.extend([0; 40]);
    for (name, bytes) in files {
        let small = stored(bytes);
        for n in [out.len(), bytes.len(), small.len()] {
            list.extend((n as u64).to_le_bytes());
        }
        list.extend([1, name.len() as u8]);
        list.extend(name.as_bytes());
        out.extend(small);
    }
    let at = out.len() as u64;
    out[place..place + 8].copy_from_slice(&at.to_le_bytes());
    out.extend(list);
    out
}

#[test]
fn a_program_can_be_one_file() {
    let Some(program) = build("dotnet-one-file", "Sugar") else { return };
    let dir = program.parent().unwrap();
    let other = dir.join("other.dll");
    DotNet::all()[0].compile(&common::dotnet_source("Flow"), &other, true).unwrap();
    let read = |p: &Path| std::fs::read(p).unwrap();
    let all = [("other.dll", read(&other)), ("app.dll", read(&program)), ("app.runtimeconfig.json", b"{}".to_vec())];
    let packed = dir.join("packed");
    std::fs::write(&packed, one_file(&all)).unwrap();
    let source = |file: &Path, more: &[&str]| {
        let (ok, text, error) = bgh(&[&["decompile", file.to_str().unwrap()], more].concat());
        assert!(ok, "{error}");
        text
    };
    assert_eq!(source(&packed, &[]), source(&program, &[]));
    assert_eq!(source(&packed, &["--inside", "other"]), source(&other, &[]));
    let (_, text, _) = bgh(&["identify", packed.to_str().unwrap()]);
    assert!(text.contains("contains 2 libraries: other.dll, app.dll"), "{text}");
    let (ok, _, error) = bgh(&["identify", packed.to_str().unwrap(), "--inside", "absent"]);
    assert!(!ok && error.contains("no library `absent` is inside"), "{error}");
    let (ok, _, error) = bgh(&["identify", program.to_str().unwrap(), "--inside", "app"]);
    assert!(!ok && error.contains("this is not one"), "{error}");
    // Without a list of files, a program only starts the library next to it.
    let mut host = one_file(&[]);
    host[64..72].fill(0);
    std::fs::write(dir.join("other"), host).unwrap();
    assert_eq!(source(&dir.join("other"), &[]), source(&other, &[]));
}

#[test]
fn scrambled_names_are_told() {
    let Some(compiler) = DotNet::all().into_iter().next() else { return };
    let dir = common::scratch("dotnet-scrambled");
    let short: String = ('a'..='l').map(|c| format!("class {c} {{ public int {c}1 = 1; }}\n")).collect();
    let main = "class Program { static void Main() { System.Console.WriteLine(1); } }\n";
    let marked = format!("class ConfusedByAttribute : System.Attribute {{ }}\n{main}");
    for (source, told) in [(main.to_string(), None), (format!("{short}{main}"), Some("12 of 13 types")), (marked, Some("ConfuserEx"))] {
        let (file, out) = (dir.join("Program.cs"), dir.join("program.exe"));
        std::fs::write(&file, &source).unwrap();
        compiler.compile(&file, &out, true).unwrap();
        let (ok, text, _) = bgh(&["identify", out.to_str().unwrap()]);
        assert!(ok && text.contains("Names  ") == told.is_some() && told.is_none_or(|t| text.contains(t)), "{text}");
        let (_, _, warnings) = bgh(&["functions", out.to_str().unwrap()]);
        assert!(warnings.contains("were scrambled") == told.is_some(), "{warnings}");
    }
}
