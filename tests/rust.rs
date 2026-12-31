//! Rust programs, compared with their source: names, files, texts and results.

mod common;

use common::{compile_rust, scratch};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Without symbols, as most programs that are given to others.
const STRIPPED: &[&str] = &["-O", "-Cstrip=symbols"];

/// The source of a program of these tests.
fn source(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/rust").join(name)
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
    1 + std::fs::read_to_string(source("shop.rs")).unwrap().lines().position(|l| l.contains(text)).unwrap()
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
        has(file, &code, &["\"{}: {:.2}\""]);
        has(file, around(&code, "\"{} costs {}\""), &["\"empty list\", "]);
    }
    // Those of the library are hundreds, and more with older versions.
    let count = functions(&code);
    let most = if has_formats() { 130 } else { 250 };
    assert!((7..=most).contains(&count), "{}: {count} functions", file.display());
}

/// Makes the program for a system, or for this one, and looks at it.
fn check_all(name: &str, targets: &[Option<&str>], flags: &[&str], check: &dyn Fn(&Path)) {
    check_program("shop.rs", name, targets, flags, check);
}

fn check_program(program: &str, name: &str, targets: &[Option<&str>], flags: &[&str], check: &dyn Fn(&Path)) {
    let dir = scratch(name);
    for target in targets {
        let file = dir.join(format!("{}.exe", target.unwrap_or("here")));
        if compile_rust(*target, flags, &source(program), &file) {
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

/// The source of the header, which has the structures.
fn header(file: &Path) -> String {
    std::fs::read_to_string(file.with_extension("src").join("program.h")).unwrap()
}

/// What the types of the language become. x86 passes its parameters in other
/// places, so some types are not known there.
fn check_drawing(file: &Path) {
    let code = decompiled(file);
    let has = |part: &str, texts: &[&str]| has(file, part, texts);
    let x86 = file.to_string_lossy().contains("i686");
    // The method of a trait is called through an address, and gives a number
    // with a fraction.
    has(around(&code, "// drawing::width\n"), &["double drawing_width(", "a2", "(a1) * 72.0;"]);
    // Texts are compared as numbers, up to 16 letters at once.
    has(around(&code, "// drawing::price\n"), &["/* \"book\" */", "/* \"black an\" */", "/* \"d white.\" */", "/* \"photogra\" */", "/* \"phic pap\" */", "/* \"er\" */"]);
    // The compiler does not check that there are only six orders.
    let draw = around(&code, "// drawing::draw\n");
    has(draw, &["\"again\"", "text"]);
    // Older names do not tell the type behind this reference, so the method looks
    // like one of the library.
    let fmt = code.contains("\"the end\"").then(|| around(&code, "// <&drawing::Order as core::fmt::Display>::fmt\n"));
    assert!(fmt.is_some() || !has_formats() || !code.contains("drawing::Order"), "{}: no method in\n{code}", file.display());
    if let Some(fmt) = fmt {
        check_method(file, fmt, x86);
    }
    let tables = header(file);
    has(&tables, &["struct drawing_Canvas_methods {\n    void (*drop)();\n", " size;\n", " alignment;\n", "(*put)();\n", "(*scale)();\n"]);
    if !x86 {
        has(draw, &["\"clear\"", "\"stop\"", "(a1, \"again\", "]);
    }
    if has_formats() {
        // The values follow the text, without the table that has them.
        has(draw, &["\"move {} {}\", &local", "\"line {}\", &local"]);
        let main = around(&code, "// drawing::main\n");
        has(main, &["(\"price {}\\n\", ", "(\"too many words\", at_drawing_"]);
        if !x86 {
            has(main, &["(\"width {}\\n\", "]);
        }
    }
}

/// `Display` for the orders.
fn check_method(file: &Path, code: &str, x86: bool) {
    has(file, code, &["\"the end\")"]);
    if !x86 {
        has(file, code, &["core_fmt_Formatter *f)", "bool drawing_Order_fmt("]);
        has(file, &header(file), &["struct core_fmt_Formatter {", "fmt_Write_methods *methods;\n", "(*write_str)();\n", "(*write_char)();\n"]);
    }
    if has_formats() {
        has(file, code, &["\"moves by {} and {}\", &local1, &local2)"]);
        if !x86 {
            has(file, code, &["f->methods->write_str(f->out, \"draws\", "]);
        }
    }
}

#[test]
fn traits_and_formats_have_types() {
    let here = if cfg!(windows) { &[][..] } else { &[None] };
    check_program("drawing.rs", "rust-types", here, &["-O"], &check_drawing);
    let others = ["aarch64-unknown-linux-gnu", "x86_64-pc-windows-gnu", "i686-unknown-linux-gnu"].map(Some);
    check_program("drawing.rs", "rust-types-others", &others, &["-O"], &check_drawing);
}

/// A text is an address and a length, which go together everywhere.
fn check_texts(file: &Path) {
    let code = decompiled(file);
    let has = |part: &str, texts: &[&str]| has(file, part, texts);
    // Two numbers are not a text, although they are next to each other.
    let spread = around(&code, "// texts::spread\n");
    assert!(!spread.contains("str ") && !spread.contains("text("), "{}: a text in\n{spread}", file.display());
    let main = around(&code, "// texts::main\n");
    has(main, &["\"engine\", ", "\"left wing\", "]);
    if file.to_string_lossy().contains("i686") {
        return;
    }
    has(around(&code, "// texts::describe\n"), &["\nstr texts_describe(", "\"nothing to say\";", "\"take care\"", "\"stop here\""]);
    let report = around(&code, "// texts::report\n");
    has(report, &["texts_report(", ", str a2, ", "texts_describe("]);
    // What writes the text receives it, also when a register has its address.
    let calls = report.lines().filter(|l| l.contains("rite(") || l.contains("write_all"));
    for call in calls {
        assert!(call.matches(", ").count() >= 1, "{}: `{call}` lost its text in\n{report}", file.display());
    }
    has(&header(file), &["struct str {\n    char *text;\n"]);
}

#[test]
fn texts_are_one_value() {
    let here = if cfg!(windows) { &[][..] } else { &[None] };
    check_program("texts.rs", "rust-texts", here, &["-O"], &check_texts);
    let others = ["aarch64-unknown-linux-gnu", "x86_64-pc-windows-gnu", "i686-unknown-linux-gnu"].map(Some);
    check_program("texts.rs", "rust-texts-others", &others, &["-O"], &check_texts);
}

/// Compilers copy the code of lists and texts into each function: one line of the
/// source takes four to ten in the program.
fn check_lists(file: &Path) {
    let code = decompiled(file);
    let make = around(&code, "lists_make(Vec_");
    has(file, make, &["Vec_new(", "Vec_push("]);
    let numbers = around(&code, "lists_numbers(Vec_");
    has(file, numbers, &["Vec_push(a1, "]);
    let join = around(&code, "lists_join(");
    has(file, join, &["String_new(&text);", "String_append(&text, "]);
    has(file, join, &["String_push(&text, ',');"]);
    has(file, around(&code, "lists_greet(String *a1"), &["String_append(a1, \"hi, \", 4);", "String_append(a1, "]);
    has(file, around(&code, "void lists_names("), &["= Vec_add("]);
    // The last addition can stay in parts: on ARM64 the compiler writes the end
    // of one many times, and in 32 bits what it leaves looks like a result.
    let apart = ["aarch64", "i686"].iter().any(|t| file.to_string_lossy().contains(t));
    let numbers = if apart { "" } else { numbers };
    for own in [make, numbers, join] {
        for text in ["capacity", "grow", "reserve"] {
            assert!(!own.contains(text), "{}: `{text}` is in\n{own}", file.display());
        }
    }
    has(file, around(&code, "void lists_main("), &["Vec_free(&list"]);
}

#[test]
fn lists_take_one_line() {
    // Microsoft tools put the names in another file: the test without names has
    // such a program.
    let here = if cfg!(windows) { &[][..] } else { &[None] };
    check_program("lists.rs", "rust-lists", here, &["-O"], &check_lists);
    let others = ["aarch64-unknown-linux-gnu", "i686-unknown-linux-gnu", "x86_64-pc-windows-gnu"].map(Some);
    check_program("lists.rs", "rust-lists-others", &others, &["-O"], &check_lists);
}

/// Without names, the functions of the library are known from what they do.
fn check_lists_stripped(file: &Path) {
    let code = decompiled(file);
    has(file, &header(file), &["struct String {"]);
    has(file, &code, &["Vec_push(", "String_append(", "\"hi, \", 4);", "= Vec_add(", "Vec_new(", "Vec_free("]);
}

#[test]
fn lists_do_not_need_the_names() {
    let targets = [None, Some("aarch64-unknown-linux-gnu"), Some("x86_64-pc-windows-gnu")];
    check_program("lists.rs", "rust-lists-stripped", &targets, STRIPPED, &check_lists_stripped);
}

/// Without names, the shapes are still there.
fn check_drawing_stripped(file: &Path) {
    let code = decompiled(file);
    let has = |part: &str, texts: &[&str]| has(file, part, texts);
    has(&code, &["(a1) * 72.0;", "\"again\"", "/* \"photogra\" */"]);
    if !file.to_string_lossy().contains("i686") {
        has(&code, &["\"the end\")", "\"clear\"", "\"stop\""]);
    }
    if has_formats() {
        has(&code, &["\"moves by {} and {}\", &local", "\"draws\", ", "\"move {} {}\", &local"]);
    }
}

#[test]
fn types_do_not_need_the_names() {
    let targets = [None, Some("aarch64-unknown-linux-gnu"), Some("x86_64-pc-windows-gnu"), Some("i686-unknown-linux-gnu")];
    check_program("drawing.rs", "rust-types-stripped", &targets, STRIPPED, &check_drawing_stripped);
}
