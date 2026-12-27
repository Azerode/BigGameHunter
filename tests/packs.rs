//! What every language pack must respect. `docs/packs.md` explains how to add a
//! pack: one test below fails until its language has a sample program.

mod common;

use bgh::decompile::Decompiler;
use bgh::image::Image;
use bgh::model::Program;
use bgh::packs::{self, LanguagePack, CONTRACT};
use common::scratch;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The most that plain C gives. A pack that is sure of its language gives more.
const PLAIN: u8 = 80;

/// The programs that say which language they come from, by the name of the pack.
/// A language is left out when nothing can compile it here.
fn samples(dir: &Path) -> Vec<(&'static str, Vec<u8>)> {
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let out = |name: &str| dir.join(format!("{name}.exe"));
    let mut files: Vec<(&str, PathBuf)> = Vec::new();
    if let Some(c) = common::compiler() {
        common::compile(c, &["-O2"], &tests.join("programs/calls.c"), &out("c")).unwrap();
        files.push(("C", out("c")));
    }
    if let Some(cpp) = ["g++", "clang++"].into_iter().find(|c| common::installed(c)) {
        common::compile(cpp, &["-O2"], &tests.join("classes/shapes.cpp"), &out("cpp")).unwrap();
        files.push(("C++", out("cpp")));
    }
    if common::compile_go(["linux", "amd64"], &["-ldflags=-s -w"], &tests.join("go/shop.go"), &out("go")) {
        files.push(("Go", out("go")));
    }
    if common::compile_rust(None, &["-O"], &tests.join("rust/shop.rs"), &out("rust")) {
        files.push(("Rust", out("rust")));
    }
    if common::compile_pascal(&["-O2", "-Xs"], &tests.join("pascal/shop.pas"), &out("pascal")) {
        files.push(("Free Pascal", out("pascal")));
    }
    let read = |(name, file): (&'static str, PathBuf)| (name, std::fs::read(file).unwrap());
    let mut samples: Vec<_> = files.into_iter().map(read).collect();
    samples.push(("Visual Basic 6", common::forms::program(true).0));
    samples
}

fn name(pack: &dyn LanguagePack) -> &'static str {
    pack.manifest().name
}

#[test]
fn manifests_describe_the_packs() {
    let mut names = BTreeSet::new();
    let major = |version: &str| version.split('.').next().unwrap().parse::<u32>().unwrap();
    for m in packs::manifests() {
        assert!(!m.name.trim().is_empty() && names.insert(m.name.to_lowercase()), "two packs are named {}", m.name);
        assert_eq!(major(m.contract), major(CONTRACT), "{} is for another contract", m.name);
        major(m.version);
    }
    // The packs for .NET do not depend on the processor.
    for m in packs::all().iter().map(|p| p.manifest()) {
        let known = |all: &[&str], these: &[&str]| !these.is_empty() && these.iter().all(|x| all.contains(x));
        assert!(known(&["x86", "x64", "ARM64"], m.architectures), "{}: {:?}", m.name, m.architectures);
        assert!(known(&["Windows", "Linux"], m.systems), "{}: {:?}", m.name, m.systems);
    }
}

/// Only plain C is for programs of which nothing is known.
#[test]
fn packs_claim_nothing_without_evidence() {
    let dir = scratch("packs-claims");
    let Some(c) = common::compiler() else { return };
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/programs/calls.c");
    let file = dir.join("calls.exe");
    common::compile(c, &["-O2"], &source, &file).unwrap();
    let whole = Image::load(&std::fs::read(file).unwrap()).unwrap();
    let mut empty = whole.clone();
    empty.sections.clear();
    empty.symbols.clear();
    empty.imports.clear();
    empty.exports.clear();
    empty.libraries.clear();
    let mut noise = whole.clone();
    noise.symbols.clear();
    let byte = |i: usize| (i.wrapping_mul(0x9e37_79b9) >> 13) as u8;
    noise.sections.iter_mut().for_each(|s| s.data.iter_mut().enumerate().for_each(|(i, b)| *b = byte(i)));
    for image in [&whole, &empty, &noise] {
        for pack in packs::all().iter().skip(1) {
            let found = pack.detect(image);
            assert_eq!(found.score, 0, "{} claims this program: {:?}", name(*pack), found.evidence);
        }
        assert_eq!(name(packs::select(image).0), name(packs::all()[0]));
    }
}

/// The names that code of C cannot have.
fn wrong_name(name: &str) -> bool {
    let letters = name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    !letters || name.is_empty() || name.starts_with(|c: char| c.is_ascii_digit())
}

/// Each language comes back from its own sample, in the same way every time.
#[test]
fn packs_read_their_own_language() {
    let samples = samples(&scratch("packs-samples"));
    for pack in packs::all() {
        let pack = name(*pack);
        let Some((_, bytes)) = samples.iter().find(|s| s.0 == pack) else {
            // GitHub's Linux has a compiler for each of them.
            assert!(std::env::var_os("CI").is_none() || !cfg!(target_os = "linux"), "no sample for {pack}");
            eprintln!("skipped: no sample for {pack}");
            continue;
        };
        let image = Image::load(bytes).unwrap();
        // A program can have a part from another language, such as the functions
        // of C++ that Rust uses on Windows. Its own pack is still the surest.
        let own = packs::all().iter().find(|p| name(**p) == pack).unwrap().detect(&image).score;
        assert!(own > PLAIN || pack == name(packs::all()[0]), "{pack} is not sure of its own program");
        for other in packs::all().iter().filter(|p| name(**p) != pack) {
            let found = other.detect(&image);
            assert!(found.score <= 100 && (found.score > 0) != found.evidence.is_empty(), "{}: {:?}", name(*other), found.evidence);
            assert!(found.score < own, "{} on a program in {pack}: {:?}", name(*other), found.evidence);
        }
        let write = || {
            let program = Program::analyse(image.clone());
            assert_eq!(name(program.pack), pack);
            Decompiler::new(&program, None).write()
        };
        let output = write();
        assert!(!output.functions.is_empty(), "{pack}: nothing is written");
        for f in &output.functions {
            assert!(!wrong_name(&f.name), "{pack}: `{}` is not a name in C", f.name);
            assert_ne!(f.level, "L0", "{pack}: {} is not written: {:?}", f.name, f.notes);
        }
        let again = write();
        for (a, b) in output.files.iter().zip(&again.files) {
            assert!(a.name == b.name && a.text == b.text, "{pack}: {} changes from one time to the next", a.name);
        }
    }
}
