//! Compares the disassembler with objdump on a program that contains the
//! whole C library.

mod common;

use bgh::arm64;
use bgh::x64::decode;
use std::process::Command;

#[test]
fn x64_lengths_match_objdump() {
    compare(true);
}

#[test]
fn x86_lengths_match_objdump() {
    compare(false);
}

/// The instructions of newer processors, which the C library uses little.
#[test]
fn recent_names_match_objdump() {
    let Some(cc) = common::compiler().filter(|_| cfg!(all(unix, target_arch = "x86_64")) && common::installed("objdump")) else {
        eprintln!("skipped: no objdump");
        return;
    };
    // Objdump has a name for each number of these, which are a detail of the C.
    let other = |name: &str| name.starts_with("vcmp") || name.starts_with("pclmul");
    let (mut total, mut wrong) = (0, Vec::new());
    for (source, flags) in [("sse4.c", "-msse4.2"), ("avx2.c", "-march=haswell"), ("bits.c", "-march=haswell"), ("ciphers.c", "-march=goldmont")] {
        let file = common::scratch("decoder-recent").join(source).with_extension("o");
        common::compile(cc, &["-O2", "-c", flags], &common::packed(source), &file).unwrap();
        let dump = Command::new("objdump").args(["-d", "-M", "intel", "--insn-width=16", "-j", ".text"]).arg(&file).output();
        for line in String::from_utf8_lossy(&dump.unwrap().stdout).lines() {
            let parts: Vec<&str> = line.split('\t').collect();
            let [_, bytes, text] = parts[..] else { continue };
            let bytes: Vec<u8> = bytes.split_whitespace().filter_map(|b| u8::from_str_radix(b, 16).ok()).collect();
            let Some(name) = text.split_whitespace().next().filter(|n| n.starts_with(['v', 'p', 'a', 's']) && !other(n)) else { continue };
            total += 1;
            let ours = decode(&bytes, 0, true).map(|i| (i.len as usize, i.to_string()));
            if !ours.as_ref().is_some_and(|(n, t)| *n == bytes.len() && t.split(' ').next() == Some(name)) {
                wrong.push(format!("{line}  ->  {ours:?}"));
            }
        }
    }
    assert!(total > 300, "only {total} instructions compared");
    assert!(wrong.is_empty(), "{} of {total} differ:\n{}", wrong.len(), wrong[..wrong.len().min(20)].join("\n"));
}

/// Every instruction has four bytes here, so the names are compared.
#[test]
fn arm64_names_match_objdump() {
    let (cc, objdump) = ("aarch64-linux-gnu-gcc", "aarch64-linux-gnu-objdump");
    if !common::installed(cc) || !common::installed(objdump) {
        eprintln!("skipped: no ARM64 compiler");
        return;
    }
    let file = common::scratch("decoder-arm64").join("static");
    common::compile(cc, &["-O2", "-static"], &common::programs()[0], &file).unwrap();
    let dump = Command::new(objdump).args(["-d", "-j", ".text"]).arg(&file).output();
    let dump = String::from_utf8_lossy(&dump.unwrap().stdout).into_owned();
    // Instructions for special units, and other names for the same instruction.
    let special = |name: &str| matches!(name, "movz" | "dc" | "smstart" | "smstop" | "zero" | "rdsvl" | "udf");
    let (mut total, mut unknown) = (0, 0);
    let mut wrong = Vec::new();
    for line in dump.lines() {
        let mut parts = line.split('\t');
        let (Some(addr), Some(word), Some(name)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let Ok(addr) = u64::from_str_radix(addr.trim().trim_end_matches(':'), 16) else { continue };
        let Ok(word) = u32::from_str_radix(word.trim(), 16) else { continue };
        total += 1;
        let ours = arm64::text(arm64::decode(word, addr));
        if ours.starts_with(".inst") {
            unknown += 1;
        } else if ours.split(' ').next() != Some(name.trim()) && !special(name.trim()) {
            wrong.push(format!("{line}  ->  {ours}"));
        }
    }
    assert!(total > 50_000, "only {total} instructions compared");
    // The C library has a few functions for processors with SVE and memory tags.
    assert!(unknown * 200 < total, "{unknown} of {total} are not known");
    assert!(wrong.is_empty(), "{} of {total} differ:\n{}", wrong.len(), wrong[..wrong.len().min(20)].join("\n"));
}

/// Groups of registers, which the C library hardly uses.
#[test]
fn arm64_vector_loads() {
    let expected = [
        (0x0c40_8400, "ld2 {v0.4h-v1.4h}, [x0]"),
        (0x4cdf_8c7e, "ld2 {v30.2d-v31.2d}, [x3], #32"),
        (0x4c00_4420, "st3 {v0.8h-v2.8h}, [x1]"),
        (0x0c9f_0820, "st4 {v0.2s-v3.2s}, [x1], #32"),
        (0x0d40_9043, "ld1 {v3.s}[1], [x2]"),
        (0x4d9f_17e3, "st1 {v3.b}[13], [sp], #1"),
        (0x4d40_687e, "ld3 {v30.h-v0.h}[5], [x3]"),
        (0x4d40_c061, "ld1r {v1.16b}, [x3]"),
        (0x4dbf_8461, "st2 {v1.d-v2.d}[1], [x3], #16"),
        (0x4e30_42c6, "addhn2 v6.16b, v22.8h, v16.8h"),
        (0x4e02_23e0, "tbl v0.16b, {v31.16b-v0.16b}, v2.16b"),
    ];
    for (word, text) in expected {
        assert_eq!(arm64::text(arm64::decode(word, 0)), text);
    }
}

fn compare(long: bool) {
    let Some(cc) = common::compiler() else { return };
    if cfg!(windows) || !common::installed("objdump") {
        eprintln!("skipped: no objdump");
        return;
    }
    let width = if long { "-m64" } else { "-m32" };
    let file = common::scratch(&format!("decoder{width}")).join("static");
    let source = &common::programs()[0];
    if let Err(e) = common::compile(cc, &["-O2", "-static", width], source, &file) {
        assert!(!long, "{e}");
        eprintln!("skipped: the compiler cannot build 32-bit programs");
        return;
    }
    let dump = Command::new("objdump").args(["-d", "-M", "intel", "--insn-width=16", "-j", ".text"]).arg(&file).output();
    let dump = String::from_utf8_lossy(&dump.unwrap().stdout).into_owned();
    let mut total = 0;
    let mut wrong = Vec::new();
    for line in dump.lines() {
        let mut parts = line.split('\t');
        let (Some(addr), Some(bytes), Some(text)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let Ok(addr) = u64::from_str_radix(addr.trim().trim_end_matches(':'), 16) else { continue };
        let bytes: Vec<u8> = bytes.split_whitespace().filter_map(|b| u8::from_str_radix(b, 16).ok()).collect();
        if text.contains("(bad)") {
            continue;
        }
        total += 1;
        if decode(&bytes, addr, long).map(|i| i.len as usize) != Some(bytes.len()) {
            wrong.push(line);
        }
    }
    assert!(total > 50_000, "only {total} instructions compared");
    assert!(wrong.is_empty(), "{} of {total} differ:\n{}", wrong.len(), wrong[..wrong.len().min(20)].join("\n"));
}
