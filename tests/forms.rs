//! Programs that describe their project: parts, windows, and the functions that
//! answer events.

mod common;

use common::forms::program;
use std::path::{Path, PathBuf};
use std::process::Command;

/// What a command answers, and its warnings.
fn bgh(args: &[&str]) -> (String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_bgh")).args(args).output().unwrap();
    let warnings = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{args:?}: {warnings}");
    (String::from_utf8(out.stdout).unwrap(), warnings)
}

fn written(name: &str, native: bool) -> PathBuf {
    let file = common::scratch(name).join("accounts.exe");
    std::fs::write(&file, program(native).0).unwrap();
    file
}

const FORMS: &str = r#"Project Accounts
    form: frmMain
    module: modTools
    class: Counter

Form frmMain
    Caption = "Accounts"
    BackColor = &H00C0C0C0&
    MaxButton = False
    on Load: frmMain_Form_Load
    Frame fraKind
        Caption = "Kind"
        OptionButton optKind(0)
            Caption = "Private"
            on Click: frmMain_optKind_Click
        OptionButton optKind(1)
            Caption = "Shared"
            on Click: frmMain_optKind_Click
    CommandButton cmdGo
        Caption = "&Go"
        Position = 120, 240, 1215 x 375
        on Click: frmMain_cmdGo_Click
    Menu mnuFile
        Caption = "&File"
        Menu mnuOpen
            Caption = "&Open..."
            Shortcut = Ctrl+O
            on Click: frmMain_mnuOpen_Click
"#;

#[test]
fn forms_show_their_controls_and_their_code() {
    let file = written("forms", true);
    let file = file.to_str().unwrap();
    assert_eq!(bgh(&["forms", file]), (FORMS.to_string(), String::new()));
    let json = bgh(&["forms", file, "--json"]).0;
    for part in [r#""kind": "OptionButton""#, r#""index": 1"#, r#""event": "Click""#, r#""function": "frmMain_cmdGo_Click""#, r#""name": "Shortcut""#] {
        assert!(json.contains(part), "no {part} in {json}");
    }
    let said = bgh(&["identify", file]).0;
    assert!(said.contains("Visual Basic 6 (100% sure)") && said.contains("Project       Accounts, 3 parts, 1 of them with a window"), "{said}");
}

#[test]
fn functions_have_the_names_of_the_project() {
    let file = written("forms-names", true);
    let places = program(true).1;
    let list = bgh(&["functions", file.to_str().unwrap()]).0;
    let name_at = |addr: u32| {
        let line = list.lines().find(|l| l.starts_with(&format!("0x{addr:x} "))).unwrap_or_else(|| panic!("nothing at 0x{addr:x} in {list}"));
        line.split_whitespace().last().unwrap().to_string()
    };
    let known = places.iter().filter(|p| ["frmMain_", "modTools_", "Counter_", "empty_"].iter().any(|s| p.0.starts_with(s)));
    let mut count = 0;
    for (name, addr) in known {
        assert_eq!(name_at(*addr), *name);
        count += 1;
    }
    assert_eq!(count, 9);
    // What has no name says at least where it comes from.
    assert_eq!(name_at(places["private"]), format!("frmMain_sub_{:x}", places["private"]));
    assert_eq!(name_at(places["helper"]), format!("modTools_sub_{:x}", places["helper"]));
    // Nothing else is code: neither the tables nor the jumps to these functions.
    assert_eq!(list.lines().filter(|l| l.starts_with("0x")).count(), 12, "{list}");
}

