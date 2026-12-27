//! Rust programs, compared with their source: names, files, texts and results.

mod common;

use common::{compile_rust, scratch};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Without symbols, as most programs that are given to others.
const STRIPPED: &[&str] = &["-O", "-Cstrip=symbols"];

fn source() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/rust/shop.rs")
}

/// The C source of a program, whose report names Rust.
fn decompiled(file: &Path) -> String {
    let out = file.with_extension("src");
    let done = Command::new(env!("CARGO_BIN_EXE_bgh")).args(["decompile", "--out"]).arg(&out).arg(file).output().unwrap();
    assert!(done.status.success(), "{}: {}", file.display(), String::from_utf8_lossy(&done.stderr));
    let [code, report] = ["program.c", "report.json"].map(|f| std::fs::read_to_string(out.join(f)).unwrap());
    has(file, &report, &["\"language\": \"Rust\""]);
    code
}

fn has(file: &Path, part: &str, texts: &[&str]) {
    for text in texts {
        assert!(part.contains(text), "{}: `{text}` is not in\n{part}", file.display());
    }
}

/// The function around a text.
fn around<'a>(code: &'a str, text: &str) -> &'a str {
    let at = code.find(text).unwrap_or_else(|| panic!("no {text} in\n{code}"));
    let start = code[..at].rfind("\n}\n").unwrap_or(0);
    let end = code[at..].find("\n}\n").unwrap();
    &code[start..at + end]
}

fn functions(code: &str) -> usize {
    code.lines().filter(|l| l.contains(", found by ")).count()
}

/// Whether the program keeps what `println!` writes as one text. Older versions
/// have the pieces between the values.
fn has_formats() -> bool {
    let version = Command::new(common::rustc()).arg("--version").output().unwrap();
    let version = String::from_utf8_lossy(&version.stdout).into_owned();
    let minor = version.split('.').nth(1).and_then(|n| n.parse::<u32>().ok()).unwrap();
    minor >= 93
}

/// The line of the source that has a text.
fn line(text: &str) -> usize {
    1 + std::fs::read_to_string(source()).unwrap().lines().position(|l| l.contains(text)).unwrap()
}

/// Without names, the program still says where its errors come from, and its
/// texts are those of the source.
fn check_stripped(file: &Path) {
    let code = decompiled(file);
    let place = line("list[at]");
    let pick = around(&code, &format!("shop.rs, around line {place}.\n"));
    has(file, pick, &["<= 2)", "] + 1;", &format!("at_shop_{place}")]);
    has(file, around(&code, " rust_main("), &["(1);"]);
    if has_formats() {
        has(file, around(&code, " rust_main("), &["\"total {}\\n\"", "\"error: {}\\n\"", "\"{} {}\\n\""]);
        has(file, around(&code, "\"{}: {:.2}\""), &["alloc_fmt_"]);
        has(file, around(&code, "\"{} costs {}\""), &["\"empty list\", "]);
    }
    // Those of the library are hundreds, and more with older versions.
    let count = functions(&code);
    let most = if has_formats() { 130 } else { 250 };
    assert!((7..=most).contains(&count), "{}: {count} functions", file.display());
}

/// Makes the program for a system, or for this one, and looks at it.
fn check_all(name: &str, targets: &[Option<&str>], flags: &[&str], check: &dyn Fn(&Path)) {
    let dir = scratch(name);
    for target in targets {
        let file = dir.join(format!("{}.exe", target.unwrap_or("here")));
        if compile_rust(*target, flags, &source(), &file) {
            check(&file);
        }
    }
}

#[test]
fn programs_of_this_system_keep_their_functions() {
    check_all("rust-here", &[None], STRIPPED, &check_stripped);
}

#[test]
fn programs_of_other_systems_keep_their_functions() {
    let targets = ["aarch64-unknown-linux-gnu", "i686-unknown-linux-gnu", "x86_64-pc-windows-gnu", "i686-pc-windows-gnu"].map(Some);
    check_all("rust-others", &targets, STRIPPED, &check_stripped);
}

/// Then `main` has no entry in the table that finds the functions.
#[test]
fn errors_can_stop_the_program_at_once() {
    check_all("rust-abort", &[None, Some("i686-unknown-linux-gnu")], &["-O", "-Cstrip=symbols", "-Cpanic=abort"], &check_stripped);
}

fn check_named(file: &Path) {
    let code = decompiled(file);
    let has = |part: &str, texts: &[&str]| has(file, part, texts);
    let names = ["shop::main", "shop::pick", "shop::count", "shop::total", "shop::describe", "shop::store::find", "<shop::Square as shop::Shape>::area", "<shop::Problem as core::fmt::Display>::fmt"];
    for name in names {
        has(&code, &[&format!("// {name}\n")]);
    }
    // An `Option` is two results.
    has(around(&code, "// shop::store::find\n"), &["shop_store_find(", " *result2)\n", "*result2 = ", "return "]);
    has(around(&code, "// shop::pick\n"), &["core_panicking_panic_bounds_check(a1, 3, at_shop_"]);
    has(around(&code, "// shop::count\n"), &["to_lowercase", "hashbrown_"]);
    has(around(&code, "// <shop::Square as shop::Shape>::area\n"), &["shop_Square_area(", " * "]);
    let main = around(&code, "// shop::main\n");
    if has_formats() {
        has(main, &["\"total {}\\n\""]);
    }
    has(main, &["shop_total(", "shop_describe(", "shop_count(", "shop_store_find(", "shop_pick(", "std_process_exit(1);", "rust_dealloc("]);
    // A call that never returns ends its branch, so the rest is not deeper.
    has(main, &["\n    if ("]);
    assert!(!main.contains("no_alloc_shim"), "{main}");
    // Only what the author wrote.
    let count = functions(&code);
    assert!((8..=20).contains(&count), "{}: {count} functions in\n{code}", file.display());
    for library in ["// core::", "// alloc::", "// std::", "// <alloc::"] {
        assert!(!code.contains(library), "{}: {library} is in\n{code}", file.display());
    }
}

#[test]
fn symbols_name_the_functions() {
    // Those of Microsoft tools are in another file.
    let here = if cfg!(windows) { &[][..] } else { &[None] };
    check_all("rust-named", here, &["-O"], &check_named);
    check_all("rust-named-others", &["aarch64-unknown-linux-gnu", "x86_64-pc-windows-gnu"].map(Some), &["-O"], &check_named);
    // The older form of the names has no types.
    check_all("rust-named-newer", here, &["-O", "-Csymbol-mangling-version=v0"], &check_named);
}
