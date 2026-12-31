//! Texts, lists and streams of the library of C++, compared with their source.

mod common;

use common::{compile, compile_visual, installed, makes_visual, scratch};
use std::path::{Path, PathBuf};
use std::process::Command;

fn source(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/library").join(name)
}

/// The C source and the header of a program. It must be correct C.
fn decompiled(file: &Path, flags: &[&str]) -> (String, String) {
    let out = file.with_extension("src");
    let done = Command::new(env!("CARGO_BIN_EXE_bgh")).args(["decompile", "--out"]).arg(&out).arg(file).output().unwrap();
    assert!(done.status.success(), "{}: {}", file.display(), String::from_utf8_lossy(&done.stderr));
    // The start-up code of MinGW calls functions of Windows: see docs/missing.md.
    let mingw = file.display().to_string().contains("mingw32") || cfg!(windows);
    if let Some(c) = common::compiler().filter(|_| !mingw) {
        compile(c, &[&["-std=gnu17", "-w", "-c"], flags].concat(), &out.join("program.c"), &out.join("program.o")).unwrap();
    }
    ["program.c", "program.h"].map(|f| std::fs::read_to_string(out.join(f)).unwrap()).into()
}

fn has(file: &Path, part: &str, texts: &[&str]) {
    for text in texts {
        assert!(part.contains(text), "{}: `{text}` is not in\n{part}", file.display());
    }
}

/// The code of a function, from a text that it has.
fn body<'a>(source: &'a str, has: &str) -> &'a str {
    source.split("\n}\n").find(|f| f.contains(has)).unwrap_or_else(|| panic!("no function with {has} in\n{source}"))
}

/// Compilers of C++ in the way of GCC, the last one for Windows. On Windows, Clang
/// has the other way.
fn compilers() -> impl Iterator<Item = &'static str> {
    ["g++", "clang++", "x86_64-w64-mingw32-g++"].into_iter().filter(|c| installed(c) && (!cfg!(windows) || *c == "g++"))
}

/// Without any symbol, only the names of the imported functions remain.
#[test]
fn texts_and_streams_have_their_types() {
    let dir = scratch("library");
    for (compiler, optimise) in compilers().flat_map(|c| [(c, "-O0"), (c, "-O2")]) {
        let file = dir.join(format!("{compiler}{optimise}.exe"));
        compile(compiler, &["-std=c++17", "-s", optimise], &source("market.cpp"), &file).unwrap();
        let (code, header) = decompiled(&file, &[]);
        let main = body(&code, "\"world\"");
        has(&file, main, &["    struct std_string text1;\n", "(&std_cout, \"total \"", ", 1.5);", "std_getline(&std_cin, &text", "&std_cerr, "]);
        let string = header.split("};\n\n").find(|s| s.contains("struct std_string {")).unwrap();
        has(&file, string, &["    char *text;\n    uint64_t length;\n    union {\n        char small[16];\n        uint64_t capacity;\n"]);
        // Functions of the program that receive a text.
        has(&file, &code, &["(struct std_string *a1"]);
        has(&file, &header, &["struct std_istream *std_getline();", "extern struct std_ostream std_cout;"]);
        if optimise == "-O0" {
            has(&file, &code, &["    struct std_ofstream stream;\n", "    struct std_ostringstream stream;\n", "std_ofstream_constructor(&stream, ", ", 16);"]);
        }
    }
}

/// The symbols of a program, even without those for debuggers, tell the types
/// of the parameters of its functions.
#[test]
fn functions_with_names_have_their_types() {
    let dir = scratch("library-named");
    for compiler in compilers() {
        let file = dir.join(format!("{compiler}.exe"));
        compile(compiler, &["-std=c++17", "-O1"], &source("market.cpp"), &file).unwrap();
        let (code, header) = decompiled(&file, &[]);
        has(&file, &code, &[
            "int total(struct std_vector_Item *a1)\n",
            "int count(struct std_string *a1, ",
            "save(struct std_string *a1, struct std_vector_Item *a2)\n",
            "(struct std_string *a1, struct std_string *a2)\n",
            "(struct std_string *a1, struct std_vector_string *a2)\n",
        ]);
        has(&file, body(&code, "\nint count("), &["a1->text", "a1->length"]);
        has(&file, &header, &["struct std_vector_string {\n    struct std_string *first;\n    struct std_string *last;\n    struct std_string *end;\n};"]);
    }
}

