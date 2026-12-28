//! The classes of C++ programs, compared with their source.

mod common;

use bgh::classes::groups::groups;
use bgh::image::Image;
use bgh::model::Program;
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

/// The methods of a class are together, by the names of the symbols or by what
/// the program says of its classes.
#[test]
fn functions_are_grouped_by_class() {
    let dir = scratch("classes-groups");
    for compiler in compilers() {
        for flags in [&["-O1"][..], &["-O1", "-s"]] {
            let file = dir.join(format!("{compiler}{}.exe", flags.len()));
            compile(compiler, flags, &source(), &file).unwrap();
            let program = Program::analyse(Image::load(&std::fs::read(&file).unwrap()).unwrap());
            let all = groups(&program);
            let circle = all.iter().find(|g| g.name == "draw::Circle").unwrap_or_else(|| panic!("{}: {all:?}", file.display()));
            assert_eq!(circle.about.as_deref(), Some("class draw::Circle : draw::Shape"));
            let names: Vec<&str> = circle.members.iter().map(|m| program.functions[m].name.as_str()).collect();
            assert_eq!(names[0], "draw_Circle_constructor", "what creates it comes first: {names:?}");
            assert!(names.len() >= 4 && names.iter().all(|n| n.starts_with("draw_Circle_")), "{names:?}");
            // `draw` is only a namespace.
            assert!(all.iter().all(|g| g.name != "draw" && !g.members.is_empty()));
        }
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

/// The C source of a program.
fn decompiled(file: &Path) -> String {
    let out = file.with_extension("src");
    bgh(&["decompile", "--out", out.to_str().unwrap()], file);
    // It only has to be correct C, not to work. For x86, addresses have another size.
    let name = file.display().to_string();
    let x86 = name.contains("i686");
    // The start-up code of MinGW calls functions of Windows that the application
    // declares in another way than the headers there: see docs/missing.md.
    let mingw = name.contains("mingw32") || cfg!(windows) && name.contains("g++");
    if let Some(c) = common::compiler().filter(|c| !mingw && (!x86 || common::makes_x86(c))) {
        let size: &[&str] = if x86 { &["-m32"] } else { &[] };
        compile(c, &[&["-std=gnu17", "-w", "-c"], size].concat(), &out.join("program.c"), &out.join("program.o")).unwrap();
    }
    std::fs::read_to_string(out.join("program.c")).unwrap()
}

/// The code of a function, from a text that it has.
fn body<'a>(source: &'a str, has: &str) -> &'a str {
    source.split("\n}\n").find(|f| f.contains(has)).unwrap_or_else(|| panic!("no function with {has} in\n{source}"))
}

fn check_objects(file: &Path) {
    let source = decompiled(file);
    let gnu = file.display().to_string().contains("g++-O") || file.display().to_string().contains("clang++-O");
    // Two functions destroy an object there.
    let (area, name) = if gnu { ("method_2", "method_3") } else { ("method_1", "method_2") };
    let has = |part: &str, texts: &[&str]| {
        for text in texts {
            assert!(part.contains(text), "{}: `{text}` is not in\n{part}", file.display());
        }
    };
    let total = body(&source, &format!("->methods->{name}("));
    has(total, &["(struct draw_Shape **a1, int a2)", &format!("->methods->{area}(")]);
    has(body(&source, "(struct Printer *a1)\n"), &["a1->methods->method_0(a1);"]);
    has(body(&source, "struct Output *a3)\n"), &["a2->methods->method_0(a2)"]);
    has(body(&source, &format!("int draw_Circle_{area}(struct draw_Circle *this)\n")), &["this->field_"]);
    has(body(&source, "Square_constructor(struct Square *this, int a2, int a3)\n"), &["draw_Shape_constructor((struct draw_Shape *)this, a2);", "->methods = (struct Square_table *)Square_methods;", "->field_", " = a3;"]);
    // Clang can copy the `new` of the test into `main`: only `malloc` is left.
    if [36, 72].iter().any(|size| source.contains(&format!(" = malloc({size});\n"))) {
        has(body(&source, "Terminal_constructor(ptr"), &["    delete ptr", "->methods->method_"]);
    } else {
        let main = body(&source, " = new Terminal(");
        has(main, &[" = new Square(2, 4);", "    delete ptr", "->methods->method_"]);
        assert!(!main.contains("->delete_object(") && !main.contains("Square_constructor("), "{main}");
    }
    let header = std::fs::read_to_string(file.with_extension("src").join("program.h")).unwrap();
    let table = header.split("};\n").find(|s| s.contains("\nstruct draw_Shape_table {")).unwrap();
    has(table, &["(*delete_object)(struct draw_Shape *", &format!("    int (*{area})(struct draw_Shape *);"), &format!("    char *(*{name})(struct draw_Shape *);")]);
    let square = header.split("};\n").find(|s| s.contains("\nstruct Square {")).unwrap();
    has(square, &["struct Square_table *methods;", "    struct Square_table_", "    int field_"]);
}

/// The calls through the tables of the classes have the names of the methods,
/// and objects have their fields.
#[test]
fn objects_are_followed_in_the_code() {
    for file in builds(&scratch("classes-objects"), &[]) {
        check_objects(&file);
    }
}

/// A function that takes any arguments gives no parameters to those that call it.
#[test]
fn own_functions_with_any_arguments_are_recognised() {
    let dir = scratch("classes-variadic");
    for compiler in compilers() {
        for optimise in ["-O0", "-O2"] {
            let file = dir.join(format!("{compiler}{optimise}.exe"));
            compile(compiler, &["-DOWN_PRINTF", "-fno-builtin", "-s", optimise], &source(), &file).unwrap();
            check_objects(&file);
            let written = std::fs::read_to_string(file.with_extension("src").join("program.c")).unwrap();
            // On Linux, its name is still in the program.
            assert!(written.contains(", ...)\n") || written.contains(" printf("), "{compiler}{optimise}:\n{written}");
        }
    }
}

/// GCC can put two addresses in an array at once, with a vector register.
#[test]
fn objects_stored_together_are_followed() {
    let dir = scratch("classes-vectors");
    for compiler in compilers().filter(|c| c.contains("g++") && !c.contains("clang")) {
        let file = dir.join(format!("{compiler}-O2.exe"));
        compile(compiler, &["-fvect-cost-model=unlimited", "-s", "-O2"], &source(), &file).unwrap();
        check_objects(&file);
    }
}

/// Windows programs hide these calls behind the checks of Control Flow Guard.
#[test]
fn checked_calls_are_followed() {
    let dir = scratch("classes-guarded");
    for [cpu, machine] in PROCESSORS.into_iter().filter(|_| makes_visual()) {
        let file = dir.join(format!("{cpu}.exe"));
        compile_visual([cpu, machine], &["-Xclang", "-cfguard", "-O2"], &source(), &file).unwrap();
        check_objects(&file);
        let code = bgh(&["disasm"], &file);
        let note = if cpu == "x86_64" { "  ; checks, then call rax" } else { "  ; only checks the next call" };
        assert!(code.matches(note).count() >= 8, "{cpu}:\n{code}");
        assert!(!code.contains("_guard_"), "{cpu}:\n{code}");
    }
}
