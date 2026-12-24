//! Damaged and hostile files must give a result or an error, never a crash.

mod common;

use bgh::image::{Arch, Image};
use bgh::model::Program;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Small repeatable random numbers.
struct Random(u64);

impl Random {
    fn next(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % below.max(1)
    }
}

fn damage(original: &[u8], r: &mut Random) -> Vec<u8> {
    const VALUES: [u8; 6] = [0, 0xff, 0x7f, 0x80, 1, 0xfe];
    let mut bytes = original.to_vec();
    if r.next(8) == 0 {
        bytes.truncate(r.next(original.len()));
    }
    for _ in 0..=r.next(12) {
        // Headers hold the sizes and offsets that loaders trust.
        let area = if r.next(2) == 0 { bytes.len().min(1024) } else { bytes.len() };
        let at = r.next(area);
        for i in 0..[1, 1, 2, 4, 8][r.next(5)] {
            let value = if r.next(2) == 0 { VALUES[r.next(6)] } else { r.next(256) as u8 };
            if let Some(b) = bytes.get_mut(at + i) {
                *b = value;
            }
        }
    }
    bytes
}

#[test]
fn damaged_files_never_crash() {
    let Some(cc) = common::compiler() else { return };
    let dir = common::scratch("damaged");
    let mut originals = Vec::new();
    let mut compilers = vec![(cc, "-g0")];
    compilers.extend(Some((cc, "-m32")).filter(|_| common::makes_x86(cc)));
    let others = [("x86_64-w64-mingw32-gcc", "-g0"), ("i686-w64-mingw32-gcc", "-g0"), ("aarch64-linux-gnu-gcc", "-g0")];
    compilers.extend(others.into_iter().filter(|c| common::installed(c.0)));
    for (i, (c, target)) in compilers.iter().enumerate() {
        for (name, flags) in [("switches", "-O0"), ("numbers", "-O2")] {
            let out = dir.join(format!("{name}{i}"));
            let source = common::programs().into_iter().find(|p| p.ends_with(format!("{name}.c"))).unwrap();
            common::compile(c, &[flags, target, "-s"], &source, &out).unwrap();
            let out = if out.exists() { out } else { out.with_extension("exe") };
            originals.push(std::fs::read(out).unwrap());
        }
    }
    let number = |name: &str, default| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default);
    let (rounds, seed) = (number("BGH_FUZZ_ROUNDS", 400), number("BGH_FUZZ_SEED", 1));
    let failures = Mutex::new(Vec::new());
    std::panic::set_hook(Box::new(|_| ()));
    let next = AtomicUsize::new(0);
    let worker = || loop {
        let i = next.fetch_add(1, Ordering::Relaxed);
        if i >= rounds {
            break;
        }
        let mut r = Random(((i + seed * 1_000_000) as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        r.next(1);
        let bytes = damage(&originals[i % originals.len()], &mut r);
        // Kept on disk while it is analysed, so that a file that never ends can be found.
        let file = dir.join(format!("case{i}"));
        std::fs::write(&file, &bytes).unwrap();
        let start = Instant::now();
        let result = std::panic::catch_unwind(|| {
            let Ok(image) = Image::load(&bytes) else { return Vec::new() };
            if !matches!(image.arch, Arch::X86 | Arch::X64 | Arch::Arm64) {
                return Vec::new();
            }
            let program = Program::analyse(image);
            let output = bgh::decompile::decompile(&program, None);
            output.functions.into_iter().filter(|f| f.level == "L0").map(|f| f.name).collect()
        });
        let problem = match result {
            Err(_) => "crash".to_string(),
            Ok(lost) if !lost.is_empty() => format!("cannot decompile {lost:?}"),
            Ok(_) if start.elapsed() > Duration::from_secs(20) => "too slow".to_string(),
            Ok(_) => {
                std::fs::remove_file(&file).unwrap();
                continue;
            }
        };
        failures.lock().unwrap().push(format!("{}: {problem}", file.display()));
    };
    std::thread::scope(|s| {
        for _ in 0..4 {
            std::thread::Builder::new().stack_size(64 << 20).spawn_scoped(s, worker).unwrap();
        }
    });
    drop(std::panic::take_hook());
    let failures = failures.into_inner().unwrap();
    assert!(failures.is_empty(), "{failures:#?}");
}
