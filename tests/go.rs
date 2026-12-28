//! Go programs, compared with their source: names, parameters, results and texts.

mod common;

use common::{compile_go, scratch};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Without symbols, as most programs that are given to others.
const STRIPPED: &[&str] = &["-ldflags=-s -w"];

fn source() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/go/shop.go")
}

/// The C source of a program, whose report names Go and no incomplete function.
fn decompiled(file: &Path) -> String {
    let out = file.with_extension("src");
    let done = Command::new(env!("CARGO_BIN_EXE_bgh")).args(["decompile", "--out"]).arg(&out).arg(file).output().unwrap();
    assert!(done.status.success(), "{}: {}", file.display(), String::from_utf8_lossy(&done.stderr));
    let [code, report] = ["program.c", "report.json"].map(|f| std::fs::read_to_string(out.join(f)).unwrap());
    has(file, &report, &["\"language\": \"Go\""]);
    assert!(!code.contains("// Incomplete"), "{}: {code}", file.display());
    code
}

fn has(file: &Path, part: &str, texts: &[&str]) {
    for text in texts {
        assert!(part.contains(text), "{}: `{text}` is not in\n{part}", file.display());
    }
}

/// A function, from its name in the source to its end.
fn function<'a>(code: &'a str, name: &str) -> &'a str {
    let start = code.find(&format!("// {name}\n")).unwrap_or_else(|| panic!("no {name} in\n{code}"));
    let end = code[start..].find("\n}\n").unwrap();
    &code[start..start + end]
}

/// `int` is the type of an address on this processor.
fn check(file: &Path, int: &str) {
    let code = decompiled(file);
    let total = function(&code, "main.total");
    let line = 1 + std::fs::read_to_string(source()).unwrap().lines().position(|l| l.starts_with("func total(")).unwrap();
    has(file, total, &[
        &format!("shop.go, line {line}.\n"),
        // A slice is one parameter. The sum, then the two words of the error.
        &format!("{int} main_total(struct slice a1, {int} *result2, {int} *result3)\n"),
        "    if (a1.length == 0) {\n        *result2 = ",
        "    *result2 = 0;\n    *result3 = 0;\n    return v",
    ]);
    // A text is an address and a length, which the source writes as one.
    has(file, function(&code, "main.(*Square).Name"), &["struct string main_Square_Name(struct main_Square *this)\n{\n    return \"square\";"]);
    has(file, function(&code, "main.describe"), &["struct string main_describe(", " = fmt_Sprint(list(array", ", \":\", str"]);
    has(file, function(&code, "main.(*Till).sell"), &["main_Till_sell(struct main_Till *a1, struct string a2, ", "->sales, a2);"]);
    has(file, function(&code, "main.clean"), &["main_clean(struct slice a1, ", "< a1.length", "a1.array[", "defer main_"]);
    has(file, function(&code, "main.size"), &["main_size(struct string a1, ", "strings_ToLower(a1)"]);
    has(file, function(&code, "main.count"), &["struct map_string_int *main_count(", "runtime_makemap_small();", " = strings_ToLower("]);
    // The methods of an interface have the name that its description gives.
    has(file, function(&code, "main.describe"), &["(struct main_Shape_methods *a1, ", " = a1->Name(a2, &", " = a1->Area(a2"]);
    has(file, function(&code, "main.worker"), &[&format!("void main_worker({int} a1, "), "runtime_chanrecv2(", "runtime_closechan("]);
    has(file, function(&code, "main.main"), &["void main_main(void)\n", " = main_total(", "\"pen\"", "\"book\"", "\"paper\"", "\"total %d\\n\", list(array", "\"go\")", "(\"shop.go\", ", "os_Exit(1);"]);
    // Values made with a known type, and what a function started with `go` keeps.
    has(file, function(&code, "main.main"), &["->Side = 2.0;", "main_describe(&ptr_main_Square_as_main_Shape, ", "runtime_makechan(type_chan_int, 0)", "(type_map_string_int, "]);
    // Go 1.21 gives it another name.
    let started = if code.contains("// main.main.gowrap1\n") { "main.main.gowrap1" } else { "main.main.func1" };
    has(file, function(&code, started), &["(struct closure_chan_int_chan_int *outer)", "main_worker(1, ", "outer->X0", "outer->X1"]);
    // The function that the compiler puts around each call is left out from Go 1.22 on.
    let [work, close, sum, words] = if started == "main.main.gowrap1" {
        ["main_worker(1, ", "main_clean_deferwrap1(", "main_total(", "main_count("]
    } else {
        ["main_main_func1(", "main_clean_func1(", "main_clean_func2()", "main_size_func1()"]
    };
    has(file, function(&code, "main.main"), &[&format!("    go {work}")]);
    has(file, function(&code, "main.(*Till).sell"), &["    defer ", "return -1;"]);
    has(file, function(&code, "main.clean"), &[&format!("        defer {close}"), &format!("        defer {sum}")]);
    has(file, function(&code, "main.size"), &[&format!("    defer {words}"), "        defer main_"]);
    // Nothing is left of the way that the compiler makes them.
    for added in ["deferreturn", "deferproc", "newproc"] {
        assert!(!code.contains(added), "{}: {added} is in\n{code}", file.display());
    }
    has(file, &code, &["\"empty list\", 10", "\"worker done\", 11"]);
    // Only what the author wrote, without what the compiler adds to it.
    let functions = code.lines().filter(|l| l.contains(", found by ")).count();
    assert!((10..=20).contains(&functions), "{}: {functions} functions", file.display());
    for added in ["runtime_morestack", "gcWriteBarrier", "// fmt.", "// runtime."] {
        assert!(!code.contains(added), "{}: {added} is in\n{code}", file.display());
    }
}

#[test]
fn programs_for_x64_keep_their_functions() {
    let dir = scratch("go-x64");
    for system in ["linux", "windows"] {
        let file = dir.join(format!("{system}.exe"));
        if compile_go([system, "amd64"], STRIPPED, &source(), &file) {
            check(&file, "int64_t");
        }
    }
}

/// With symbols, everything also has its name and its type.
#[test]
fn symbols_name_the_parts_of_each_value() {
    let file = scratch("go-named").join("named");
    if !compile_go(["linux", "amd64"], &[], &source(), &file) {
        return;
    }
    let code = decompiled(&file);
    has(&file, &code, &[
        "\ndouble main_Square_Area(double ",
        "struct string main_Square_Name(struct main_Square *s)\n",
        " main_total(struct slice_main_Item items, struct ",
        "(struct slice_string words)\n",
        "\nvoid main_worker(int64_t id, ",
        "\nvoid main_main(void)\n",
        "->Price",
    ]);
}

#[test]
fn programs_for_arm64_keep_their_functions() {
    let dir = scratch("go-arm64");
    for system in ["linux", "windows"] {
        let file = dir.join(format!("{system}.exe"));
        if compile_go([system, "arm64"], STRIPPED, &source(), &file) {
            check(&file, "int64_t");
        }
    }
}

/// Parameters and results are on the stack there.
#[test]
fn programs_for_x86_keep_their_functions() {
    let dir = scratch("go-x86");
    for system in ["linux", "windows"] {
        let file = dir.join(format!("{system}.exe"));
        if compile_go([system, "386"], STRIPPED, &source(), &file) {
            check(&file, "int");
        }
    }
}
