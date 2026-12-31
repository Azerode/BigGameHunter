//! The structures of programs without symbols, compared with their source.

mod common;

use common::{compile, compiler, installed, makes_x86, scratch};
use std::path::Path;
use std::process::Command;

/// Compilers in the way of GCC, with the options for each processor.
fn compilers() -> Vec<(&'static str, &'static [&'static str])> {
    let all: [(&str, &[&str]); 5] = [("gcc", &[]), ("clang", &[]), ("aarch64-linux-gnu-gcc", &[]), ("x86_64-w64-mingw32-gcc", &[]), ("i686-w64-mingw32-gcc", &[])];
    let mut out: Vec<(&str, &[&str])> = all.into_iter().filter(|c| installed(c.0)).collect();
    if cfg!(windows) {
        // Clang follows Microsoft there, and takes other options.
        out.retain(|c| c.0 == "gcc");
    } else if installed("gcc") && makes_x86("gcc") {
        out.push(("gcc", &["-m32"]));
    }
    out
}

/// The code of a function, from a text that it has.
fn body<'a>(source: &'a str, has: &str) -> &'a str {
    source.split("\n}\n").find(|f| f.contains(has)).unwrap_or_else(|| panic!("no function with {has} in\n{source}"))
}

/// The name of the first structure that the function receives.
fn received(body: &str) -> &str {
    let at = body.find("(struct ").unwrap_or_else(|| panic!("no structure received in\n{body}"));
    body[at + 1..].split(" *").next().unwrap()
}

/// The fields of a structure, one by line.
fn fields<'a>(header: &'a str, name: &str) -> Vec<&'a str> {
    let start = format!("\n{name} {{\n");
    let at = header.find(&start).unwrap_or_else(|| panic!("no {name} in\n{header}")) + start.len();
    header[at..].split("\n};").next().unwrap().lines().map(str::trim).collect()
}

#[test]
fn functions_share_their_structures() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/structs/orders.c");
    for (n, (compiler_name, cpu)) in compilers().into_iter().enumerate() {
        for level in ["-O1", "-O2"] {
            let what = format!("{compiler_name} {cpu:?} {level}");
            let file = scratch(&format!("structs-{n}{level}")).join("orders.exe");
            compile(compiler_name, &[&[level, "-s"], cpu].concat(), &source, &file).unwrap();
            let out = file.with_extension("src");
            let done = Command::new(env!("CARGO_BIN_EXE_bgh")).args(["decompile", "--out"]).arg(&out).arg(&file).output().unwrap();
            assert!(done.status.success(), "{what}: {}", String::from_utf8_lossy(&done.stderr));
            let [code, header] = ["program.c", "program.h"].map(|f| std::fs::read_to_string(out.join(f)).unwrap());
            check(&what, &code, &header);
            // The start-up code of MinGW calls functions of Windows: see docs/missing.md.
            if let Some(c) = compiler().filter(|_| !what.contains("mingw32") && !cfg!(windows)) {
                compile(c, &[&["-std=gnu17", "-w", "-c"], cpu].concat(), &out.join("program.c"), &out.join("program.o")).unwrap();
            }
        }
    }
}

fn check(what: &str, code: &str, header: &str) {
    // `find` goes from an item to the next one, from the first of the order.
    let find = body(code, "strcmp(");
    let order = received(find);
    let list = fields(header, order);
    let first = list.iter().find(|f| f.starts_with("struct ")).unwrap_or_else(|| panic!("{what}: no list in {list:?}"));
    let item = first.split(" *").next().unwrap();
    assert!(list.iter().any(|f| f.starts_with("void (*")), "{what}: no function in {list:?}");
    assert!(list.contains(&"int16_t field_4;"), "{what}: {list:?}");
    // Clang starts from the address of the first item: see docs/missing.md.
    assert!(what.starts_with("clang") || find.contains("->field_0;"), "{what}: {find}");

    let item_fields = fields(header, item);
    assert_eq!(item_fields[0], format!("{item} *field_0;"), "{what}");
    assert!(item_fields.iter().any(|f| f.starts_with("double ")), "{what}: {item_fields:?}");

    // `add` has the same two structures.
    let add = body(code, " = malloc(");
    assert_eq!(received(add), order, "{what}: {add}");
    assert!(add.contains(&format!("{item} *")), "{what}: {add}");

    // The order that `main` keeps in its frame.
    let main = body(code, "\"pear\"");
    assert!(main.contains(&format!("{order} object;")), "{what}: {main}");
    assert!(main.contains("object.field_4 = 1;"), "{what}: {main}");

    // An array of structures has their size as its step, and numbers stay an array.
    // Clang counts the elements instead: see docs/missing.md.
    let point = ["int16_t field_0;", "int16_t field_2;", "int field_4;"].join("\n    ");
    assert!(what.starts_with("clang") || header.contains(&point), "{what}: no point in\n{header}");
    assert!(main.contains("((int *)"), "{what}: {main}");
}
