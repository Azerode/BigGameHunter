//! Compiles each test program, decompiles it, compiles the result, and checks
//! that both print the same. The output does not have to compile for readers;
//! this is the strictest check that its logic is right.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

const BGH: &str = env!("CARGO_BIN_EXE_bgh");

fn output(command: &mut Command) -> Result<String, String> {
    let done = command.output().map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&done.stdout).replace('\r', "");
    match done.status.code() {
        Some(_) => Ok(text),
        None => Err(format!("stopped by the system after printing {text:?}")),
    }
}

fn wine(x86: bool) -> Option<&'static str> {
    let names = if x86 { ["/usr/lib/wine/wine", "wine", "wine32"] } else { ["wine64", "/usr/lib/wine/wine64", "wine"] };
    names.into_iter().find(|w| common::installed(w))
}

/// What a test program is compiled for.
#[derive(Clone, Copy, PartialEq)]
struct Target {
    windows: bool,
    x86: bool,
    arm64: bool,
}

const NATIVE: Target = Target { windows: cfg!(windows), x86: false, arm64: false };
const X86: Target = Target { x86: true, ..NATIVE };
const WINDOWS: Target = Target { windows: true, ..NATIVE };
const WINDOWS_X86: Target = Target { windows: true, ..X86 };
const ARM64: Target = Target { arm64: true, ..NATIVE };
const WINDOWS_ARM64: Target = Target { windows: true, ..ARM64 };

/// Where the ARM64 C library is installed on Linux.
const ARM64_LIBRARY: &str = "/usr/aarch64-linux-gnu";

/// Runs a program for another system with Wine or QEMU.
fn run(program: &Path, target: Target) -> Result<String, String> {
    if target.arm64 {
        return output(Command::new("qemu-aarch64-static").args(["-L", ARM64_LIBRARY]).arg(program));
    }
    if !target.windows || cfg!(windows) {
        return output(&mut Command::new(program));
    }
    // Preparing its folder is the slow part, so all programs share it.
    static HOMES: [OnceLock<PathBuf>; 2] = [OnceLock::new(), OnceLock::new()];
    let name = if target.x86 { "wine32" } else { "wine" };
    let home = HOMES[usize::from(target.x86)].get_or_init(|| common::scratch(name));
    let mut wine = Command::new(wine(target.x86).unwrap());

    wine.arg(program).env_clear().env("PATH", std::env::var_os("PATH").unwrap_or_default());
    if target.x86 {
        wine.env("WINEARCH", "win32");
    }
    output(wine.env("HOME", home).env("WINEPREFIX", home.join("prefix")).env("WINEDEBUG", "-all"))
}

/// Asks for a PDB file. The other option means symbols inside the program.
const PDB: &str = "-gcodeview";

/// What some builds of GCC do without being asked.
const SSE3: &str = "-msse3";

/// Options for newer processors, the programs of `tests/packed` that need them,
/// and those of `tests/programs` that are tried with them.
const RECENT: [(&[&str], &[&str], &[&str]); 5] = [
    (&[SSE3], &["sse3.c"], &["two_results.c"]),
    (&["-msse4.2"], &["sse4.c"], &[]),
    (&["-mavx2", "-mfma", "-mbmi", "-mbmi2", "-mlzcnt", "-mmovbe"], &["avx2.c", "bits.c"], &["memory.c", "numbers.c", "patterns.c", "results.c", "two_results.c"]),
    (&["-maes", "-msha", "-mpclmul", "-msse4.2"], &["ciphers.c"], &[]),
    (&["-DREQUESTS"], &["requests.c"], &[]),
];

fn symbols(flags: &[&str]) -> bool {
    flags.iter().any(|f| ["-g", PDB].contains(f))
}

