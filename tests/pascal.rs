//! Pascal programs, compared with their source: names, texts, and which
//! functions are the author's.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

fn program(name: &str, flags: &[&str]) -> Option<PathBuf> {
    compiled("shop", name, flags)
}

fn compiled(source: &str, name: &str, flags: &[&str]) -> Option<PathBuf> {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/pascal/{source}.pas"));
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
        "// shop.TCounter.create(longint): TCounter\n",
        "// shop.TCounter.next(longint): longint\n",
        "double shop_half(double a1)\n",
        "int main(void)\n",
        "shop_add((int64_t **)&shop_items, \"pencil\", 2, ",
        "\"no eraser\"",
        "extern char shop_TCounter_class[];",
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

/// The source of one function.
fn function<'a>(code: &'a str, start: &str) -> &'a str {
    let at = code.find(start).unwrap_or_else(|| panic!("no {start} in\n{code}"));
    &code[at..at + code[at..].find("\n}\n").unwrap()]
}

#[test]
fn virtual_calls_have_the_name_of_their_method() {
    let Some(file) = compiled("zoo", "pascal-classes", &["-O2", "-Xs-"]) else { return };
    let code = decompiled(&file);
    has(function(&code, "\nint zoo_count("), &["(struct zoo_TAnimal **a1, int a2)", "[v2]->methods->legs(a1[v2])"]);
    has(function(&code, " zoo_TDog_learn("), &["this->field_24->methods->add(this->field_24, a2);"]);
    has(function(&code, " zoo_TAnimal_speak("), &["this->methods->sound(this, "]);
    has(function(&code, "\nint main("), &["->methods->learn(", "\"roll\");", "zoo_all[1] = zoo_TAnimal_create(", "zoo_TBird_class, 1, \"Tweety\", 1);"]);
    has(&code, &["struct zoo_TAnimal *zoo_all[2];"]);
    let done = Command::new(env!("CARGO_BIN_EXE_bgh")).arg("classes").arg(&file).output().unwrap();
    let text = String::from_utf8(done.stdout).unwrap();
    has(&text, &["class zoo.TDog : zoo.TAnimal", "system.TObject (of a library)", "replaces that of zoo.TAnimal: zoo_TDog_speak", "abstract, left to the classes based on this one"]);
}

/// The tables have the names of the classes, for the program itself.
#[test]
fn classes_have_their_names_without_symbols() {
    let Some(file) = compiled("zoo", "pascal-classes-stripped", &["-O2", "-Xs"]) else { return };
    let code = decompiled(&file);
    has(&code, &["// zoo.TDog::destroy, a virtual method\n", "void zoo_TDog_destroy(struct zoo_TDog *this, ", "->methods->beforedestruction(this);", "int zoo_TBird_method_15("]);
    assert!(!code.contains("void system_TObject_destroy("), "the library is in\n{code}");
}
