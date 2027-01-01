//! Numbers that have a name in the source: those of its lists, which the symbols
//! describe, and those that the functions of the system receive.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

fn source(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/values").join(name)
}

/// The header and the C of a program.
fn decompile(program: &Path) -> (String, String) {
    let out = program.with_extension("out");
    let done = Command::new(env!("CARGO_BIN_EXE_bgh")).args(["decompile".as_ref(), program.as_os_str(), "--force".as_ref(), "--out".as_ref(), out.as_os_str()]).output().unwrap();
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    let read = |name| std::fs::read_to_string(out.join(name)).unwrap();
    (read("program.h"), read("program.c"))
}

fn contains(text: &str, expected: &[&str]) {
    for part in expected {
        assert!(text.contains(part), "no `{part}` in:\n{text}");
    }
}

/// What the symbols of `doors.c` give, whatever their format.
fn check(header: &str, code: &str) {
    contains(header, &["enum color {\n    RED,\n    GREEN = 5,\n    BLUE,\n    LAST = -1,\n};", "    HIDDEN = 0x40,\n} state;", "    enum color many[3];", "char *name(enum color c)"]);
    let expected = [
        "{BLUE, OPEN | LOCKED, {RED, GREEN, LAST}, OTHER}",
        "enum color wanted = GREEN;",
        "case GREEN:",
        "case BLUE:",
        "enum color next(struct door *d)",
        "if (d->color == GREEN)",
        "d->state |= LOCKED;",
        "d->state &= ~HIDDEN;",
        "(d->state & CLOSED)",
        "(s & OPEN)",
        "(OPEN | CLOSED)",
        "->who = SAMPLE;",
        "->many[1] = LAST;",
        "->state = OPEN | HIDDEN;",
    ];
    contains(code, &expected);
}

#[test]
fn lists_of_the_program_have_their_names() {
    let Some(cc) = common::compiler() else { return };
    for flags in [["-g", "-O0"], ["-gdwarf-4", "-O0"]] {
        let program = common::scratch(&format!("values{}", flags[0])).join("doors.exe");
        common::compile(cc, &[&flags[..], &[source("other.c").to_str().unwrap()]].concat(), &source("doors.c"), &program).unwrap();
        let (header, code) = decompile(&program);
        check(&header, &code);
        contains(&code, &["return s == TALL;"]);
    }
    // Optimised, the C still does the same.
    let program = common::scratch("values-again").join("doors.exe");
    common::compile(cc, &["-g", "-O2"], &source("doors.c"), &program).unwrap();
    let (_, code) = decompile(&program);
    assert!(code.contains("~HIDDEN") && code.contains("LOCKED"), "{code}");
    // There, the program also contains the start of the C library.
    if cfg!(windows) {
        return;
    }
    let again = program.with_file_name("again.exe");
    common::compile(cc, &["-w"], &program.with_extension("out").join("program.c"), &again).unwrap();
    for arguments in [&[][..], &["one"][..]] {
        let output = |p: &Path| Command::new(p).args(arguments).output().unwrap().stdout;
        assert_eq!(output(&program), output(&again));
    }
}

#[test]
fn lists_in_pdb_files_have_their_names() {
    if cfg!(windows) || !common::makes_windows() {
        eprintln!("skipped: nothing makes PDB files here");
        return;
    }
    for machine in [common::WINDOWS_X86, common::WINDOWS_X64] {
        let program = common::scratch(&format!("values-pdb-{}", machine[0])).join("doors.exe");
        common::compile_windows(machine, &["-g", "-gcodeview", "-O0"], &source("doors.c"), &program).unwrap();
        let (header, code) = decompile(&program);
        // Clang gives the list the name of its `typedef`.
        check(&header.replace("enum state", "state"), &code.replace("enum state", "state"));
    }
}

#[test]
fn functions_of_windows_receive_names() {
    let compilers = ["x86_64-w64-mingw32-gcc", "i686-w64-mingw32-gcc"];
    for cc in compilers.into_iter().filter(|c| common::installed(c)) {
        let program = common::scratch(&format!("values-{cc}")).join("windows.exe");
        common::compile(cc, &["-O1", "-s"], &source("windows.c"), &program).unwrap();
        let expected = [
            "FILE_SHARE_READ | FILE_SHARE_WRITE, NULL, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, NULL)",
            // The value goes through a function of the program.
            "? GENERIC_READ : GENERIC_READ | GENERIC_WRITE)",
            "GetLastError() == ERROR_SHARING_VIOLATION",
            "RegOpenKeyExA(HKEY_LOCAL_MACHINE, \"Software\", 0, KEY_READ | KEY_WOW64_64KEY, ",
            "INFINITE) == WAIT_TIMEOUT",
            "MB_YESNO | MB_ICONWARNING) == IDYES",
            // The message goes to `DefWindowProcA`.
            "WM_PAINT",
            "WM_DESTROY",
            "WM_COMMAND",
        ];
        contains(&decompile(&program).1, &expected);
    }
}

#[test]
fn structures_of_windows_have_their_fields() {
    for (cc, size) in [("x86_64-w64-mingw32-gcc", 104), ("i686-w64-mingw32-gcc", 68)].into_iter().filter(|c| common::installed(c.0)) {
        for level in ["-O0", "-O1"] {
            let program = common::scratch(&format!("values-structures-{cc}{level}")).join("structures.exe");
            common::compile(cc, &[level, "-s"], &source("structures.c"), &program).unwrap();
            let (_, code) = decompile(&program);
            let zeros = format!("memset(&startupinfo, 0, {size});");
            let expected = [
                "(RECT *a1)",
                "a1->right++;",
                "a1->bottom += 2;",
                "STARTUPINFOA startupinfo;",
                &zeros,
                "startupinfo.dwFlags = STARTF_USESHOWWINDOW;",
                "CloseHandle(process_information.hThread);",
                "HANDLE v1;",
                "v1 == INVALID_HANDLE_VALUE",
                "(find_data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY)",
                "puts(find_data.cFileName);",
                "GetMessageA(&msg, NULL, 0, 0)",
                "RECT g_",
                ".right - g_",
                "HKEY_CURRENT_USER",
            ];
            contains(&code, &expected);
        }
    }
}

#[test]
fn projects_use_the_lists_of_the_symbols() {
    let Some(cc) = common::compiler() else { return };
    let program = common::scratch("values-project").join("doors.exe");
    common::compile(cc, &["-g", "-O0"], &source("doors.c"), &program).unwrap();
    let project = program.with_extension("bgh");
    let run = |args: &[&str]| {
        let done = Command::new(env!("CARGO_BIN_EXE_bgh")).args(args).output().unwrap();
        assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
        String::from_utf8(done.stdout).unwrap()
    };
    let (program, project) = (program.to_str().unwrap(), project.to_str().unwrap());
    let functions = run(&["functions", program]);
    let count = functions.lines().find(|l| l.split_whitespace().any(|w| w == "count")).unwrap();
    let address = count.split_whitespace().find(|w| w.starts_with("0x")).unwrap();
    run(&["project", "new", program, "--out", project, "--force"]);
    run(&["project", "set", project, &format!("function {address} int count(enum second which)")]);
    let code = run(&["decompile", program, "--project", project, "--function", "count"]);
    contains(&code, &["int count(enum second which)", "    SAMPLE,\n"]);
}
