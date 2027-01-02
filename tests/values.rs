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
#[cfg(target_os = "linux")]
fn structures_of_linux_have_their_fields() {
    // The headers of the kernel for 32 bits are those of x64.
    let systems: [&[&str]; 3] = [&["gcc"], &["gcc", "-m32", "-idirafter", "/usr/include/x86_64-linux-gnu"], &["aarch64-linux-gnu-gcc"]];
    for (n, command) in systems.into_iter().enumerate().filter(|(_, c)| common::installed(c[0])) {
        let program = common::scratch(&format!("values-linux{n}")).join("linux");
        if let Err(e) = common::compile(command[0], &[&command[1..], &["-O1", "-s", "-fno-pie", "-no-pie"]].concat(), &source("linux.c"), &program) {
            assert!(n > 0, "{e}");
            continue;
        }
        let (_, code) = decompile(&program);
        let expected = [
            "struct stat info;",
            "S_IFMT) == S_IFDIR",
            "return info.st_size;",
            "a1->tm_year",
            "struct sockaddr_in sockaddr_in;",
            "memset(&sockaddr_in, 0, 16);",
            "sockaddr_in.sin_family = AF_INET;",
            "sockaddr_in.sin_addr.s_addr = inet_addr(a1);",
            "connect(v1, (struct sockaddr *)&sockaddr_in, 16)",
            "pollfd.events = POLLIN;",
            "termios.c_lflag &= ~(ICANON | ECHO);",
            "tcsetattr(0, TCSANOW, &termios);",
            "action.sa_handler = ",
            "action.sa_flags = SA_RESTART;",
            "->d_type == DT_DIR",
            "struct tm g_",
            "struct stat g_",
            ".st_mtim.tv_sec",
            "->pw_dir",
            "gettimeofday(&timeval1, NULL);",
        ];
        contains(&code, &expected);
        // The headers declare the same structures.
        let object = program.with_extension("o");
        common::compile(command[0], &[&command[1..], &["-w", "-c"]].concat(), &program.with_extension("out").join("program.c"), &object).unwrap();
    }
}

#[test]
#[cfg(target_os = "linux")]
fn checked_functions_look_like_the_plain_ones() {
    let program = common::scratch("values-checked").join("checked");
    if !common::installed("gcc") {
        return;
    }
    common::compile("gcc", &["-O2", "-s", "-w", "-fno-stack-protector"], &source("checked.c"), &program).unwrap();
    let (_, code) = decompile(&program);
    contains(&code, &["vsnprintf(", "asprintf(&local1, \"%d-%s\", ", "syslog(LOG_ERR, \"x %s\", local1);", "readlink(argv[1], buffer1, ", "stat(buffer1, &info)", "info.st_size"]);
    assert!(!code.contains("_chk(") && !code.contains("__xstat("), "{code}");
}

#[test]
fn registers_that_are_only_passed_on_are_no_parameters() {
    for cc in ["gcc", "clang", "aarch64-linux-gnu-gcc"] {
        for level in ["-O1", "-O2"] {
            // On GitHub the names of the functions of Windows are in another file.
            if cfg!(windows) || !common::installed(cc) {
                eprintln!("skipped: no {cc} here");
                continue;
            }
            let program = common::scratch(&format!("values-passed-{cc}{level}")).join("passed");
            common::compile(cc, &[level], &source("passed.c"), &program).unwrap();
            let (_, code) = decompile(&program);
            for name in ["refresh", "handle", "leave", "visit", "clear", "seven"] {
                let start = format!("void {name}(");
                let line = code.lines().find(|l| l.starts_with(&start)).unwrap_or_else(|| panic!("{cc} {level}: no `{start}` in:\n{code}"));
                assert!(!line.contains("double"), "{cc} {level}: {line}");
            }
            contains(&code, &["double either(int a1, double a2, double a3)"]);
            assert!(!code.contains("unknown value"), "{cc} {level}: {code}");
        }
    }
}

#[test]
fn calls_through_pointers_keep_their_arguments() {
    for cc in ["gcc", "clang", "aarch64-linux-gnu-gcc"] {
        for level in ["-O1", "-O2"] {
            if cfg!(windows) || !common::installed(cc) {
                eprintln!("skipped: no {cc} here");
                continue;
            }
            let program = common::scratch(&format!("values-hooks-{cc}{level}")).join("hooks");
            common::compile(cc, &[level], &source("hooks.c"), &program).unwrap();
            let (_, code) = decompile(&program);
            contains(&code, &["void (*func1)(int *);", "func1(a1);", "(a2, 7, (unsigned int)(a3 + 1));", "(a2, 9, 3);", "int find(int64_t (*a1)(int64_t, char *), ", "a1(v1, a3)"]);
            let header = std::fs::read_to_string(program.with_extension("out").join("program.h")).unwrap();
            contains(&header, &["#pragma GCC diagnostic ignored \"-Wincompatible-pointer-types\"", "int find(int64_t (*a1)(int64_t, char *), "]);
        }
    }
}

