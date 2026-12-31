use super::*;
use bgh::image::Image;

#[path = "../../tests/common/mod.rs"]
#[allow(dead_code)]
pub mod common;

fn check(name: &str, bytes: &[u8]) {
    let program = Program::analyse(Image::load(bytes).unwrap());
    let (view, refused, _) = view(&program, Decompiler::new(&program, None), String::new());
    assert!(refused.is_empty());
    let view = View::decode(&view.encode()).unwrap();
    let lines: Vec<&str> = view.source.lines().collect();
    let mut taken = BTreeSet::new();
    assert!(view.functions.iter().any(|f| f.own));
    for f in view.functions.iter().filter(|f| f.own) {
        let mine = &lines[f.lines.0..f.lines.0 + f.lines.1];
        let what = format!("{name}, {}: {:?}", f.name, mine);
        assert!(mine.first().is_some_and(|l| l.starts_with("//") && l.contains(&format!("0x{:x}", f.addr))), "{what}");
        assert!(*mine.last().unwrap() == "}" && mine.iter().filter(|l| **l == "{").count() == 1 || mine.iter().all(|l| l.starts_with("//")), "{what}");
        assert!((f.lines.0..f.lines.0 + f.lines.1).all(|l| taken.insert(l)), "two functions have the same lines: {what}");
        assert!(mine.iter().any(|l| l.contains(&f.name)), "{what}");
    }
    for (line, addresses) in &view.links {
        assert!(!addresses.is_empty() && !lines[*line].is_empty(), "{name}, line {line}");
    }
}

#[test]
fn the_window_finds_each_function() {
    let compilers = ["cc", "x86_64-w64-mingw32-gcc", "i686-w64-mingw32-gcc", "aarch64-linux-gnu-gcc", "gcc"];
    for cc in compilers.into_iter().filter(|c| common::installed(c)) {
        let source = common::programs().into_iter().next().unwrap();
        for flags in ["-O0", "-O2"] {
            let out = common::scratch("window-view").join("program.exe");
            common::compile(cc, &[flags], &source, &out).unwrap();
            check(&format!("{cc} {flags}"), &std::fs::read(&out).unwrap());
        }
    }
    for f in std::env::var("BGH_FILES").unwrap_or_default().split(':').filter(|f| !f.is_empty()) {
        check(f, &std::fs::read(f).unwrap());
    }
}
