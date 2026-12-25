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
const PROGRAMS: [(&str, bool); 10] = [
    ("Flow", true),
    ("Values", true),
    ("Objects", true),
    ("Unsafe", true),
    ("Lambdas", true),
    ("Sugar", true),
    ("Local", false),
    ("Machines", false),
    ("Made", false),
    ("Modern", false),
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
    if !ok || text.contains("goto ") {
        return Err(format!("{error}{} jumps", text.matches("goto ").count()));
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
    for command in [&["identify", file][..], &["functions", file], &["disasm", file], &["decompile", file], &["calls", file], &["search", file, "a"]] {
        let (ok, text, _) = bgh(&[command, &["--json"]].concat());
        assert!(ok && text.starts_with(['{', '[']) && text.trim_end().ends_with(['}', ']']), "{command:?}: {text}");
    }
    for command in ["features", "triggers", "behaviours"] {
        let (ok, _, error) = bgh(&[command, file]);
        assert!(!ok && error.contains("does not work on .NET programs yet"), "{command}: {error}");
    }
}

/// Names of what the libraries declare come from a list inside the program.
#[test]
fn sources_have_names_of_the_libraries() {
    let Some(file) = build("dotnet-names", "Values") else { return };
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
