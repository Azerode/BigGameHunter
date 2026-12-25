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

/// Programs that only come back whole with their symbols.
pub fn records() -> Vec<PathBuf> {
    ["lists.c", "layouts.c"].map(|f| Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/records").join(f)).to_vec()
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
    let dir = Path::new(option_env!("CARGO_TARGET_TMPDIR").unwrap_or(concat!(env!("CARGO_MANIFEST_DIR"), "/target/tmp"))).join(name);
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

/// The headers of the MinGW compiler for x64 also describe the other systems.
const WINDOWS_HEADERS: &str = "/usr/x86_64-w64-mingw32/include";

/// Whether `compile_windows` works here.
pub fn makes_windows() -> bool {
    ["clang", "ld.lld"].into_iter().all(installed)
        && Command::new("llvm-dlltool").output().is_ok()
        && Path::new(WINDOWS_HEADERS).exists()
}

/// What Clang and its linker call the processors.
pub const WINDOWS_X64: [&str; 3] = ["x86_64", "i386:x86-64", "i386pep"];
pub const WINDOWS_X86: [&str; 3] = ["i686", "i386", "i386pe"];
pub const WINDOWS_ARM64: [&str; 3] = ["aarch64", "arm64", "arm64pe"];

/// Makes a program for Windows without any library for it: the C functions come
/// from a DLL that is only described here. With `-gcodeview` in the options,
/// its symbols go to a PDB file next to it.
pub fn compile_windows([cpu, machine, emulation]: [&str; 3], flags: &[&str], source: &Path, out: &Path) -> Result<(), String> {
    const FUNCTIONS: &str = "calloc exit fprintf free malloc memcpy memmove memset printf putchar puts qsort sprintf sqrt sscanf strcat strchr strcmp strcpy strlen";
    let target = &format!("--target={cpu}-w64-windows-gnu");
    let file = |extension| out.with_extension(extension);
    let write = |path: &Path, text: String| std::fs::write(path, text).map_err(|e| e.to_string());
    let run = |command: &mut Command| {
        let done = command.output().map_err(|e| e.to_string())?;
        if done.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&done.stderr).into_owned()) }
    };
    // Compilers call these in every program that needs them. Names for x86 have
    // one more underscore.
    let empty = ["__main", "___main", "__chkstk", "___chkstk_ms"].map(|n| format!(".globl {n}\n{n}: ret\n"));
    write(&file("s"), empty.concat())?;
    let arm64 = if cpu == "aarch64" { "__acrt_iob_func\n" } else { "" };
    write(&file("def"), format!("LIBRARY msvcrt.dll\nEXPORTS\n{arm64}{}\n", FUNCTIONS.replace(' ', "\n")))?;
    let plain = ["-D__MSVCRT_VERSION__=0x700", "-D__USE_MINGW_ANSI_STDIO=0", "-isystem", WINDOWS_HEADERS];
    run(Command::new("clang").arg(target).args(plain).args(flags).args(["-w", "-c", "-o"]).args([&file("o"), source]))?;
    run(Command::new("clang").args([target, "-c", "-o"]).args([file("start.o"), file("s")]))?;
    run(Command::new("llvm-dlltool").args(["-m", machine, "-d"]).arg(file("def")).arg("-l").arg(file("lib")))?;
    let mut link = Command::new("ld.lld");
    if flags.contains(&"-gcodeview") {
        link.arg(format!("--pdb={}", file("pdb").display()));
    }
    let entry = if cpu == "i686" { "_main" } else { "main" };
    let inputs = [file("o"), file("start.o"), file("lib")];
    run(link.args(["-m", emulation, "-e", entry]).args(inputs).arg("-o").arg(out))
}

/// The compiler for this system, or `None` with a message when there is none.
pub fn compiler() -> Option<&'static str> {
    let found = ["gcc", "clang"].into_iter().find(|c| installed(c));
    if found.is_none() {
        eprintln!("skipped: no C compiler");
    }
    found
}
