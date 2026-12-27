//! Pascal programs, compared with their source: names, texts, and which
//! functions are the author's.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

fn program(name: &str, flags: &[&str]) -> Option<PathBuf> {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pascal/shop.pas");
    let file = common::scratch(name).join("shop.exe");
    common::compile_pascal(flags, &source, &file).then_some(file)
}

/// The C source of a program.
fn decompiled(file: &Path) -> String {
    let out = file.with_extension("src");
    let done = Command::new(env!("CARGO_BIN_EXE_bgh")).args(["decompile", "--out"]).arg(&out).arg(file).output().unwrap();
    assert!(done.status.success() && done.stderr.is_empty(), "{}", String::from_utf8_lossy(&done.stderr));
    let [code, report] = ["program.c", "report.json"].map(|f| std::fs::read_to_string(out.join(f)).unwrap());
    has(&report, &["\"language\": \"Free Pascal\""]);
    code
}

fn has(part: &str, texts: &[&str]) {
    for text in texts {
        assert!(part.contains(text), "`{text}` is not in\n{part}");
    }
}

#[test]
fn names_come_back_without_the_library() {
    let Some(file) = program("pascal-names", &["-O2", "-Xs-"]) else { return };
    let code = decompiled(&file);
    has(&code, &[
        "// shop.total(titems): longint\n",
        "int shop_total(",
        "// shop.tcounter.create(longint): tcounter\n",
        "// shop.tcounter.next(longint): longint\n",
        "double shop_half(double a1)\n",
        "int main(void)\n",
        "shop_add((int64_t **)&shop_items, \"pencil\", 2, ",
        "\"no eraser\"",
        "extern char shop_tcounter_class[];",
    ]);
    let count = code.lines().filter(|l| *l == "}").count();
    assert_eq!(count, 7, "the functions of the author:\n{code}");
    assert!(!code.contains("IOCHECK"), "{code}");
}

/// Then only the start of the program tells where its source is.
#[test]
fn programs_without_names_keep_their_start_and_their_texts() {
    let Some(file) = program("pascal-stripped", &["-O2", "-Xs"]) else { return };
    let code = decompiled(&file);
    let main = code.find("\nint main(void)\n").unwrap_or_else(|| panic!("no main in\n{code}"));
    let main = &code[main..main + code[main..].find("\n}\n").unwrap()];
    has(main, &["\"steps \"", "\"pencil\", 2, ", "\"notebook\", 5, 3);", "\"eraser\""]);
}