/// The code of the library that the compiler copied is one call again: adding to
/// a list, making, comparing and destroying a text.
#[test]
fn copied_code_of_the_library_is_one_call() {
    if cfg!(windows) || !installed("g++") {
        return;
    }
    let file = scratch("library-copied").join("containers.exe");
    compile("g++", &["-std=c++17", "-O2"], &source("containers.cpp"), &file).unwrap();
    let (code, header) = decompiled(&file, &[]);
    let of = |name: &str| code.split("\n}\n").map(|f| format!("{f}\n}}\n")).find(|f| f.contains(&format!(" {name}(struct ")) || f.contains(&format!("*{name}(struct "))).unwrap();
    let numbers = of("numbers");
    has(&file, &numbers, &["std_vector_push_back(a1, &local1);"]);
    let names = of("names");
    has(&file, &names, &["    std_vector_push_back(a1, a2);\n", "    std_vector_push_back(a1, &text);\n    std_string_destructor(&text);\n"]);
    let items = of("items");
    // What comes after the text in the same object is still there.
    has(&file, &items, &["4321;\n", "std_string_from(&text, a2, ", "    std_vector_push_back(a1, &text);\n    std_string_destructor(&text);\n"]);
    let lookup = of("lookup");
    has(&file, &lookup, &["a1->end.parent", "std_string_compare(", "->right"]);
    let before = of("before");
    has(&file, &before, &["std_string_compare(a1, a2)"]);
    has(&file, &of("sum"), &["->next", "&a1->end"]);
    let cut = of("cut");
    has(&file, &cut, &["std_string_from(a1, a2->text, a2->length);"]);
    let split = of("split");
    has(&file, &split, &["    struct std_string text;\n", "std_vector_push_back(a1, &text);", "text.length = 0;", "    std_string_destructor(&text);\n    return a1;\n"]);
    for (part, name) in [(&numbers, "numbers"), (&names, "names"), (&items, "items"), (&lookup, "lookup"), (&before, "before"), (&cut, "cut"), (&split, "split")] {
        for left in ["realloc", "_M_create", "memcmp", "operator_delete", "not set", "unknown value"] {
            assert!(!part.contains(left), "{name}: `{left}` in\n{part}");
        }
    }
    has(&file, &header, &["struct std_map {", "struct std_list {"]);
}

/// The names of Visual C++ have the results of the functions, which can come
/// after the object.
#[test]
fn the_library_of_visual_c_is_known() {
    if !makes_visual() {
        return;
    }
    let dir = scratch("library-visual");
    for processor in [["x86_64", "i386:x86-64"], ["i686", "i386"], ["aarch64", "arm64"]] {
        for optimise in ["-O0", "-O2"] {
            let file = dir.join(format!("{}{optimise}.exe", processor[0]));
            compile_visual(processor, &[optimise], &source("visual.cpp"), &file).unwrap();
            let x86 = processor[0] == "i686";
            if x86 && !common::compiler().is_some_and(common::makes_x86) {
                continue;
            }
            let (code, header) = decompiled(&file, if x86 { &["-m32"] } else { &[] });
            let main = body(&code, "std_ostream_operator_shift_left(");
            has(&file, main, &[
                "    struct std_string text2;\n",
                "(&std_cout, ",
                ", 2.5);",
                "std_locale_classic()",
                "std_locale_name(",
                ", &text",
                "\"no reason\");",
                "std_string_length(&text",
                ", 40);",
                "Counter_next(",
                "std_string_destructor(&text",
            ]);
            has(&file, &header, &["    union {\n        char small[16];\n        char *text;\n    };\n", " length;\n", " capacity;\n", "int Counter_next(); // int Counter::next(int, "]);
        }
    }
}
