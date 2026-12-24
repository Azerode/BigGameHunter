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

/// The headers of the MinGW compiler for x64 also describe Windows on ARM64.
const WINDOWS_HEADERS: &str = "/usr/x86_64-w64-mingw32/include";

pub fn makes_windows_arm64() -> bool {
    ["clang", "ld.lld"].into_iter().all(installed)
        && Command::new("llvm-dlltool").output().is_ok()
        && Path::new(WINDOWS_HEADERS).exists()
}

/// Makes a program for Windows on ARM64 without any library for it: the C
/// functions come from a DLL that is only described here.
pub fn compile_windows_arm64(flags: &[&str], source: &Path, out: &Path) -> Result<(), String> {
    const FUNCTIONS: &str = "__acrt_iob_func calloc exit fprintf free malloc memcpy memmove memset printf putchar puts qsort sprintf sqrt sscanf strcat strchr strcmp strcpy strlen";
    let target = "--target=aarch64-w64-windows-gnu";
    let file = |extension| out.with_extension(extension);
    let write = |path: &Path, text: String| std::fs::write(path, text).map_err(|e| e.to_string());
    let run = |command: &mut Command| {
        let done = command.output().map_err(|e| e.to_string())?;
        if done.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&done.stderr).into_owned()) }
    };
    // Compilers call these two in every program that needs them.
    write(&file("s"), ".globl __main\n__main: ret\n.globl __chkstk\n__chkstk: ret\n".to_string())?;
    write(&file("def"), format!("LIBRARY msvcrt.dll\nEXPORTS\n{}\n", FUNCTIONS.replace(' ', "\n")))?;
    let plain = ["-D__MSVCRT_VERSION__=0x700", "-D__USE_MINGW_ANSI_STDIO=0", "-isystem", WINDOWS_HEADERS];
    run(Command::new("clang").arg(target).args(plain).args(flags).args(["-w", "-c", "-o"]).args([&file("o"), source]))?;
    run(Command::new("clang").args([target, "-c", "-o"]).args([file("start.o"), file("s")]))?;
    run(Command::new("llvm-dlltool").args(["-m", "arm64", "-d"]).arg(file("def")).arg("-l").arg(file("lib")))?;
    let inputs = [file("o"), file("start.o"), file("lib")];
    run(Command::new("ld.lld").args(["-m", "arm64pe", "-e", "main"]).args(inputs).arg("-o").arg(out))
}

/// The compiler for this system, or `None` with a message when there is none.
pub fn compiler() -> Option<&'static str> {
    let found = ["gcc", "clang"].into_iter().find(|c| installed(c));
    if found.is_none() {
        eprintln!("skipped: no C compiler");
    }
    found
}
