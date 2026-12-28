//! The commands, as a user runs them.

mod common;

use bgh::image::Image;
use bgh::model::Program;
use std::path::{Path, PathBuf};
use std::process::Command;

fn bgh(args: &[&str]) -> (bool, String, String) {
    let done = Command::new(env!("CARGO_BIN_EXE_bgh")).args(args).output().unwrap();
    let text = |b: Vec<u8>| String::from_utf8_lossy(&b).into_owned();
    (done.status.success(), text(done.stdout), text(done.stderr))
}

fn build(test: &str, program: &str, flags: &[&str]) -> Option<PathBuf> {
    Some(build_with(common::compiler()?, test, program, flags))
}

fn build_with(cc: &str, test: &str, program: &str, flags: &[&str]) -> PathBuf {
    let source = common::programs().into_iter().find(|p| p.ends_with(program)).unwrap();
    let out = common::scratch(test).join("program.exe");
    common::compile(cc, flags, &source, &out).unwrap();
    out
}

#[test]
fn every_command_answers() {
    let Some(file) = build("commands", "control.c", &["-O0"]) else { return };
    let file = file.to_str().unwrap();
    let (ok, text, _) = bgh(&["identify", file]);
    assert!(ok && text.contains("Architecture  x64") && text.contains("Language      C "), "{text}");
    let (ok, text, _) = bgh(&["functions", file]);
    assert!(ok && text.contains(" classify\n") && !text.contains("_start"), "{text}");
    let (ok, text, _) = bgh(&["functions", file, "--all"]);
    assert!(ok && text.lines().count() > 10, "{text}");
    let (ok, text, _) = bgh(&["disasm", file, "--function", "gcd"]);
    assert!(ok && text.starts_with("gcd:") && text.contains("idiv") && !text.contains("main:"), "{text}");
    let (ok, text, _) = bgh(&["decompile", file, "--function", "gcd"]);
    assert!(ok && text.contains("return gcd(a2, a1 % a2);"), "{text}");
    let (ok, text, _) = bgh(&["packs", "list"]);
    assert!(ok && text.starts_with("C "), "{text}");
    for command in [&["identify", file][..], &["functions", file], &["disasm", file], &["decompile", file], &["behaviours", file], &["packs", "list"]] {
        let (ok, text, _) = bgh(&[command, &["--json"]].concat());
        assert!(ok && text.starts_with(['{', '[']) && text.trim_end().ends_with(['}', ']']), "{command:?}: {text}");
    }
}

#[test]
fn decompile_keeps_existing_files() {
    let Some(file) = build("existing", "control.c", &["-O0"]) else { return };
    let out = file.with_file_name("out");
    let args = ["decompile", file.to_str().unwrap(), "--out", out.to_str().unwrap()];
    assert!(bgh(&args).0);
    std::fs::write(out.join("program.c"), "edited").unwrap();
    let (ok, _, error) = bgh(&args);
    assert!(!ok && error.contains("already exists"), "{error}");
    assert_eq!(std::fs::read_to_string(out.join("program.c")).unwrap(), "edited");
    assert!(bgh(&[&args[..], &["--force"]].concat()).0);
    assert_ne!(std::fs::read_to_string(out.join("program.c")).unwrap(), "edited");
}

#[test]
fn problems_give_a_clear_error() {
    let dir = common::scratch("problems");
    let text = dir.join("text");
    std::fs::write(&text, "hello").unwrap();
    let missing = dir.join("missing");
    for (args, expected) in [
        (&["identify", text.to_str().unwrap()][..], "not a Windows PE or Linux ELF file"),
        (&["identify", missing.to_str().unwrap()], "cannot read"),
        (&["identify"], "which file?"),
        (&["explode"], "not understood"),
        (&["identify", "x", "--colour"], "unknown option"),
    ] {
        let (ok, _, error) = bgh(args);
        assert!(!ok && error.contains(expected) && !error.contains("panicked"), "{args:?}: {error}");
    }
}

#[test]
fn limits_stop_the_analysis() {
    // This program is large enough to need more than 20 MB.
    let me = env!("CARGO_BIN_EXE_bgh");
    let (ok, _, error) = bgh(&["decompile", me, "--memory-limit", "20"]);
    assert!(!ok && error.contains("more than 20 MB") && error.contains("--memory-limit"), "{error}");
    let (ok, _, error) = bgh(&["decompile", me, "--time-limit", "1"]);
    assert!(!ok && error.contains("more than 1 seconds"), "{error}");
}

