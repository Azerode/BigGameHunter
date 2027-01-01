//! Recognition of the library functions included in a program.

mod common;

use bgh::image::{Image, SymbolKind};
use bgh::model::Program;
use bgh::packs;
use bgh::signatures::{self, Set};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

fn bgh(args: &[&str]) -> (bool, String, String) {
    let done = Command::new(env!("CARGO_BIN_EXE_bgh")).args(args).output().unwrap();
    let text = |b: Vec<u8>| String::from_utf8_lossy(&b).into_owned();
    (done.status.success(), text(done.stdout), text(done.stderr))
}

/// Signatures of the C library that a compiler puts in static programs.
fn system_library(cc: &str, flags: &[&str]) -> Option<Set> {
    let known = |n: &str| packs::all().iter().any(|p| p.header(n).is_some());
    let mut read = Vec::new();
    for name in ["libc.a", "libgcc.a", "libgcc_eh.a"] {
        let done = Command::new(cc).args(flags).arg(format!("-print-file-name={name}")).output().ok()?;
        let path = PathBuf::from(String::from_utf8(done.stdout).ok()?.trim());
        match std::fs::read(path) {
            Ok(bytes) => read.push(signatures::read(&bytes, &known).unwrap()),
            Err(_) if name == "libc.a" => return None,
            Err(_) => {}
        }
    }
    Some(Set::new("system", read[0].target, &read))
}

/// The symbols removed from a program tell which names are right.
#[test]
fn library_functions_get_their_name_and_are_hidden() {
    let mut compilers: Vec<(&str, &[&str])> = Vec::new();
    if let Some(cc) = common::compiler().filter(|_| cfg!(target_os = "linux")) {
        compilers.push((cc, &["-O2"]));
        compilers.extend(Some((cc, &["-O2", "-m32"][..])).filter(|_| common::makes_x86(cc)));
    }
    for cc in ["musl-gcc", "aarch64-linux-gnu-gcc"] {
        compilers.extend(Some((cc, &["-O1"][..])).filter(|_| common::installed(cc)));
    }
    let source = common::programs().into_iter().find(|p| p.ends_with("calls.c")).unwrap();
    for (i, (cc, flags)) in compilers.into_iter().enumerate() {
        let Some(set) = system_library(cc, flags) else {
            eprintln!("skipped: {cc} has no static C library");
            continue;
        };
        let dir = common::scratch(&format!("static{i}"));
        let read = |name: &str, more: &[&str]| {
            common::compile(cc, &[flags, &["-static"], more].concat(), &source, &dir.join(name)).unwrap();
            Image::load(&std::fs::read(dir.join(name)).unwrap()).unwrap()
        };
        common::compile(cc, &[flags, &["-c"]].concat(), &source, &dir.join("own.o")).unwrap();
        let own = signatures::read(&std::fs::read(dir.join("own.o")).unwrap(), &|_| false).unwrap();
        let own: BTreeSet<&str> = own.functions.iter().flat_map(|f| &f.names).map(String::as_str).collect();
        let mut truth: BTreeMap<u64, BTreeSet<String>> = BTreeMap::new();
        for s in read("full", &[]).symbols {
            if matches!(s.kind, SymbolKind::Function) {
                truth.entry(s.addr).or_default().insert(s.name.replace(|c: char| !c.is_alphanumeric(), "_"));
            }
        }
        let program = Program::with_signatures(read("stripped", &["-s"]), vec![set]);
        let shown: BTreeSet<u64> = program.own_functions().map(|f| f.addr).collect();
        let (mut named, mut library, mut left) = (0, 0, Vec::new());
        for f in program.functions.values() {
            let Some(names) = truth.get(&f.addr) else { continue };
            if names.iter().any(|n| own.contains(n.as_str())) {
                assert!(shown.contains(&f.addr), "{cc} {flags:?}: {names:?} is hidden as {}", f.name);
                continue;
            }
            library += 1;
            if shown.contains(&f.addr) {
                left.push(names);
            }
            if !f.name.starts_with("sub_") {
                named += 1;
                // Static functions can share a name; the address tells them apart.
                let name = f.name.trim_end_matches(&format!("_{:x}", f.addr)).trim_end_matches("_resolver");
                // `__strlen_generic` is one of the versions of `strlen`.
                let version = |n: &String| n.trim_start_matches('_').starts_with(&format!("{name}_"));
                assert!(names.contains(name) || names.iter().any(version), "{cc} {flags:?}: {names:?} is named {name}");
            }
        }
        assert!(library > 20 && named * 3 > library * 2, "{cc} {flags:?}: {named} of {library} functions have a name");
        assert!(left.len() < 8, "{cc} {flags:?}: these functions are shown: {left:?}");
    }
}

