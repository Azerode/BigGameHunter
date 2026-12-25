//! Links between lines of C and machine code, and what is built on them:
//! comments inside functions, calls and search.

mod common;

use bgh::decompile::{decompile, Output};
use bgh::image::Image;
use bgh::model::Program;
use bgh::project::Project;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

fn bgh(args: &[&str]) -> (bool, String, String) {
    let done = Command::new(env!("CARGO_BIN_EXE_bgh")).args(args).output().unwrap();
    let text = |b: Vec<u8>| String::from_utf8_lossy(&b).into_owned();
    (done.status.success(), text(done.stdout), text(done.stderr))
}

/// Compilers of this machine, with an option.
fn compilers() -> Vec<(&'static str, &'static str)> {
    let native = common::compiler();
    let mut out: Vec<_> = native.into_iter().map(|c| (c, "-g0")).collect();
    out.extend(native.filter(|c| common::makes_x86(c)).map(|c| (c, "-m32")));
    let others = ["x86_64-w64-mingw32-gcc", "i686-w64-mingw32-gcc", "aarch64-linux-gnu-gcc"];
    out.extend(others.into_iter().filter(|c| common::installed(c)).map(|c| (c, "-g0")));
    out
}

fn build(test: &str, cc: &str, program: &str, flags: &[&str]) -> PathBuf {
    let out = common::scratch(test).join("program.exe");
    let all = common::programs().into_iter().chain(common::records());
    let source = all.into_iter().find(|p| p.ends_with(program)).unwrap();
    common::compile(cc, flags, &source, &out).unwrap();
    out
}

fn read(file: &Path, project: &[String]) -> (Program, Output) {
    let bytes = std::fs::read(file).unwrap();
    let mut decisions = Project::new(&bytes);
    project.iter().for_each(|l| decisions.set(l).unwrap());
    let program = Program::with_project(Image::load(&bytes).unwrap(), Vec::new(), decisions);
    let output = decompile(&program, None);
    (program, output)
}

/// Lines of functions, with the number and the addresses of each.
fn lines(output: &Output) -> Vec<(usize, &str, &[u64])> {
    let file = output.files.iter().find(|f| f.name == "program.c").unwrap();
    assert!(!file.text.contains(|c| ['\u{1}', '\u{2}'].contains(&c)), "a mark was left in the C");
    let links: BTreeMap<usize, &[u64]> = file.links.iter().map(|l| (l.line, &l.addresses[..])).collect();
    let mut inside = false;
    let mut out = Vec::new();
    for (i, line) in file.text.lines().enumerate() {
        match line {
            "{" => inside = true,
            "}" => inside = false,
            _ if inside => out.push((i + 1, line, links.get(&(i + 1)).copied().unwrap_or_default())),
            _ => {}
        }
    }
    out
}

/// Words of a line outside its strings.
fn words(line: &str) -> BTreeSet<&str> {
    let code = line.split('"').step_by(2);
    code.flat_map(|c| c.split(|c: char| !c.is_alphanumeric() && c != '_')).filter(|w| !w.is_empty()).collect()
}

#[test]
fn each_line_leads_to_its_instructions() {
    for (i, (cc, target)) in compilers().into_iter().enumerate() {
        for (program, level) in [("calls.c", "-O0"), ("patterns.c", "-O2"), ("switches.c", "-O1"), ("numbers.c", "-O2")] {
            let place = format!("{cc} {target} {program} {level}");
            let file = build(&format!("links{i}"), cc, program, &[level, target]);
            let (program, output) = read(&file, &[]);
            let (mut statements, mut alone) = (0, Vec::new());
            for (number, line, addresses) in lines(&output) {
                let code = |a: &u64| program.functions.values().find_map(|f| f.code.get(a));
                let instructions: Vec<_> = addresses.iter().map(|a| code(a).unwrap_or_else(|| panic!("{place}: nothing at 0x{a:x}"))).collect();
                // Each call of the program's own functions comes from an instruction that leads there.
                for c in output.calls.iter().filter(|c| addresses.contains(&c.site)) {
                    assert!(words(line).contains(c.name.as_str()) || c.to.is_none(), "{place}: line {number} `{line}` does not call {}", c.name);
                }
                for f in program.own_functions().filter(|f| line.contains(&format!("{}(", f.name)) && words(line).contains(f.name.as_str())) {
                    let leads = instructions.iter().any(|i| i.target().is_some_and(|t| t == f.addr || program.behind(t) == Some(f.addr)));
                    assert!(leads, "{place}: line {number} `{line}` has no instruction that calls {}", f.name);
                }
                let statement = line.ends_with(';') && (line.contains(" = ") || line.contains("return ") || line.ends_with(");"));
                // Two paths that meet can need a copy that is no instruction.
                let copy = line.split_once(" = ").is_some_and(|(_, v)| v.trim_end_matches(';').chars().all(|c| c.is_alphanumeric()) && !v.starts_with(|c: char| c.is_ascii_digit()));
                let declaration = line.trim_start().starts_with("void (*");
                if statement && !copy && !declaration {
                    statements += 1;
                    alone.extend(addresses.is_empty().then_some(line));
                }
            }
            assert!(statements > 20, "{place}: only {statements} statements");
            assert!(alone.len() * 50 <= statements, "{place}: {} of {statements} statements have no instruction: {alone:#?}", alone.len());
        }
    }
}

