//! The classes of C++ programs, compared with their source.

mod common;

use common::{compile, compile_visual, installed, makes_visual, scratch};
use std::path::{Path, PathBuf};
use std::process::Command;

const PROCESSORS: [[&str; 2]; 3] = [["x86_64", "i386:x86-64"], ["i686", "i386"], ["aarch64", "arm64"]];

fn source() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/classes/shapes.cpp")
}

fn bgh(args: &[&str], file: &Path) -> String {
    let done = Command::new(env!("CARGO_BIN_EXE_bgh")).arg(args[0]).arg(file).args(&args[1..]).output().unwrap();
    assert!(done.status.success(), "{}: {}", file.display(), String::from_utf8_lossy(&done.stderr));
    String::from_utf8(done.stdout).unwrap()
}

/// Compilers of C++ in the way of GCC, the last one for Windows. On Windows, Clang
/// has the other way.
fn compilers() -> impl Iterator<Item = &'static str> {
    ["g++", "clang++", "x86_64-w64-mingw32-g++"].into_iter().filter(|c| installed(c) && (!cfg!(windows) || *c == "g++"))
}

/// Compiles the program in every way that works here, without its symbols.
fn builds(dir: &Path, flags: &[&str]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for (compiler, optimise) in compilers().flat_map(|c| [(c, "-O0"), (c, "-O2")]) {
        let file = dir.join(format!("{compiler}{optimise}.exe"));
        compile(compiler, &[flags, &[optimise, "-s"]].concat(), &source(), &file).unwrap();
        out.push(file);
    }
    for (processor, optimise) in PROCESSORS.into_iter().filter(|_| makes_visual()).flat_map(|p| [(p, "-O0"), (p, "-O2")]) {
        let file = dir.join(format!("{}{optimise}.exe", processor[0]));
        compile_visual(processor, &[flags, &[optimise]].concat(), &source(), &file).unwrap();
        out.push(file);
    }
    out
}

/// The page of a class.
fn page<'a>(all: &'a str, class: &str) -> &'a str {
    let start = all.find(&format!("\nclass {class}")).unwrap_or_else(|| panic!("{class} is not in\n{all}")) + 1;
    all[start..].split("\n\n").next().unwrap()
}

#[test]
fn hierarchies_are_those_of_the_source() {
    const HIERARCHY: &[&str] = &[
        "    Device",
        "        Input",
        "            Terminal",
        "        Output",
        "            Terminal",
        "    Printer",
        "        Square",
        "    draw::Shape",
        "        Square",
        "        draw::Circle",
    ];
    for file in builds(&scratch("classes"), &[]) {
        let all = bgh(&["classes"], &file);
        // Compilers can use an object without its table when they see its class.
        let hierarchy: Vec<&str> = all.split("\n\n").next().unwrap().lines().skip(1).filter(|l| !l.contains("Box<")).collect();
        assert_eq!(hierarchy, HIERARCHY, "{}", file.display());

        let square = page(&all, "Square");
        let printer = if file.display().to_string().contains("i686") { 8 } else { 16 };
        let expected = [
            format!("class Square : draw::Shape, private Printer (at +{printer})\n"),
            "    Creates it: Square_constructor\n".into(),
            "Destroys it and gives its memory back: Square_delete\n".into(),
            ", replaces that of draw::Shape: Square_delete\n".into(),
            ", from draw::Shape: draw_Shape_method_".into(),
            format!("    Virtual methods, for its part at +{printer} (table at 0x"),
            "        0, replaces that of Printer: Square_Printer_method_0".into(),
        ];
        for text in expected {
            assert!(square.contains(&text), "{}: `{text}` is not in\n{square}", file.display());
        }
        let shape = page(&all, "draw::Shape");
        assert!(shape.contains("Creates it: draw_Shape_constructor"), "{}:\n{shape}", file.display());
        let terminal = page(&all, "Terminal : Input, Output (at +");
        assert!(terminal.contains("replaces that of Device: Terminal_Device_method_0"), "{}:\n{terminal}", file.display());
    }
}

#[test]
fn classes_without_description_are_found() {
    for file in builds(&scratch("classes-bare"), &["-fno-rtti"]) {
        let all = bgh(&["classes"], &file);
        // The shape is the only one with two classes based on it.
        let lines: Vec<&str> = all.split("\n\n").next().unwrap().lines().skip(1).collect();
        let depth = |l: &str| l.len() - l.trim_start().len();
        let parents: Vec<&str> = lines.windows(3).filter(|w| depth(w[0]) == 4 && depth(w[1]) == 8 && depth(w[2]) == 8).map(|w| w[0].trim()).collect();
        assert_eq!(parents.len(), 1, "{}:\n{all}", file.display());
        let shape = page(&all, parents[0]);
        assert!(shape.contains(&format!("Creates it: {}_constructor", parents[0])), "{}:\n{shape}", file.display());
        assert!(all.matches(&format!(", replaces that of {}: ", parents[0])).count() >= 4, "{}:\n{all}", file.display());
    }
}

#[test]
fn names_of_the_source_are_kept() {
    let dir = scratch("classes-named");
    for compiler in compilers() {
        let file = dir.join(format!("{compiler}.exe"));
        compile(compiler, &["-O1"], &source(), &file).unwrap();
        let all = bgh(&["classes"], &file);
        let circle = page(&all, "draw::Circle");
        for method in ["draw_Circle_area", "draw_Circle_name", "draw_Circle_constructor", "draw_Circle_destructor", "draw_Circle_delete"] {
            assert!(circle.contains(method), "{compiler}: no {method} in\n{circle}");
        }
        let out = dir.join(format!("{compiler}-src"));
        bgh(&["decompile", "--out", out.to_str().unwrap()], &file);
        let source = std::fs::read_to_string(out.join("program.c")).unwrap();
        for text in ["// draw::Circle::area() const\n", "int total(", "void *draw_Circle_methods[4] = {(void *)draw_Circle_destructor, (void *)draw_Circle_delete, (void *)draw_Circle_area, (void *)draw_Circle_name};"] {
            assert!(source.contains(text), "{compiler}: no `{text}` in\n{source}");
        }
        assert_eq!(std::fs::read_to_string(out.join("classes.txt")).unwrap(), all);
        assert!(bgh(&["identify"], &file).contains("C++"));
        assert!(bgh(&["classes", "--json"], &file).contains("\"draw::Circle\""));
    }
}

/// Programs in C have no class, even with the runtime of Visual C++.
#[test]
fn programs_in_c_have_no_class() {
    let Some(compiler) = common::compiler() else { return };
    let file = scratch("classes-c").join("calls.exe");
    compile(compiler, &["-O2"], &common::programs()[0], &file).unwrap();
    assert!(bgh(&["classes"], &file).contains("no class"));
    assert!(!bgh(&["identify"], &file).contains("C++"));
}