const LIBRARY: &str = "
int checksum(const unsigned char *data, int size, int seed) {
    for (int i = 0; i < size; i++) seed = (seed << 5) ^ (seed >> 3) ^ data[i] * 31;
    return seed;
}
int combine(const unsigned char *data, int size) {
    int left = checksum(data, size / 2, 17), right = checksum(data + size / 2, size - size / 2, 91);
    return left > right ? left * 3 - right : right * 5 + left;
}";
const PROGRAM: &str = "
#include <stdio.h>
#include <string.h>
int combine(const unsigned char *data, int size);
int main(int argc, char **argv) {
    printf(\"%d\\n\", combine((const unsigned char *)argv[0], (int)strlen(argv[0])));
    return argc;
}";

#[test]
fn a_library_of_the_user_is_recognised() {
    let Some(cc) = common::compiler() else { return };
    let dir = common::scratch("own-library");
    let path = |name: &str| dir.join(name).to_str().unwrap().to_string();
    let (object, program, learnt) = (path("library.o"), path("program.exe"), path("library.sig"));
    std::fs::write(dir.join("library.c"), LIBRARY).unwrap();
    std::fs::write(dir.join("program.c"), PROGRAM).unwrap();
    common::compile(cc, &["-O1", "-c"], &dir.join("library.c"), Path::new(&object)).unwrap();
    common::compile(cc, &["-O1", "-s", &object], &dir.join("program.c"), Path::new(&program)).unwrap();

    let learn = ["signatures", &object, "--name", "Checksums", "--out", &learnt];
    let (ok, text, error) = bgh(&learn);
    assert!(ok && text.starts_with("2 signatures of Checksums"), "{text}{error}");
    let (ok, _, error) = bgh(&learn);
    assert!(!ok && error.contains("already exists"), "{error}");
    assert!(bgh(&[&learn[..], &["--force"]].concat()).0);

    let with = ["--signatures", &learnt];
    let (_, before, _) = bgh(&["functions", &program]);
    let (_, after, _) = bgh(&[&["functions", &program][..], &with].concat());
    assert_eq!(before.lines().count(), after.lines().count() + 2, "{before}{after}");
    let (_, code, _) = bgh(&[&["decompile", &program][..], &with].concat());
    assert!(code.contains("combine(") && !code.contains("checksum("), "{code}");
    let (_, text, _) = bgh(&[&["identify", &program][..], &with].concat());
    assert!(text.contains("Checksums, 2 functions recognised"), "{text}");
    let (_, text, _) = bgh(&[&["identify", &program, "--json"][..], &with].concat());
    assert!(text.contains("\"library\": \"Checksums\""), "{text}");
}

/// Only some functions are the same in another build of a library. Those between
/// them belong to it too, but the program does not.
#[test]
fn another_build_of_a_library_is_hidden_too() {
    let Some(cc) = common::compiler() else { return };
    let dir = common::scratch("other-build");
    let path = |name: &str| dir.join(name).to_str().unwrap().to_string();
    let part = |i: usize| {
        let sum: String = (1..8).map(|k| format!("    v[{}] = v[{k}] * {} + n;\n", (i + k) % 9, i * 10 + k)).collect();
        format!("int part{i}(int *v, int n) {{\n{sum}    return v[n & 7] ^ {i};\n}}\n")
    };
    let own = "#include <stdio.h>
        __attribute__((noinline)) int first(int *v) { return v[0] * 77 + printf(\"%d\", v[1]); }
        __attribute__((noinline)) int second(int *v) { return v[2] * 55 - printf(\"%d!\", v[3]); }
        int main(int argc, char **argv) { int v[9] = {argc}; return first(v) + second(v); }";
    std::fs::write(dir.join("whole.c"), (0..300).map(part).collect::<String>()).unwrap();
    std::fs::write(dir.join("some.c"), (0..300).step_by(5).map(part).collect::<String>()).unwrap();
    std::fs::write(dir.join("own.c"), own).unwrap();
    for name in ["whole", "some"] {
        common::compile(cc, &["-O1", "-c"], &dir.join(format!("{name}.c")), &dir.join(format!("{name}.o"))).unwrap();
    }
    let (whole, learnt, program) = (path("whole.o"), path("some.sig"), path("program.exe"));
    common::compile(cc, &["-O1", "-s", &whole], &dir.join("own.c"), Path::new(&program)).unwrap();
    assert!(bgh(&["signatures", &path("some.o"), "--name", "Parts", "--out", &learnt]).0);
    let (_, text, _) = bgh(&["functions", &program, "--signatures", &learnt]);
    assert!(text.lines().count() < 110, "{text}");
    let out = path("out");
    assert!(bgh(&["decompile", &program, "--signatures", &learnt, "--out", &out]).0);
    let code = std::fs::read_to_string(dir.join("out/program.c")).unwrap();
    assert!(code.contains("* 77") && code.contains("* 55"), "{code}");
}

#[test]
fn wrong_libraries_give_a_clear_error() {
    let dir = common::scratch("wrong-libraries");
    let (text, out) = (dir.join("text"), dir.join("out"));
    std::fs::write(&text, "hello").unwrap();
    let (text, out) = (text.to_str().unwrap(), out.to_str().unwrap());
    let me = env!("CARGO_BIN_EXE_bgh");
    for args in [&["signatures", text, "--out", out][..], &["signatures", me], &["signatures"], &["identify", me, "--signatures", text]] {
        let (ok, _, error) = bgh(args);
        assert!(!ok && error.starts_with("bgh: ") && !error.contains("panicked"), "{args:?}: {error}");
        assert!(!Path::new(out).exists());
    }
}
