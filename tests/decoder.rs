//! Compares the disassembler with objdump on a program that contains the
//! whole C library.

mod common;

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
