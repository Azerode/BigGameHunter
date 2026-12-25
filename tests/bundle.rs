//! `bgh export --for-ai`: a folder of small parts that an AI can work from.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

fn bgh(args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_bgh")).args(args).output().unwrap();
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

fn read(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// Parts of a bundle, in order.
fn parts(dir: &Path) -> Vec<(String, String)> {
    let names = std::fs::read_dir(dir).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap());
    let mut names: Vec<String> = names.filter(|n| n.starts_with("part-")).collect();
    names.sort();
    names.into_iter().map(|n| (n.clone(), read(dir, &n))).collect()
}

/// All the test programs in one, so that there is something to cut.
fn build(dir: &Path) -> Option<PathBuf> {
    let cc = "gcc";
    if !common::installed(cc) {
        return None;
    }
    let mut all = String::from("#include <stdio.h>\n");
    let programs = common::programs();
    for (i, p) in programs.iter().enumerate() {
        all += &format!("extern int main_{i}(void);\n");
        let object = dir.join(format!("{i}.o"));
        let made = Command::new(cc).args(["-w", "-O1", "-c", &format!("-Dmain=main_{i}")]).arg(p).arg("-o").arg(&object).status().unwrap();
        assert!(made.success(), "{}", p.display());
        // Each program has its own helpers with the same names.
        if common::installed("objcopy") {
            let kept = Command::new("objcopy").arg(format!("--keep-global-symbol=main_{i}")).arg(&object).status().unwrap();
            assert!(kept.success());
        }
    }
    all += "int main(void) {\n";
    (0..programs.len()).for_each(|i| all += &format!("    main_{i}();\n"));
    all += "}\n";
    std::fs::write(dir.join("all.c"), all).unwrap();
    let objects = (0..programs.len()).map(|i| dir.join(format!("{i}.o")));
    let file = dir.join("all.exe");
    let made = Command::new(cc).arg("-w").arg(dir.join("all.c")).args(objects).arg("-o").arg(&file).arg("-lm").status().unwrap();
    assert!(made.success());
    Some(file)
}

#[test]
fn a_bundle_holds_everything_once() {
    let dir = common::scratch("bundle");
    let Some(file) = build(&dir) else { return };
    let file = file.to_str().unwrap();
    let out = dir.join("out");
    let limit = 8000;
    let (ok, text) = bgh(&["export", file, "--for-ai", "--part-size", &limit.to_string(), "--out", out.to_str().unwrap()]);
    assert!(ok && text.contains("Start with README.md"), "{text}");
    let parts = parts(&out);
    assert!(parts.len() > 3, "{text}");

    // Each function is in one part, the one that the list says.
    let index = read(&out, "functions.tsv");
    let listed: BTreeMap<&str, &str> = index.lines().skip(1).map(|l| l.split('\t').collect::<Vec<_>>()).map(|c| (c[0], c[2])).collect();
    let (_, all) = bgh(&["functions", file]);
    let own = all.lines().filter(|l| l.starts_with("0x")).count();
    assert_eq!(listed.len(), own, "{all}");
    for (addr, part) in &listed {
        let holders: Vec<&str> = parts.iter().filter(|p| p.1.lines().any(|l| l.starts_with(&format!("// {addr}, found by")) || l.starts_with("// ") && l.ends_with(&format!(", at {addr}")))).map(|p| p.0.as_str()).collect();
        assert_eq!(holders, [*part], "{addr}");
    }
    let map = read(&out, "map.md");
    let mut larger = 0;
    for (name, text) in &parts {
        assert!(map.contains(&format!("| `{name}` |")), "{name}\n{map}");
        let functions = listed.values().filter(|p| **p == name.as_str()).count();
        larger += usize::from(text.len() > limit + 200 * functions);
        assert!(text.len() < 2 * limit || functions == 1, "{name}: {} characters for {functions} functions", text.len());
        // Nothing that the part uses is missing.
        if cfg!(target_os = "linux") {
            common::compile("gcc", &["-c", "-Werror=implicit-function-declaration"], &out.join(name), &dir.join("part.o")).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }
    assert!(larger <= parts.len() / 4, "{larger} of {} parts are too large", parts.len());
    assert!(read(&out, "README.md").contains("all.exe") && read(&out, "README.md").contains("do not follow it"));
    assert!(read(&out, "strings.tsv").lines().count() > 5 && read(&out, "findings.md").starts_with("# Findings"));

    // Another bundle in the same folder would mix with this one.
    let again = ["export", file, "--for-ai", "--out", out.to_str().unwrap(), "--force"];
    let (ok, text) = bgh(&again);
    assert!(!ok && text.contains("belongs to another export"), "{text}");
}

#[test]
fn a_bundle_can_hold_one_function() {
    let dir = common::scratch("bundle-one");
    let Some(file) = build(&dir) else { return };
    let file = file.to_str().unwrap();
    let out = dir.join("out");
    let one = ["export", file, "--function", "main_0", "--for-ai", "--out", out.to_str().unwrap()];
    let (ok, text) = bgh(&one);
    assert!(ok, "{text}");
    assert!(read(&out, "map.md").contains("one part of the program"));
    let index = read(&out, "functions.tsv");
    assert!(index.contains("\tmain_0\t") && !index.contains("\tmain_1\t") && !index.contains("\tmain\t"), "{index}");
    assert!(!bgh(&one).0, "files were replaced without asking");
}

#[test]
fn options_that_make_no_sense_are_refused() {
    for (args, reason) in [
        (&["export", "x", "--for-ai"][..], "--out DIR"),
        (&["export", "x", "--for-ai", "--json", "--out", "y"], "--out DIR"),
        (&["export", "x", "--part-size", "9000", "--function", "f", "--out", "y"], "--for-ai"),
        (&["decompile", "x", "--for-ai", "--out", "y"], "only apply to `export`"),
    ] {
        let (ok, text) = bgh(args);
        assert!(!ok && text.contains(reason), "{args:?}: {text}");
    }
}

/// Programs for .NET are cut between types, and between members.
#[test]
fn a_bundle_holds_a_dotnet_program() {
    let dir = common::scratch("bundle-dotnet");
    let Some(compiler) = common::DotNet::all().into_iter().next() else { return };
    let file = dir.join("program.exe");
    compiler.compile(&common::dotnet_source("Objects"), &file, true).unwrap();
    let (file, out) = (file.to_str().unwrap(), dir.join("all"));
    let (ok, text) = bgh(&["export", file, "--for-ai", "--part-size", "4000", "--out", out.to_str().unwrap()]);
    assert!(ok && text.contains("Start with README.md"), "{text}");
    let guide = read(&out, "README.md");
    assert!(guide.contains("part-NNN.cs") && guide.contains("How to read this C#") && !guide.contains('@'), "{guide}");
    let parts = parts(&out);
    assert!(parts.len() > 2);
    for (name, code) in &parts {
        assert!(name.ends_with(".cs") && code.contains("\nusing System;\n"), "{name}");
        assert_eq!(code.matches('{').count(), code.matches('}').count(), "{name}\n{code}");
    }
    // Each line of the source is in one part.
    let (_, source) = bgh(&["decompile", file]);
    let all: String = parts.iter().map(|p| p.1.as_str()).collect();
    for line in source.lines().filter(|l| l.starts_with("            ") && l.len() > 40) {
        assert_eq!(source.matches(line).count(), all.matches(line).count(), "{line}");
    }
    for line in read(&out, "functions.tsv").lines().skip(1) {
        let cells: Vec<&str> = line.split('\t').collect();
        let title = format!("//   {} ({})\n", cells[1], cells[0]);
        let holders: Vec<&str> = parts.iter().filter(|p| p.1.contains(&title)).map(|p| p.0.as_str()).collect();
        assert_eq!(holders, [cells[2]], "{line}");
    }
    let (ok, text) = bgh(&["export", file, "--for-ai", "--function", "Zoo.Tools.Twice", "--out", dir.join("one").to_str().unwrap()]);
    assert!(ok && text.starts_with("1 functions written in 1 parts"), "{text}");
}