#[test]
fn stripped_programs_keep_their_functions() {
    let native = common::compiler();
    let mut compilers: Vec<(&str, &str)> = native.into_iter().map(|c| (c, "-g0")).collect();
    compilers.extend(native.filter(|c| common::makes_x86(c)).map(|c| (c, "-m32")));
    let others = ["x86_64-w64-mingw32-gcc", "i686-w64-mingw32-gcc", "aarch64-linux-gnu-gcc"];
    compilers.extend(others.into_iter().filter(|c| common::installed(c)).map(|c| (c, "-g0")));
    for (cc, target) in compilers {
        let full = build_with(cc, "full", "calls.c", &["-O0", target]);
        compare_stripped(&full, &build_with(cc, "stripped", "calls.c", &["-O0", target, "-s"]));
    }
}

/// Nothing calls these functions by their address, and no table for exceptions
/// lists them: only the data does.
#[test]
fn functions_of_a_table_are_found() {
    const SOURCE: &str = "
        #include <stdio.h>
        static int first(int n) { return n * 7 + 1; }
        static int second(int n) { while (n > 100) n /= 3; return n; }
        static int third(int n) { return printf(\"%d\\n\", n); }
        struct command { const char *name; int (*run)(int); };
        struct command commands[] = { { \"first\", first }, { \"second\", second }, { \"third\", third } };
        int main(int argc, char **argv) { return commands[argc % 3].run(argc); }";
    let dir = common::scratch("table");
    std::fs::write(dir.join("table.c"), SOURCE).unwrap();
    let native = common::compiler();
    let mut compilers: Vec<(&str, &str)> = native.into_iter().map(|c| (c, "-g0")).collect();
    compilers.extend(native.filter(|c| common::makes_x86(c)).map(|c| (c, "-m32")));
    let others = ["x86_64-w64-mingw32-gcc", "i686-w64-mingw32-gcc", "aarch64-linux-gnu-gcc"];
    compilers.extend(others.into_iter().filter(|c| common::installed(c)).map(|c| (c, "-g0")));
    for (cc, target) in compilers {
        for level in ["-Os", "-O2"] {
            let flags = [level, target, "-fno-asynchronous-unwind-tables", "-fno-unwind-tables"];
            let build = |name: &str, more: &[&str]| {
                let out = dir.join(name);
                common::compile(cc, &[&flags, more].concat(), &dir.join("table.c"), &out).unwrap();
                Image::load(&std::fs::read(out).unwrap()).unwrap()
            };
            let full = build("full.exe", &[]);
            let program = Program::analyse(build("stripped.exe", &["-s"]));
            for name in ["first", "second", "third"] {
                let s = full.symbols.iter().find(|s| s.name.trim_start_matches('_') == name).unwrap();
                let found = program.own_functions().any(|f| f.addr == s.addr);
                assert!(found, "{cc} {flags:?}: {name} at 0x{:x} was not found", s.addr);
            }
        }
    }
}

/// Reading the same file twice must give the same text.
#[test]
fn the_result_is_always_the_same() {
    let Some(file) = build("same", "patterns.c", &["-O2"]) else { return };
    let text = || bgh(&["decompile", file.to_str().unwrap()]).1;
    let first = text();
    assert!(!first.is_empty());
    for _ in 0..4 {
        assert!(text() == first, "two runs gave different results");
    }
}

fn compare_stripped(full: &Path, stripped: &Path) {
    let functions = |path: &Path| {
        let program = Program::analyse(Image::load(&std::fs::read(path).unwrap()).unwrap());
        program.own_functions().map(|f| (f.addr, f.name.clone())).collect::<Vec<_>>()
    };
    let found = functions(stripped);
    for (addr, name) in functions(full) {
        assert!(found.iter().any(|f| f.0 == addr), "{name} at 0x{addr:x} was not found");
    }
    assert!(found.iter().any(|f| f.1 == "main"), "main was not recognised");
}

/// Adding a language must not need a change outside its pack.
#[test]
fn the_core_names_no_language() {
    let names = ["rust", "golang", "csharp", "c#", "vb6", "cpp", "c++", "msvbvm60", "pascal", "fpc"];
    let mut stack = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
    while let Some(path) = stack.pop() {
        if path.is_dir() {
            if !path.ends_with("packs") {
                stack.extend(std::fs::read_dir(path).unwrap().map(|f| f.unwrap().path()));
            }
            continue;
        }
        if path.extension().is_none_or(|e| e != "rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap().to_lowercase();
        let words = text.split(|c: char| !(c.is_alphanumeric() || "_#+".contains(c)));
        for word in words {
            assert!(!names.contains(&word), "{} mentions {word}", path.display());
        }
    }
}

/// Gives the section of the code another name.
fn renamed(bytes: &[u8], name: &[u8; 8]) -> Vec<u8> {
    let mut out = bytes.to_vec();
    let at = bytes.windows(8).position(|w| w == b".text\0\0\0").unwrap();
    out[at..at + 8].copy_from_slice(name);
    out
}

/// Replaces the code with bytes that say nothing, as a tool that encrypts does.
fn encrypted(bytes: &[u8]) -> Vec<u8> {
    let mut out = bytes.to_vec();
    let at = bytes.windows(8).position(|w| w == b".text\0\0\0").unwrap();
    let number = |i: usize| u32::from_le_bytes(bytes[at + i..at + i + 4].try_into().unwrap()) as usize;
    let (size, start) = (number(16), number(20));
    let mut state = 1u32;
    for b in &mut out[start..start + size] {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
        *b = (state >> 16) as u8;
    }
    out
}

#[test]
fn compilers_and_packed_programs_are_told() {
    let dir = common::scratch("origin");
    let source = common::programs().into_iter().find(|p| p.ends_with("control.c")).unwrap();
    if let Some(cc) = common::compiler() {
        let file = dir.join("linux");
        common::compile(cc, &["-O0"], &source, &file).unwrap();
        let (ok, text, _) = bgh(&["identify", file.to_str().unwrap()]);
        assert!(ok && text.contains("Made with ") && !text.contains("Packed"), "{text}");
    }
    let cc = "x86_64-w64-mingw32-gcc";
    if !common::installed(cc) {
        return;
    }
    let file = dir.join("plain.exe");
    common::compile(cc, &["-O1"], &source, &file).unwrap();
    let (ok, text, _) = bgh(&["identify", file.to_str().unwrap()]);
    assert!(ok && text.contains("Made with     GCC (GNU) ") && !text.contains("Packed"), "{text}");

    let plain = std::fs::read(&file).unwrap();
    // What unpacks a program imports little, so this one has no library.
    let alone = dir.join("alone.c");
    std::fs::write(&alone, "__attribute__((section(\".text\"))) const unsigned char room[8192] = {1};\nint start(void) { return room[5]; }\n").unwrap();
    common::compile(cc, &["-O1", "-nostdlib", "-Wl,-e,start"], &alone, &file).unwrap();
    let alone = std::fs::read(&file).unwrap();
    for (bytes, tool) in [(renamed(&plain, b"UPX1\0\0\0\0"), "with UPX"), (renamed(&plain, b".vmp0\0\0\0"), "with VMProtect"), (encrypted(&alone), "looks compressed or encrypted")] {
        std::fs::write(&file, bytes).unwrap();
        let (_, _, warnings) = bgh(&["functions", file.to_str().unwrap()]);
        assert!(warnings.contains("packed or protected") && warnings.contains(tool), "{tool}: {warnings}");
        let (ok, text, _) = bgh(&["identify", file.to_str().unwrap(), "--json"]);
        assert!(ok && text.contains("\"packed\": true"), "{text}");
    }
}

#[test]
fn functions_of_windows_have_their_parameters() {
    let dir = common::scratch("windows-functions");
    let source = dir.join("disk.c");
    let text = "#include <windows.h>\n__attribute__((noinline)) int room(const wchar_t *disk) {\n    DWORD serial = 0, longest, flags; wchar_t name[64];\n    \
        if (!GetVolumeInformationW(disk, name, 64, &serial, &longest, &flags, NULL, 0)) return 0;\n    SetConsoleTitleW(name);\n    return (int)serial;\n}\n\
        int main(void) { return room(L\"C:\\\\\"); }\n";
    std::fs::write(&source, text).unwrap();
    for cc in ["x86_64-w64-mingw32-gcc", "i686-w64-mingw32-gcc"].into_iter().filter(|c| common::installed(c)) {
        let file = dir.join("disk.exe");
        common::compile(cc, &["-O1", "-s"], &source, &file).unwrap();
        let (ok, text, _) = bgh(&["decompile", file.to_str().unwrap()]);
        let call = text.lines().find(|l| l.contains("GetVolumeInformationW(")).unwrap_or_else(|| panic!("{cc}: {text}"));
        assert!(ok && call.contains(", NULL, 0)") && call.matches('&').count() >= 3 && call.contains(", 64, "), "{cc}: {call}");
        assert!(text.contains("SetConsoleTitleW(") && text.contains("#include <windows.h>"), "{cc}: {text}");
    }
}
