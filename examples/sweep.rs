// Development aid: linear disassembly of every code section, for comparison with objdump.
use std::io::Write;
fn main() {
    let bytes = std::fs::read(std::env::args().nth(1).expect("usage: sweep FILE")).expect("readable file");
    let image = bgh::image::Image::load(&bytes).expect("supported file");
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    for s in image.sections.iter().filter(|s| s.exec) {
        if image.arch == bgh::image::Arch::Arm64 {
            for (i, word) in s.data.chunks_exact(4).enumerate() {
                let addr = s.addr + 4 * i as u64;
                let word = u32::from_le_bytes(word.try_into().unwrap_or_default());
                let _ = writeln!(out, "{addr:x}\t{}", bgh::arm64::text(bgh::arm64::decode(word, addr)));
            }
            continue;
        }
        let mut at = 0;
        while at < s.data.len() {
            let addr = s.addr + at as u64;
            let len = match bgh::x64::decode(&s.data[at..], addr, image.arch == bgh::image::Arch::X64) {
                Some(i) => {
                    let _ = writeln!(out, "{addr:x}\t{i}");
                    i.len as usize
                }
                None => {
                    let _ = writeln!(out, "{addr:x}\t(bad)");
                    1
                }
            };
            at += len;
        }
    }
}