/// `goto` is not accepted in programs that are not optimised.
fn round_trip(test: &str, compiler: &str, flags: &[&str], target: Target) {
    let native = common::compiler().unwrap();
    let mut programs = common::programs();
    programs.extend(target.x86.then(common::conventions));
    if symbols(flags) {
        programs.extend(common::records());
    }
    if let Some((_, own, others)) = RECENT.iter().find(|r| flags.starts_with(r.0)) {
        programs.retain(|p| others.iter().any(|o| p.ends_with(o)));
        programs.extend(own.iter().map(|o| common::packed(o)));
    }
    if flags.contains(&PDB) {
        // These two need more than the functions of the system: `stdout`, and
        // for x86 the 64-bit divisions of the compiler. The third calls Windows.
        programs.retain(|p| !p.ends_with("calls.c") && !(target.x86 && p.ends_with("numbers.c")) && !p.ends_with("conventions.c"));
    }
    let dir = common::scratch(test);
    let optimised = !flags.contains(&"-O0");
    let mut failures = Vec::new();
    for source in programs {
        let name = source.file_stem().unwrap().to_string_lossy().into_owned();
        let result = (|| {
            let original = dir.join(format!("{name}.exe"));
            let expected = if target == WINDOWS_ARM64 {
                // Nothing runs these here, so the same source for this system gives the text.
                common::compile_windows(common::WINDOWS_ARM64, flags, &source, &original)?;
                let same = dir.join(format!("{name}-native"));
                common::compile("clang", &[], &source, &same)?;
                run(&same, NATIVE)?
            } else {
                match (flags.contains(&PDB), target.x86) {
                    (false, _) => common::compile(compiler, flags, &source, &original)?,
                    (true, false) => common::compile_windows(common::WINDOWS_X64, flags, &source, &original)?,
                    (true, true) => common::compile_windows(common::WINDOWS_X86, flags, &source, &original)?,
                }
                run(&original, target)?
            };
            if expected.is_empty() {
                return Err("the original program printed nothing".to_string());
            }
            let out = dir.join(&name);
            let done = Command::new(BGH).arg("decompile").arg(&original).arg("--out").arg(&out).output().unwrap();
            if !done.status.success() {
                return Err(String::from_utf8_lossy(&done.stderr).into_owned());
            }
            let text = std::fs::read_to_string(out.join("program.c")).unwrap();
            // GCC itself adds jumps to check 64-bit products in 32-bit code.
            let jumps = optimised || target.x86 && name == "patterns";
            for sign in ["goto ", "unknown value", "// Incomplete"].into_iter().skip(usize::from(jumps)) {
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
            let flags_in = flags;
            let mut flags = vec!["-std=gnu17", "-fpermissive", "-fwrapv", "-fno-strict-aliasing"];
            // This one calls Windows itself, and structures have another layout
            // there. The others only need the C library.
            let pdb = flags_in.contains(&PDB);
            let windows = target.windows && (name == "conventions" || pdb);
            if target.x86 {
                flags.extend(["-m32", "-msse2", "-mfpmath=sse"]);
            }
            // 32-bit Windows puts a `double` at a multiple of 8, and Linux of 4.
            if target.x86 && target.windows && !windows {
                flags.push("-malign-double");
            }
            let rebuilder = match (windows, pdb) {
                (false, _) => native,
                (true, false) => compiler,
                (true, true) if target.x86 => "i686-w64-mingw32-gcc",
                (true, true) => "x86_64-w64-mingw32-gcc",
            };
            common::compile(rebuilder, &flags, &out.join("program.c"), &again)?;
            let got = run(&again, if windows { target } else { NATIVE })?;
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
        round_trip("native", cc, &["-O0"], NATIVE);
        round_trip("native-o1", cc, &["-O1"], NATIVE);
        round_trip("native-o2", cc, &["-O2"], NATIVE);
    }
}

#[test]
fn programs_for_newer_processors() {
    let compilers = [common::compiler(), Some("clang").filter(|c| !cfg!(windows) && common::installed(c))];
    for cc in compilers.into_iter().flatten().filter(|_| cfg!(target_arch = "x86_64")) {
        for (n, (options, ..)) in RECENT.iter().enumerate().filter(|r| runs(r.1 .0)) {
            for flag in ["-O0", "-O2"] {
                round_trip(&format!("{cc}-recent{n}{flag}"), cc, &[options, &[flag][..]].concat(), NATIVE);
            }
        }
    }
}

/// Whether the processor and the system of this machine run programs with these
/// options.
#[cfg(target_arch = "x86_64")]
fn runs(options: &[&str]) -> bool {
    options.iter().all(|o| match *o {
        "-msse4.2" => std::is_x86_feature_detected!("sse4.2"),
        // GCC for Windows puts registers of 32 bytes at addresses that do not fit.
        "-mavx2" => !cfg!(windows) && std::is_x86_feature_detected!("avx2"),
        "-mfma" => std::is_x86_feature_detected!("fma"),
        "-mbmi2" => std::is_x86_feature_detected!("bmi2"),
        "-msha" => std::is_x86_feature_detected!("sha"),
        "-DREQUESTS" => cfg!(target_os = "linux"),
        _ => true,
    })
}

#[cfg(not(target_arch = "x86_64"))]
fn runs(_: &[&str]) -> bool {
    false
}

#[test]
fn clang_programs() {
    if cfg!(windows) || !common::installed("clang") || common::compiler().is_none() {
        eprintln!("skipped: no Clang");
        return;
    }
    round_trip("clang", "clang", &["-O0"], NATIVE);
    round_trip("clang-o1", "clang", &["-O1"], NATIVE);
    round_trip("clang-o2", "clang", &["-O2"], NATIVE);
}

/// The code of these programs has addresses in place of distances: the system
/// always puts them at the same place.
#[test]
fn programs_at_a_fixed_address() {
    if cfg!(windows) {
        return;
    }
    for cc in ["gcc", "clang"].into_iter().filter(|c| common::installed(c)) {
        for flag in ["-O0", "-O1", "-O2"] {
            round_trip(&format!("{cc}-fixed{flag}"), cc, &["-no-pie", "-fno-pie", flag], NATIVE);
        }
    }
}

#[test]
fn programs_with_symbols() {
    let compilers = [common::compiler(), Some("clang").filter(|c| !cfg!(windows) && common::installed(c))];
    for cc in compilers.into_iter().flatten() {
        for flag in ["-O0", "-O2"] {
            round_trip(&format!("{cc}-symbols{flag}"), cc, &["-g", flag], NATIVE);
            if common::makes_x86(cc) {
                round_trip(&format!("{cc}-symbols-x86{flag}"), cc, &["-g", "-m32", flag], X86);
            }
        }
    }
}

#[test]
fn programs_with_pdb_files() {
    if cfg!(windows) || !common::makes_windows() || common::compiler().is_none() {
        eprintln!("skipped: nothing makes PDB files here");
        return;
    }
    for flag in ["-O0", "-O2"] {
        if wine(false).is_some() {
            round_trip(&format!("pdb{flag}"), "clang", &["-g", PDB, flag], WINDOWS);
        }
        if wine(true).is_some() && common::compiler().is_some_and(common::makes_x86) {
            round_trip(&format!("pdb-x86{flag}"), "clang", &["-g", PDB, flag], WINDOWS_X86);
        }
    }
}

#[test]
fn windows_programs_on_linux() {
    let cc = "x86_64-w64-mingw32-gcc";
    if cfg!(windows) || !common::installed(cc) || wine(false).is_none() || common::compiler().is_none() {
        eprintln!("skipped: no Windows compiler, or no Wine");
        return;
    }
    round_trip("windows", cc, &["-O0"], WINDOWS);
    round_trip("windows-o2", cc, &["-O2"], WINDOWS);
}

#[test]
fn programs_of_32_bits() {
    let compilers = [common::compiler(), Some("clang").filter(|c| !cfg!(windows) && common::installed(c))];
    for cc in compilers.into_iter().flatten().filter(|c| common::makes_x86(c)) {
        for flag in ["-O0", "-O1", "-O2"] {
            // Clang starts a loop of `switches` before its table, on the end of another one.
            if (cc, flag) != ("clang", "-O1") {
                round_trip(&format!("{cc}-x86{flag}"), cc, &["-m32", flag], X86);
            }
        }
    }
}

#[test]
fn windows_programs_of_32_bits_on_linux() {
    let cc = "i686-w64-mingw32-gcc";
    let ready = !cfg!(windows) && common::installed(cc) && wine(true).is_some();
    if !ready || !common::compiler().is_some_and(common::makes_x86) {
        eprintln!("skipped: no 32-bit Windows compiler, or no 32-bit Wine");
        return;
    }
    for flag in ["-O0", "-O1", "-O2"] {
        round_trip(&format!("windows-x86{flag}"), cc, &[flag], WINDOWS_X86);
    }
}

#[test]
fn arm64_programs_on_linux() {
    if cfg!(windows) || !common::installed("qemu-aarch64-static") || common::compiler().is_none() {
        eprintln!("skipped: no QEMU");
        return;
    }
    let gcc = "aarch64-linux-gnu-gcc";
    if !common::installed(gcc) {
        eprintln!("skipped: no ARM64 compiler");
        return;
    }
    for flag in ["-O0", "-O1", "-O2", "-O3"] {
        round_trip(&format!("arm64{flag}"), gcc, &[flag], ARM64);
    }
    // Clang uses the library that comes with GCC.
    if common::installed("clang") {
        for flag in ["-O0", "-O1", "-O2"] {
            round_trip(&format!("clang-arm64{flag}"), "clang", &["--target=aarch64-linux-gnu", flag], ARM64);
        }
    }
}

#[test]
fn windows_arm64_programs() {
    if cfg!(windows) || !common::makes_windows() || common::compiler().is_none() {
        eprintln!("skipped: no compiler for Windows on ARM64");
        return;
    }
    for flag in ["-O0", "-O2"] {
        round_trip(&format!("windows-arm64{flag}"), "clang", &[flag], WINDOWS_ARM64);
    }
}
