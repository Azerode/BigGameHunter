//! Behaviours, traces and hidden texts. The programs of these tests are
//! compiled and read, never run.

mod common;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

const LEVELS: [&str; 5] = ["-O0", "-O1", "-O2", "-O3", "-Os"];

fn bgh(args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_bgh")).args(args).output().unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

/// One program, built by all the compilers installed among some.
fn builds(name: &str, source: &str, compilers: &[&str], libraries: &[&str]) -> Vec<PathBuf> {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/behaviours").join(source);
    let dir = common::scratch(name);
    let mut out = Vec::new();
    for cc in compilers.iter().filter(|cc| common::installed(cc)) {
        for level in LEVELS {
            let file = dir.join(format!("{cc}{level}.exe"));
            let made = Command::new(cc).args(["-w", level]).arg(&source).arg("-o").arg(&file).args(libraries).status();
            assert!(made.unwrap().success(), "{cc} {level}");
            out.push(file);
        }
    }
    out
}

/// The short name of each behaviour, with the functions that show it.
fn found(text: &str) -> BTreeSet<(String, String)> {
    let mut out = BTreeSet::new();
    let mut id = String::new();
    for line in text.lines().take_while(|l| !l.starts_with("Honest programs") && !l.starts_with("No behaviour")) {
        if !line.starts_with(' ') {
            id = line.rsplit('(').next().unwrap_or_default().trim_end_matches(')').to_string();
        } else if let Some(rest) = line.strip_prefix("  0x") {
            // 32-bit Windows writes `_name`.
            let name = rest.split_whitespace().nth(1).unwrap().trim_start_matches('_');
            out.insert((id.clone(), name.to_string()));
        }
    }
    out
}

fn check(file: &Path, behaviours: &[(&str, &str)], traces: &[&str]) {
    let text = bgh(&["behaviours", file.to_str().unwrap()]);
    let expected: BTreeSet<(String, String)> = behaviours.iter().map(|(b, f)| (b.to_string(), f.to_string())).collect();
    assert_eq!(found(&text), expected, "{}:\n{text}", file.display());
    for t in traces {
        assert!(text.lines().any(|l| l.starts_with(&format!("  {t}   ("))), "{}: {t} is missing in\n{text}", file.display());
    }
}

#[test]
fn behaviours_of_windows_programs() {
    let compilers: &[&str] = if cfg!(windows) { &["gcc"] } else { &["x86_64-w64-mingw32-gcc", "i686-w64-mingw32-gcc"] };
    let behaviours = [
        ("startup", "starts_with_the_system"),
        ("injection", "enters_another"),
        ("memory", "enters_another"),
        ("download", "downloads"),
        ("keyboard", "watches_keys"),
        ("debugger", "looks_for_debugger"),
        ("names", "asks_by_hidden_name"),
        ("backups", "deletes_backups"),
    ];
    let traces = [
        "http://example.org/setup.exe",
        "files.example.com",
        "192.0.2.7",
        "port 8443",
        "vssadmin delete shadows /all",
        r"Software\Microsoft\Windows\CurrentVersion\Run",
        r"Global\only-one-copy",
    ];
    for file in builds("behaviours-windows", "windows.c", compilers, &["-lws2_32", "-lwininet", "-lurlmon"]) {
        check(&file, &behaviours, &traces);
        // The C still compiles, with the headers that all these functions need.
        let out = file.with_extension("src");
        bgh(&["decompile", file.to_str().unwrap(), "--out", out.to_str().unwrap(), "--force"]);
        let name = file.file_name().unwrap().to_str().unwrap();
        let cc = &name[..name.rfind("-O").unwrap()];
        // Handles are all `void *` here, and GCC 14 refuses what GCC 13 only
        // warned about when a function wants a pointer to one of its own kind.
        common::compile(cc, &["-c", "-Wno-error=incompatible-pointer-types"], &out.join("program.c"), &out.join("program.o")).unwrap_or_else(|e| panic!("{name}: {e}"));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn behaviours_of_linux_programs() {
    let behaviours = [
        ("startup", "starts_with_the_system"),
        ("injection", "enters_another"),
        ("debugger", "looks_for_debugger"),
        ("memory", "code_in_memory"),
        ("shell", "gives_commands"),
    ];
    for file in builds("behaviours-linux", "linux.c", &["gcc", "clang", "aarch64-linux-gnu-gcc"], &[]) {
        check(&file, &behaviours, &["/bin/sh", "/etc/cron.d/example", "/etc/hosts"]);
    }
}

#[test]
fn hidden_texts_are_found() {
    let compilers: &[&str] = if cfg!(windows) { &["gcc"] } else { &["gcc", "clang", "aarch64-linux-gnu-gcc", "x86_64-w64-mingw32-gcc", "i686-w64-mingw32-gcc"] };
    let expected = [
        "http://example.org/one",
        "connect 192.0.2.7:4444",
        "cmd.exe /c whoami",
        "a longer secret, with RC4",
        "first entry",
        "second entry",
        "third entry",
        "wide text here",
        "/etc/built.conf",
        "decrypted on the spot",
    ];
    for file in builds("behaviours-hidden", "hidden.c", compilers, &[]) {
        // None of them is in the file.
        let bytes = std::fs::read(&file).unwrap();
        let out = file.with_extension("src");
        let path = file.to_str().unwrap();
        bgh(&["decompile", path, "--out", out.to_str().unwrap(), "--force"]);
        let source = std::fs::read_to_string(out.join("program.c")).unwrap();
        let list = bgh(&["behaviours", path]);
        for text in expected {
            assert!(!bytes.windows(text.len()).any(|w| w == text.as_bytes()), "{path}: {text}");
            assert!(source.contains(&format!("// text made here: \"{text}\"")), "{path}: {text} is missing in the C");
            assert!(list.contains(&format!("\n  {text}\n")), "{path}: {text} is missing in\n{list}");
        }
        assert!(list.contains("192.0.2.7:4444") && list.contains("not visible in the file"), "{path}:\n{list}");
        // Nothing else is taken for a text.
        let section = list.split("Texts that the code decrypts").nth(1).unwrap();
        let others: Vec<&str> = section.lines().skip(1).filter(|l| !l.starts_with("    ") && !expected.contains(&l.trim())).collect();
        assert!(others.is_empty(), "{path}: {others:?}");
    }
}