#[test]
fn calls_through_pointers_keep_their_floating_point_results() {
    let (sse, x87) = (&["-O2"][..], &["-O2", "-m32"][..]);
    for (cc, flags) in [("gcc", sse), ("clang", sse), ("aarch64-linux-gnu-gcc", sse), ("gcc", x87), ("clang", x87)] {
        if cfg!(windows) || !common::installed(cc) || flags == x87 && !common::makes_x86(cc) {
            eprintln!("skipped: no {cc} here");
            continue;
        }
        let program = common::scratch(&format!("values-results-{cc}{}", flags.concat())).join("hooks");
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/programs/hooks.c");
        common::compile(cc, flags, &file, &program).unwrap();
        let (_, code) = decompile(&program);
        contains(&code, &["double either(", "double last(", " = func1(a1);", "return func1(a1);"]);
        assert!(!code.contains("unknown value") && !code.contains("_bits("), "{cc} {flags:?}: {code}");
    }
}

#[test]
fn calls_through_pointers_take_their_arguments_from_the_stack() {
    let run = |cc: &str, flags: &[&str], wanted: &[&str]| {
        let program = common::scratch(&format!("values-methods-{cc}{}", flags.concat())).join("methods.exe");
        common::compile(cc, flags, &source("methods.c"), &program).unwrap();
        let (_, code) = decompile(&program);
        assert!(!code.contains("// Incomplete"), "{cc} {flags:?}\n{code}");
        assert!(!code.lines().any(|l| l.contains("func") && l.ends_with("();") && !l.contains("(*")), "{cc} {flags:?}\n{code}");
        contains(&code, wanted);
    };
    if !cfg!(windows) && common::installed("i686-w64-mingw32-gcc") {
        // The argument of two calls is ready before the code that chooses.
        for level in ["-O1", "-O2", "-Os"] {
            run("i686-w64-mingw32-gcc", &[level], &["func1(a1, a2)", "func2(a1);", "func3(a1);"]);
        }
    } else {
        eprintln!("skipped: no compiler for 32-bit Windows here");
    }
    if !cfg!(windows) && common::makes_x86("gcc") {
        // The other parameters are still in the memory of the arguments.
        run("gcc", &["-m32", "-O2"], &["    func1(ptr1);"]);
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

#[test]
fn jumps_to_an_address_of_a_table_are_one_switch() {
    let x86 = ["-m32"];
    for (cc, more) in [("gcc", &[][..]), ("clang", &[][..]), ("aarch64-linux-gnu-gcc", &[][..]), ("gcc", &x86[..]), ("clang", &x86[..]), ("x86_64-w64-mingw32-gcc", &[][..])] {
        for level in ["-O0", "-O1", "-O2"] {
            if cfg!(windows) || !common::installed(cc) || more == x86 && !common::makes_x86(cc) {
                eprintln!("skipped: no {cc} here");
                continue;
            }
            let flags: Vec<&str> = more.iter().copied().chain([level]).collect();
            let program = common::scratch(&format!("values-interpreter-{cc}{}", flags.concat())).join("interpreter");
            let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/programs/interpreter.c");
            common::compile(cc, &flags, &file, &program).unwrap();
            let program = if program.exists() { program } else { program.with_extension("exe") };
            let (_, code) = decompile(&program);
            let start = code.find("\nint run(").unwrap();
            let body = &code[start..start + code[start..].find("\n}").unwrap()];
            let all = (0..9).all(|n| body.contains(&format!("case {n}:")));
            assert!(all && body.matches("switch (").count() == 1 && !body.contains("goto "), "{cc} {flags:?}: {body}");
        }
    }
}

#[test]
fn a_structure_in_two_registers_keeps_its_second_part() {
    for cc in ["gcc", "clang", "aarch64-linux-gnu-gcc"] {
        for level in ["-O0", "-O1", "-O2"] {
            if cfg!(windows) || !common::installed(cc) {
                eprintln!("skipped: no {cc} here");
                continue;
            }
            let program = common::scratch(&format!("values-two-results-{cc}{level}")).join("results");
            let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/programs/two_results.c");
            common::compile(cc, &[level], &file, &program).unwrap();
            let (_, code) = decompile(&program);
            // On ARM64, both parts of `mixed` are in registers for whole numbers.
            for name in ["cut", "divide", "again", "turn", "triple", "mean"] {
                let start = format!("{name}(");
                let line = code.lines().find(|l| l.contains(&start) && l.ends_with(')') && !l.starts_with(' ')).unwrap();
                assert!(line.contains("result2"), "{cc} {level}: {line}");
            }
            assert!(!code.contains("not set"), "{cc} {level}: {code}");
            // Only a table leads to this one.
            assert!(!code.contains("void add(") && !code.contains("result3"), "{cc} {level}: {code}");
        }
    }
}