#[test]
fn events_start_features() {
    let file = written("forms-triggers", true);
    let file = file.to_str().unwrap();
    let list = bgh(&["triggers", file]).0;
    let lines: Vec<String> = list.lines().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).collect();
    for line in [
        "menu of frmMain",
        "menu-frmMain-mnuOpen File > Open... (Ctrl+O)",
        "form frmMain \"Accounts\"",
        "event-frmMain-Load Load",
        "event-frmMain-optKind-1-Click OptionButton optKind(1) \"Shared\", Click",
        "event-frmMain-cmdGo-Click CommandButton cmdGo \"&Go\", Click",
    ] {
        assert!(lines.iter().any(|l| l == line), "no {line:?} in {list}");
    }
    let alone = bgh(&["export", file, "--trigger", "event-frmMain-cmdGo-Click"]).0;
    assert!(alone.contains("// Answers Click of CommandButton cmdGo \"&Go\"."), "{alone}");
    assert!(alone.contains("frmMain_cmdGo_Click(") && alone.contains("modTools_sub_") && !alone.contains("optKind"), "{alone}");
}

#[test]
fn a_source_comes_with_the_forms() {
    let file = written("forms-source", true);
    let out = file.with_file_name("source");
    drop(std::fs::remove_dir_all(&out));
    let read = |dir: &Path, name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
    bgh(&["decompile", file.to_str().unwrap(), "--out", out.to_str().unwrap()]);
    assert_eq!(read(&out, "forms.txt"), FORMS);
    assert!(read(&out, "program.c").contains("// Reads the property Value of Counter."));
    let bundle = file.with_file_name("bundle");
    drop(std::fs::remove_dir_all(&bundle));
    bgh(&["export", file.to_str().unwrap(), "--for-ai", "--out", bundle.to_str().unwrap()]);
    assert_eq!(read(&bundle, "forms.txt"), FORMS);
    assert!(read(&bundle, "README.md").contains("5. Give it `forms.txt`"));
}

#[test]
fn a_new_name_is_used_in_the_forms() {
    let file = written("forms-project", true);
    let project = file.with_extension("bgh");
    drop(std::fs::remove_file(&project));
    let (file, project) = (file.to_str().unwrap(), project.to_str().unwrap());
    bgh(&["project", "new", file, "--out", project]);
    bgh(&["project", "set", project, &format!("function 0x{:x} open_accounts", program(true).1["frmMain_mnuOpen_Click"])]);
    assert!(bgh(&["forms", file, "--project", project]).0.contains("on Click: open_accounts\n"));
}

#[test]
fn texts_of_forms_are_found() {
    let file = written("forms-search", true);
    let found = bgh(&["search", file.to_str().unwrap(), "shared"]).0;
    assert!(found.starts_with("form") && found.contains("frmMain: Caption = \"Shared\""), "{found}");
}

#[test]
fn code_of_the_runtime_is_announced() {
    let file = written("forms-pcode", false);
    let file = file.to_str().unwrap();
    let (forms, warning) = bgh(&["forms", file]);
    assert!(warning.contains("P-Code"), "{warning}");
    assert!(forms.contains("on Click: code that is not read\n") && !forms.contains("frmMain_cmdGo_Click"), "{forms}");
    let said = bgh(&["identify", file]).0;
    assert!(said.contains("P-Code"), "{said}");
    let list = bgh(&["triggers", file]).0;
    assert!(list.contains("no code was found for it"), "{list}");
    let source = bgh(&["decompile", file]).0;
    assert!(!source.contains("frmMain"), "only the source goes to the screen: {source}");
}

#[test]
fn other_programs_have_no_forms() {
    let Some(cc) = common::compiler() else { return };
    let out = common::scratch("forms-none").join("numbers");
    let source = common::programs().into_iter().find(|p| p.ends_with("numbers.c")).unwrap();
    common::compile(cc, &["-O0"], &source, &out).unwrap();
    let out = if out.exists() { out } else { out.with_extension("exe") };
    let file = out.to_str().unwrap();
    assert!(bgh(&["forms", file]).0.contains("does not describe its windows"));
    assert!(bgh(&["forms", file, "--json"]).0.contains("\"parts\": []"));
}

