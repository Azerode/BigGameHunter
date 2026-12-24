//! Shared by the integration tests.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;

pub fn programs() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/programs");
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir).unwrap().map(|f| f.unwrap().path()).collect();
    out.sort();
    out
}

/// The program that only makes sense for 32-bit x86.
pub fn conventions() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/programs32/conventions.c")
}

/// Whether a compiler can make 32-bit programs here. This needs its 32-bit libraries.
pub fn makes_x86(compiler: &str) -> bool {
    let dir = scratch(&format!("x86-{compiler}-{:?}", std::thread::current().id()));
    let source = dir.join("empty.c");
    std::fs::write(&source, "#include <stdio.h>\nint main(void) { return 0; }").unwrap();
    let works = compile(compiler, &["-m32"], &source, &dir.join("empty")).is_ok();
    if !works {
        eprintln!("skipped: {compiler} makes no 32-bit programs here");
    }
    works
}

/// A new, empty directory for one test.
pub fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    drop(std::fs::remove_dir_all(&dir));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub fn installed(command: &str) -> bool {
    Command::new(command).arg("--version").output().is_ok_and(|o| o.status.success())
}

/// Runs a compiler and returns what it complained about.
pub fn compile(compiler: &str, flags: &[&str], source: &Path, out: &Path) -> Result<(), String> {
    let done = Command::new(compiler).args(flags).arg("-w").arg("-o").args([out, source]).arg("-lm").output();
    let done = done.map_err(|e| e.to_string())?;
    if done.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&done.stderr).into_owned()) }
}

/// The compiler for this system, or `None` with a message when there is none.
pub fn compiler() -> Option<&'static str> {
    let found = ["gcc", "clang"].into_iter().find(|c| installed(c));
    if found.is_none() {
        eprintln!("skipped: no C compiler");
    }
    found
}
