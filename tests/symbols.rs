//! Names, types and structures that come from debugging symbols.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

fn bgh(args: &[&str]) -> (bool, String, String) {
    let done = Command::new(env!("CARGO_BIN_EXE_bgh")).args(args).output().unwrap();
    let text = |b: Vec<u8>| String::from_utf8_lossy(&b).into_owned();
    (done.status.success(), text(done.stdout), text(done.stderr))
}

/// Builds `lists.c`, and `None` when there is no compiler.
fn build(test: &str, flags: &[&str]) -> Option<PathBuf> {
    let program = common::scratch(test).join("program.exe");
    common::compile(common::compiler()?, flags, &common::records()[0], &program).unwrap();
    Some(program)
}

fn decompile(program: &Path, extra: &[&str]) -> (String, String) {
    let out = program.with_file_name("out");
    let args = ["decompile", program.to_str().unwrap(), "--force", "--out", out.to_str().unwrap()];
    let (ok, _, error) = bgh(&[&args[..], extra].concat());
    assert!(ok, "{error}");
    let read = |name| std::fs::read_to_string(out.join(name)).unwrap();
    (read("program.h"), read("program.c"))
}

/// What the source says, whatever the compiler and the format of the symbols.
fn check(header: &str, code: &str) {
    // Clang gives the structure the name of its `typedef` in PDB files.
    let (header, code) = (&header.replace("struct Item", "Item"), &code.replace("struct Item", "Item"));
    let expected = [
        "struct point {\n    int x;\n    int y;\n};",
        "char name[16];",
        "double value;",
        "struct point at[2];",
        " {\n    int whole;\n    float part;\n};",
        "unsigned int flag : 1;",
        "unsigned int mode : 3;",
        "struct node *next;",
    ];
    for text in expected {
        assert!(header.contains(text), "no `{text}` in:\n{header}");
    }
    let expected = [
        "struct node *push(struct node *list, Item *item)",
        "double total(struct node *n)",
        "int main(int argc, char **argv)",
        "made->next = list;",
        "made->item = item;",
        "made->check = positive;",
        // Some compilers keep `n->item` in a register first.
        "->value",
        "->at[1].y",
        "local.at[1].x = argc;",
        "local.flag = 1;",
        "local.kind = KIND_A;",
        "Item table[3] = {{\"one\", 1.5, {{1, 2}, {3, 4}}, {7}, {9}, 1, 5, KIND_B, 1}};",
    ];
    for text in expected {
        assert!(code.contains(text), "no `{text}` in:\n{code}");
    }
}

#[test]
fn dwarf_symbols_give_back_the_source() {
    for version in ["-gdwarf-4", "-gdwarf-5"] {
        let Some(program) = build(&format!("dwarf{version}"), &["-O0", "-g", version]) else { return };
        let (header, code) = decompile(&program, &[]);
        check(&header, &code);
        let (_, text, _) = bgh(&["identify", program.to_str().unwrap()]);
        assert!(text.contains("Symbols  "), "{text}");
    }
}

#[test]
fn pdb_symbols_give_back_the_source() {
    if cfg!(windows) || !common::makes_windows() {
        eprintln!("skipped: nothing makes PDB files here");
        return;
    }
    for x86 in [false, true] {
        let program = common::scratch(&format!("pdb-{x86}")).join("program.exe");
        let machine = if x86 { common::WINDOWS_X86 } else { common::WINDOWS_X64 };
        common::compile_windows(machine, &["-g", "-gcodeview", "-O0"], &common::records()[0], &program).unwrap();
        let (header, code) = decompile(&program, &[]);
        check(&header, &code);
        // The same file under another name has to be given.
        let moved = program.with_file_name("elsewhere.pdb");
        std::fs::rename(program.with_extension("pdb"), &moved).unwrap();
        assert!(!decompile(&program, &[]).1.contains("made->next"));
        assert_eq!(decompile(&program, &["--symbols", moved.to_str().unwrap()]), (header, code));
    }
}

#[test]
fn separate_symbols_must_belong_to_the_program() {
    if cfg!(windows) || !common::installed("objcopy") {
        eprintln!("skipped: no objcopy");
        return;
    }
    let id = "-Wl,--build-id";
    let (Some(full), Some(other)) = (build("separate", &["-O0", "-g", id]), build("separate-other", &["-O1", "-g", id])) else {
        return;
    };
    let stripped = full.with_file_name("stripped");
    let objcopy = |args: &[&str], to: &Path| {
        assert!(Command::new("objcopy").args(args).arg(&full).arg(to).status().unwrap().success());
    };
    objcopy(&["--strip-all"], &stripped);
    let beside = full.with_file_name("stripped.debug");
    objcopy(&["--only-keep-debug"], &beside);
    let (header, code) = decompile(&stripped, &[]);
    check(&header, &code);

    // The file of another program is refused when it was asked for, and else ignored.
    let (file, wrong) = (stripped.to_str().unwrap(), other.to_str().unwrap());
    let (ok, _, error) = bgh(&["functions", file, "--symbols", wrong]);
    assert!(!ok && error.contains("another program"), "{error}");
    std::fs::copy(&other, &beside).unwrap();
    let (ok, text, error) = bgh(&["functions", file]);
    assert!(ok && !text.contains("push") && error.contains("not used"), "{text}{error}");
}