#[test]
fn code_reads_like_its_source() {
    let file = written("forms-code", true);
    let out = file.with_file_name("source");
    drop(std::fs::remove_dir_all(&out));
    bgh(&["decompile", file.to_str().unwrap(), "--out", out.to_str().unwrap()]);
    let source = std::fs::read_to_string(out.join("program.c")).unwrap();
    // The source of this method is in `common::forms`.
    let method = "(frmMain *Me)
{
    CommandButton *ptr1;

    try {
        ptr1 = Me->cmdGo;
        ptr1->Caption = StrCat(L\"Total: \", CStr(Me->count));
        Me->other->Visible = true;
        Me->count = CLng(Me->field_38);
        Me->count = Me->Total();
    } catch (Err) {
        Me->count = 7;
    }
}
";
    assert!(source.contains(method), "{source}");
    assert!(source.contains("`On Error GoTo` is a `try`"), "{source}");
    let loops = "    On Error Resume Next;
    v1 = Empty;
    array1[2] = 2;
    for (v1 = 1; v1 <= 7; v1++) {
        v2 = CLng(v1);
        *(int *)0x401800 += v2;
    }
    On Error GoTo 0;
    for each (local1 in a1)
        *(int *)0x401800 += local1;
}
";
    assert!(source.contains(loops), "{source}");
    let choice = "    switch (a1) {
    case 10:
    case 12:
    case 13:
        *(int *)0x401800 = 1;
        break;
    case 14:
        *(int *)0x401800 = 2;
        break;
    }
";
    assert!(source.contains(choice), "{source}");
}

/// The C of a program, with options.
fn source_of(file: &Path, options: &[&str]) -> String {
    let out = file.with_file_name("source");
    drop(std::fs::remove_dir_all(&out));
    bgh(&[&["decompile", file.to_str().unwrap(), "--out", out.to_str().unwrap()], options].concat());
    std::fs::read_to_string(out.join("program.c")).unwrap()
}

/// The source of this function is in `common::forms`. The class `Gauge` is in
/// the file of another maker, and the application knows `ListView`.
#[test]
fn objects_of_other_makers_have_the_names_of_their_library() {
    let named = "(frmMain *Me)
{
    Me->other->Level = 5;
    Me->other->Zero = 3;
    Me->list->Refresh();
    Me->watched->method_1c();
}
";
    let file = written("forms-library", true);
    let alone = source_of(&file, &[]);
    assert!(alone.contains("Me->other->method_20(5);") && alone.contains("Me->other->member_7 = 3;") && alone.contains("Me->list->Refresh();"), "{alone}");
    // Given by hand, from any place.
    let elsewhere = common::scratch("forms-library-elsewhere").join("anything.tlb");
    std::fs::write(&elsewhere, common::typelib::library()).unwrap();
    let given = source_of(&file, &["--symbols", elsewhere.to_str().unwrap()]);
    assert!(given.contains(named), "{given}");
    // Next to the program, somewhere inside a file that also has code.
    let beside = [vec![0x90; 1001], common::typelib::library(), vec![0x90; 99]].concat();
    std::fs::write(file.with_file_name("GAUGES.OCX"), beside).unwrap();
    std::fs::write(file.with_file_name("damaged.dll"), &common::typelib::library()[..200]).unwrap();
    let found = source_of(&file, &[]);
    assert!(found.contains(named), "{found}");
}

#[test]
fn a_file_that_has_no_readable_library_is_refused() {
    let file = written("forms-library-damaged", true);
    let library = file.with_file_name("gauges.txt");
    std::fs::write(&library, &common::typelib::library()[..200]).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_bgh")).args(["functions", file.to_str().unwrap(), "--symbols", library.to_str().unwrap()]).output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && said.contains("the type library of this file cannot be read"), "{said}");
}

/// The form that the sources of the packs keep says everything.
#[test]
fn a_type_library_comes_back_from_its_text() {
    let libraries = bgh::typelib::read(&common::typelib::library());
    let text = libraries[0].write();
    let expected = "= Gauges
[5ca1ab1e-1111-4c4c-9a9a-222244443333 Gauge]
1c 1 get Level() int
20 1 put Level(int)
24 2 call Reset(Gauge*)
- 7 get Zero() int
";
    assert_eq!(text, expected);
    assert_eq!(bgh::typelib::Library::parse(&text).unwrap(), libraries);
}
