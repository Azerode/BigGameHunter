//! Compiles each test program, decompiles it, compiles the result, and checks
//! that both print the same. The output does not have to compile for readers;
//! this is the strictest check that its logic is right.

mod common;

use std::path::Path;
use std::process::Command;

const BGH: &str = env!("CARGO_BIN_EXE_bgh");

fn output(command: &mut Command) -> Result<String, String> {
    let done = command.output().map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&done.stdout).replace('\r', "");
    match done.status.code() {
        Some(_) => Ok(text),
        None => Err(format!("stopped by the system after printing {text:?}")),
    }
}

fn wine() -> Option<&'static str> {
    ["wine64", "/usr/lib/wine/wine64", "wine"].into_iter().find(|w| common::installed(w))
}

/// Runs a Windows program with Wine when this system is not Windows.
fn run(program: &Path, windows: bool) -> Result<String, String> {
    if !windows || cfg!(windows) {
        return output(&mut Command::new(program));
    }
    let home = common::scratch("wine");
    let mut wine = Command::new(wine().unwrap());
    wine.arg(program).env_clear().env("PATH", std::env::var_os("PATH").unwrap_or_default());
    output(wine.env("HOME", &home).env("WINEPREFIX", home.join("prefix")).env("WINEDEBUG", "-all"))
}

/// `goto` is accepted only in optimised programs.
fn round_trip(test: &str, compiler: &str, flags: &[&str], windows: bool) {
    let native = common::compiler().unwrap();
    let dir = common::scratch(test);
    let optimised = !flags.contains(&"-O0");
    let mut failures = Vec::new();
    for source in common::programs() {
        let name = source.file_stem().unwrap().to_string_lossy().into_owned();
        let result = (|| {
            let original = dir.join(format!("{name}.exe"));
            common::compile(compiler, flags, &source, &original)?;
            let expected = run(&original, windows)?;
            if expected.is_empty() {
                return Err("the original program printed nothing".to_string());
            }
            let out = dir.join(&name);
            let done = Command::new(BGH).arg("decompile").arg(&original).arg("--out").arg(&out).output().unwrap();
            if !done.status.success() {
                return Err(String::from_utf8_lossy(&done.stderr).into_owned());
            }
            let text = std::fs::read_to_string(out.join("program.c")).unwrap();
            for sign in ["goto ", "unknown value", "// Incomplete"].into_iter().skip(usize::from(optimised)) {
                if text.contains(sign) {
                    let mut around = String::new();
                    for part in text.split("\n\n").filter(|p| p.contains(sign)) {
                        around.extend(part.lines().take(12).flat_map(|l| ["\n    ", l]));
                    }
                    return Err(format!("the C contains `{sign}`:{around}"));
                }
            }
            let again = dir.join(format!("{name}-again.exe"));
            // GCC 14 refuses function pointers of another type, which earlier versions accept.
            let flags = ["-std=gnu17", "-fpermissive", "-fwrapv", "-fno-strict-aliasing"];
            common::compile(native, &flags, &out.join("program.c"), &again)?;
            let got = run(&again, false)?;
            if got == expected { Ok(()) } else { Err(format!("expected:\n{expected}\ngot:\n{got}")) }
        })();
        if let Err(e) = result {
            failures.push(format!("{name}: {e}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn programs_of_this_system() {
    if let Some(cc) = common::compiler() {
        round_trip("native", cc, &["-O0"], cfg!(windows));
        round_trip("native-o1", cc, &["-O1"], cfg!(windows));
        round_trip("native-o2", cc, &["-O2"], cfg!(windows));
    }
}

#[test]
fn clang_programs() {
    if cfg!(windows) || !common::installed("clang") || common::compiler().is_none() {
        eprintln!("skipped: no Clang");
        return;
    }
    round_trip("clang", "clang", &["-O0"], false);
    round_trip("clang-o1", "clang", &["-O1"], false);
    round_trip("clang-o2", "clang", &["-O2"], false);
}

#[test]
fn windows_programs_on_linux() {
    let cc = "x86_64-w64-mingw32-gcc";
    if cfg!(windows) || !common::installed(cc) || wine().is_none() || common::compiler().is_none() {
        eprintln!("skipped: no Windows compiler, or no Wine");
        return;
    }
    round_trip("windows", cc, &["-O0"], true);
    round_trip("windows-o2", cc, &["-O2"], true);
}