/// The compiler wrote which line of the source each instruction comes from.
/// Functions and variables of a line of C must be on these lines.
#[test]
fn lines_agree_with_the_compiler() {
    if cfg!(windows) || !common::installed("addr2line") {
        eprintln!("skipped: no addr2line");
        return;
    }
    let Some(cc) = common::compiler() else { return };
    let file = build("links-source", cc, "lists.c", &["-O0", "-g", "-no-pie"]);
    let source: Vec<String> = std::fs::read_to_string(&common::records()[0]).unwrap().lines().map(str::to_string).collect();
    let (_, output) = read(&file, &[]);
    let names = ["push", "total", "positive", "malloc", "printf", "head", "table", "calls", "strcpy", "count", "item", "next", "check", "value"];
    let mut compared = 0;
    for (number, line, addresses) in lines(&output).into_iter().filter(|l| !l.2.is_empty()) {
        let list: Vec<String> = addresses.iter().map(|a| format!("0x{a:x}")).collect();
        let done = Command::new("addr2line").arg("-e").arg(&file).args(&list).output().unwrap();
        let places = String::from_utf8(done.stdout).unwrap();
        let number_of = |l: &str| l.rsplit_once(':')?.1.split(' ').next()?.parse::<usize>().ok();
        let origin: String = places.lines().filter_map(|l| source.get(number_of(l)? - 1).map(|s| format!("{s}\n"))).collect();
        for name in names.iter().filter(|n| words(line).contains(**n)) {
            assert!(origin.contains(name), "line {number} `{line}` comes from:\n{origin}");
            compared += 1;
        }
    }
    assert!(compared > 20, "only {compared} names were compared");
}

#[test]
fn comments_go_inside_functions() {
    for (i, (cc, target)) in compilers().into_iter().enumerate() {
        let file = build(&format!("links-comments{i}"), cc, "lists.c", &["-O1", target, "-fno-inline", "-s"]);
        let (_, output) = read(&file, &[]);
        let call = output.calls.iter().find(|c| c.name == "printf" || c.name.ends_with("printf")).unwrap_or_else(|| panic!("{cc} {target}: no printf"));
        let (_, output) = read(&file, &[format!("comment 0x{:x} The result.", call.site)]);
        assert!(output.refused.is_empty(), "{:?}", output.refused);
        let lines = lines(&output);
        let at = lines.iter().position(|l| l.1.trim() == "// The result.").unwrap_or_else(|| panic!("{cc} {target}: no comment"));
        assert!(lines[at + 1].2.contains(&call.site), "{cc} {target}: the comment is above `{}`", lines[at + 1].1);
    }
}

#[test]
fn commands_show_the_links() {
    let Some(cc) = common::compiler() else { return };
    let file = build("links-commands", cc, "lists.c", &["-O1", "-fno-inline"]);
    let path = file.to_str().unwrap();

    let (ok, text, error) = bgh(&["calls", path]);
    assert!(ok, "{error}");
    let part = |name: &str| text.split("\n\n").find(|p| p.starts_with(&format!("{name}, at 0x"))).unwrap_or_else(|| panic!("no {name} in {text}")).to_string();
    let push = part("push");
    assert!(push.contains("calls      malloc at 0x") && push.contains("called by  main at 0x"), "{text}");
    // `main` calls it twice.
    assert!(push.lines().last().unwrap().matches("0x").count() == 2, "{text}");
    let (_, one, _) = bgh(&["calls", path, "--function", "push"]);
    assert_eq!(one.trim_end(), push);
    let (ok, json, _) = bgh(&["calls", path, "--json"]);
    assert!(ok && json.contains("\"called_by\""), "{json}");

    let (ok, text, error) = bgh(&["search", path, "TOTAL"]);
    assert!(ok, "{error}");
    assert!(text.lines().any(|l| l.starts_with("function") && l.contains("total  (used by main)")), "{text}");
    assert!(text.lines().any(|l| l.starts_with("line") && l.contains("total(") && l.contains("in main)")), "{text}");
    let (_, text, _) = bgh(&["search", path, "%.2f"]);
    assert!(text.lines().any(|l| l.starts_with("string") && l.contains("(used by main)")), "{text}");
    let (ok, text, _) = bgh(&["search", path, "nowhere to be found"]);
    assert!(ok && text.contains("nothing contains"), "{text}");
    let (ok, text, _) = bgh(&["search", path, "malloc", "--json"]);
    assert!(ok && text.contains("\"kind\": \"line\""), "{text}");
    for wrong in [&["search", path][..], &["search", path, ""], &["functions", path, "--asm"]] {
        assert!(!bgh(wrong).0, "{wrong:?} was accepted");
    }

    let (ok, text, _) = bgh(&["decompile", path, "--asm"]);
    let lines: Vec<&str> = text.lines().collect();
    let at = lines.iter().position(|l| l.contains("malloc(") && l.starts_with(' ')).unwrap();
    let under: Vec<&&str> = lines[at + 1..].iter().take_while(|l| l.trim_start().starts_with("//   0x")).collect();
    assert!(ok && under.iter().any(|l| l.contains(" call") || l.contains(" bl ")), "{text}");
    let (ok, text, _) = bgh(&["decompile", path, "--json"]);
    assert!(ok && text.contains("\"addresses\": ["), "{text}");
}
