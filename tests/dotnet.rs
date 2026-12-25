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

/// Compiles, decompiles, compiles again, and compares what both programs write.
fn round_trip(dir: &Path, compiler: &DotNet, last: &DotNet, name: &str, release: bool) -> Result<(), String> {
    let dir = dir.join(format!("{name}-{}-{release}", compiler.name));
    std::fs::create_dir_all(&dir).unwrap();
    let (first, second) = (dir.join("first.exe"), dir.join("second.exe"));
    compiler.compile(&common::dotnet_source(name), &first, release)?;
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
    let names = ["Flow", "Values", "Objects", "Unsafe"];
    let cases: Vec<_> = compilers.iter().flat_map(|c| names.iter().flat_map(move |n| [true, false].map(|release| (c, *n, release)))).collect();
    let mut failures = Vec::new();
    for some in cases.chunks(4) {
        std::thread::scope(|s| {
            let started: Vec<_> = some.iter().map(|&(c, n, release)| s.spawn({
                let (dir, last) = (&dir, &compilers[0]);
                move || round_trip(dir, c, last, n, release).map_err(|e| format!("{n}, {}, optimised: {release}\n{e}", c.name))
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
