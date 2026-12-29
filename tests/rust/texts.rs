use std::fs::File;
use std::io::{Result, Write};

#[inline(never)]
fn describe(level: u32) -> &'static str {
    match level {
        0 => "nothing to say",
        1 => "take care",
        _ => "stop here",
    }
}

#[inline(never)]
fn report(out: &mut File, name: &str, level: u32) -> Result<()> {
    if level > 0 {
        out.write_all(name.as_bytes())?;
        out.write_all(b": ")?;
    }
    out.write_all(describe(level).as_bytes())
}

/// Two numbers next to each other are not a text.
#[inline(never)]
fn spread(first: usize, second: usize) -> usize {
    let mut n = first;
    while n > second {
        n = n / 3 + second % 7;
    }
    n
}

fn main() {
    let count = std::env::args().count();
    let mut out = File::create(std::env::args().nth(1).unwrap_or_default()).expect("no file");
    report(&mut out, "engine", count as u32).expect("not written");
    report(&mut out, "left wing", spread(count, 12) as u32).expect("not written");
    std::process::exit(spread(900, count) as i32);
}
