//! Menus, buttons and exported functions, and what they lead to.

mod common;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

fn bgh(args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_bgh")).args(args).output().unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

/// Functions written in a file.
fn functions(file: &Path) -> BTreeSet<String> {
    let text = std::fs::read_to_string(file).unwrap();
    let heads = text.lines().zip(text.lines().skip(1)).filter(|l| l.1 == "{" && !l.0.starts_with([' ', '/']));
    heads.map(|l| l.0.split('(').next().unwrap().rsplit([' ', '*']).next().unwrap().trim_start_matches('_').split('@').next().unwrap().to_string()).collect()
}

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| n.to_string()).collect()
}

fn compiles(cc: &str, dir: &Path) {
    for file in ["feature.c", "needed.c"] {
        common::compile(cc, &["-w", "-c"], &dir.join(file), &dir.join("out.o")).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    }
}

/// The test program with windows, in several builds: compiler, options, file.
fn windows_programs(name: &str) -> Vec<(String, &'static str, PathBuf)> {
    let sources = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/triggers");
    let dir = common::scratch(name);
    let mut out = Vec::new();
    let native = if cfg!(windows) { [""].as_slice() } else { &["x86_64-w64-mingw32-", "i686-w64-mingw32-"] };
    for tools in native {
        let (cc, windres) = (format!("{tools}gcc"), format!("{tools}windres"));
        if !common::installed(&cc) || !common::installed(&windres) {
            continue;
        }
        let resources = dir.join(format!("{tools}app.o"));
        let made = Command::new(&windres).arg(sources.join("app.rc")).arg(&resources).status().unwrap();
        assert!(made.success(), "{windres}");
        for level in ["-O0", "-O1", "-O2", "-Os"] {
            let file = dir.join(format!("{tools}app{level}.exe"));
            let made = Command::new(&cc).args(["-w", level, "-mwindows"]).arg(sources.join("app.c")).arg(&resources).arg("-o").arg(&file).status();
            assert!(made.unwrap().success(), "{cc} {level}");
            out.push((cc.clone(), level, file));
        }
    }
    out
}

#[test]
fn menus_and_buttons_lead_to_their_code() {
    let expected = [
        ("menu-101-40001", "File > Open... (Ctrl+O)", "window", "open_document"),
        ("menu-101-40002", "File > Save", "window", "save_document"),
        ("menu-101-40004", "File > Exit", "window", ""),
        ("menu-101-45001", "View > Zoom > In", "on_view", "zoom"),
        ("menu-101-45077", "View > Next colour (F5)", "on_view", "next_colour"),
        ("menu-101-40007", "Help > Help (F1)", "window", ""),
        ("menu-101-46000", "Help > Tables", "from_table", ""),
        ("button-102-1", "OK", "settings", "keep_settings"),
        ("button-102-201", "Reset", "settings", "reset_settings"),
        ("button-ABOUT-1", "OK", "about", ""),
    ];
    for (_, level, file) in windows_programs("triggers") {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        let text = bgh(&["triggers", file.to_str().unwrap()]);
        for (id, title, function, calls) in expected {
            let mut lines = text.lines().skip_while(|l| l.split_whitespace().next() != Some(id));
            let head = lines.next().unwrap_or_else(|| panic!("{name}: {id} is missing in\n{text}"));
            assert!(head.ends_with(title), "{name}: {head}");
            let answer = lines.next().unwrap().replace(" _", " ");
            let answer = answer.split('@').next().unwrap();
            assert!(answer.contains(&format!(" in {function}")), "{name}: {id}: {answer}");
            // The code of a called function can be copied into its caller.
            assert!(answer.contains(calls) || level == "-O2", "{name}: {id}: {answer}");
        }
        let nothing = text.lines().skip_while(|l| !l.contains("menu-101-45500")).nth(1).unwrap();
        assert!(nothing.contains("no code was found"), "{name}: {nothing}");
        // A frame around other controls cannot be pressed.
        assert!(!text.contains("Choices"), "{name}");
    }
}

/// Dialogs and menus with all their controls, and the code of each one.
#[test]
fn dialogs_and_menus_are_shown() {
    for (cc, level, file) in windows_programs("forms_of_windows") {
        let text = bgh(&["forms", file.to_str().unwrap()]);
        assert!(text.lines().eq(include_str!("triggers/forms.txt").lines()), "{cc} {level}\n{text}");
    }
}

#[test]
fn a_menu_is_exported_alone() {
    for (cc, level, file) in windows_programs("menu_alone") {
        let dir = file.with_extension("alone");
        let export = |trigger: &str| {
            bgh(&["export", file.to_str().unwrap(), "--trigger", trigger, "--out", dir.to_str().unwrap(), "--force"]);
            compiles(&cc, &dir);
            (functions(&dir.join("feature.c")), functions(&dir.join("needed.c")))
        };
        // Only the part of the procedure that answers the command.
        let (feature, needed) = export("menu-101-45077");
        assert_eq!(feature, set(&["window", "on_view", "next_colour"]), "{}", file.display());
        let all = set(&["run_steps", "step_one", "step_two"]);
        assert!(needed.is_subset(&all) && needed.contains("step_two") || level == "-O2", "{}: {needed:?}", file.display());
        let text = std::fs::read_to_string(dir.join("feature.c")).unwrap();
        assert!(text.contains("Only a part of it: what menu 101, View > Next colour (F5), does."), "{text}");
        assert!(!text.contains("open_document") && !text.contains("DefWindowProcA"), "{text}");
        let (feature, needed) = export("button-102-1");
        assert_eq!((feature, needed), (set(&["settings", "keep_settings"]), set(&["log_line"])), "{}", file.display());
    }
}

const LIBRARY: &str = r#"
#include <stdio.h>
#include <string.h>
#define KEEP __attribute__((noinline))
#ifdef _WIN32
#define OUT __declspec(dllexport)
#else
#define OUT __attribute__((visibility("default")))
#endif
static const char *units[] = { "B", "KB", "MB", "GB" };
static int used;
KEEP static int half(int n) { used++; return n / 2; }
KEEP static int triple(int n) { return n * 3; }
KEEP static int unused(int n) { puts("never"); return n + 5; }
int (*const ways[])(int) = { half, triple };
int (*const others[])(int) = { unused, triple };
KEEP static int rank(long n) { int r = 0; while (n >= 1024 && r < 3) { n /= 1024; r++; } return r; }
OUT int shorten(char *out, int n) { int r = rank(n); return sprintf(out, "%d%s %d %d", n >> (10 * r), units[r], used, r); }
OUT int follow(int n, int way) { return ways[way & 1](n) + used; }
OUT int leave(int n) { return others[n & 1](n) - 1; }
"#;

const USER: &str = r#"
#include <stdio.h>
#ifdef FOLLOW
long follow();
int main(void) { for (int i = 1; i < 20; i++) printf("%d\n", (int)follow(i * 77, i)); }
#else
long shorten();
int main(void) { char t[99]; for (long n = 1; n < 2000000000; n = n * 7 + 1) { shorten(t, (int)n); puts(t); } }
#endif
"#;

/// The exported C is compiled again without the library, and does the same.
#[test]
fn an_exported_function_works_alone() {
    let Some(cc) = common::compiler() else { return };
    let dir = common::scratch("alone");
    let write = |name: &str, text: &str| {
        let file = dir.join(name);
        std::fs::write(&file, text).unwrap();
        file
    };
    let (source, user) = (write("library.c", LIBRARY), write("user.c", USER));
    let run = |file: &Path| String::from_utf8(Command::new(file).output().unwrap().stdout).unwrap();
    for level in ["-O0", "-O2"] {
        let library = dir.join(format!("library{level}{}", std::env::consts::DLL_SUFFIX));
        let shared = if cfg!(windows) { vec![level, "-shared"] } else { vec![level, "-shared", "-fPIC", "-fvisibility=hidden"] };
        common::compile(cc, &shared, &source, &library).unwrap();
        for (name, define, needed) in [("follow", "-DFOLLOW", &["half", "triple"][..]), ("shorten", "-DSHORTEN", &["rank"])] {
            let out = dir.join(format!("{name}{level}"));
            bgh(&["export", library.to_str().unwrap(), "--trigger", &format!("export-{name}"), "--out", out.to_str().unwrap(), "--force"]);
            assert_eq!(functions(&out.join("feature.c")), set(&[name]));
            let found = functions(&out.join("needed.c"));
            assert!(found.is_subset(&set(needed)) && (level == "-O2" || found == set(needed)), "{level}: {found:?}");
            let programs = [(&source, "original"), (&out.join("feature.c"), "alone")].map(|(code, kind)| {
                let program = out.join(format!("{kind}{}", std::env::consts::EXE_SUFFIX));
                let mut build = Command::new(cc);
                build.args(["-w", define]).args([&user, code]).args((kind == "alone").then(|| out.join("needed.c")));
                assert!(build.arg("-o").arg(&program).status().unwrap().success(), "{name}{level}: {kind}");
                run(&program)
            });
            assert!(programs[0].lines().count() > 5);
            assert_eq!(programs[0], programs[1], "{name}{level}");
        }
    }
}

#[test]
fn a_feature_is_exported_with_what_it_needs() {
    let Some(cc) = common::compiler() else { return };
    let dir = common::scratch("feature_alone");
    let source = dir.join("program.c");
    let code = r#"
#include <stdio.h>
#include <stdlib.h>
#define KEEP __attribute__((noinline))
KEEP int weight(int c) { return c * c + 3; }
KEEP int read_all(const char *name) { FILE *f = fopen(name, "rb"); int c, n = 0; if (!f) return -1; while ((c = fgetc(f)) != EOF) n += weight(c); fclose(f); return n; }
KEEP int other(int n) { return n * 17 ^ 4; }
int main(int argc, char **argv) { return other(argc) + read_all(argv[0]) + weight(argc); }
"#;
    std::fs::write(&source, code).unwrap();
    let program = dir.join(format!("program{}", std::env::consts::EXE_SUFFIX));
    common::compile(cc, &["-O1"], &source, &program).unwrap();
    let out = dir.join("out");
    let program = program.to_str().unwrap();
    bgh(&["export", program, "--feature", "files", "--out", out.to_str().unwrap(), "--force"]);
    assert_eq!(functions(&out.join("feature.c")), set(&["read_all"]));
    assert_eq!(functions(&out.join("needed.c")), set(&["weight"]));
    compiles(cc, &out);
    bgh(&["export", program, "--feature", "files", "--depth", "0", "--out", out.to_str().unwrap(), "--force"]);
    assert_eq!(functions(&out.join("needed.c")), set(&[]));
    let header = std::fs::read_to_string(out.join("program.h")).unwrap();
    assert!(header.lines().any(|l| l.contains(" weight(int a1); // 0x")), "{header}");
    let refused = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_bgh")).arg("export").arg(program).args(args).output().unwrap();
        assert!(!out.status.success());
        String::from_utf8(out.stderr).unwrap()
    };
    assert!(refused(&["--feature", "nothing"]).contains("no feature `nothing`"));
    assert!(refused(&["--trigger", "menu-1-2"]).contains("no trigger `menu-1-2`"));
    assert!(refused(&[]).contains("needs one of"));
}

#[test]
fn damaged_resources_are_harmless() {
    use bgh::image::Image;
    let Some((_, _, file)) = windows_programs("damaged_resources").into_iter().next() else { return };
    let good = std::fs::read(file).unwrap();
    let image = Image::load(&good).unwrap();
    let section = image.sections.iter().find(|s| s.name == ".rsrc").unwrap();
    let start = good.windows(section.data.len()).position(|w| w == section.data).unwrap();
    let whole = image.resources;
    assert_eq!((whole.menus.len(), whole.dialogs.len(), whole.keys.len()), (1, 2, 3));
    let mut changed = 0;
    for at in 0..section.data.len() {
        for value in [0, 1, 0x7f, 0x80, 0xff] {
            let mut bad = good.clone();
            bad[start + at] = value;
            changed += u32::from(Image::load(&bad).unwrap().resources != whole);
        }
    }
    assert!(changed > 1000, "{changed}");
}

/// The library is not needed: only its name matters.
#[cfg(target_os = "linux")]
#[test]
fn signals_lead_to_their_handlers() {
    let Some(cc) = common::compiler() else { return };
    let dir = common::scratch("signals");
    let file = |name: &str, text: &str| {
        std::fs::write(dir.join(name), text).unwrap();
        dir.join(name)
    };
    let library = file("signals.c", "unsigned long g_signal_connect_data(void *o, const char *n, void *f, void *d, void *e, int g) { return 0; }");
    let program = file("program.c", r#"
unsigned long g_signal_connect_data(void *, const char *, void *, void *, void *, int);
int pressed;
static void on_press(void *button, void *more) { pressed += 3; }
static void on_close(void *window, void *more) { pressed = 0; }
int main(int argc, char **argv) {
    g_signal_connect_data(argv, "clicked", on_press, 0, 0, 0);
    g_signal_connect_data(argv, "destroy", on_close, 0, 0, 0);
    return pressed;
}
"#);
    let shared = dir.join("libsignals.so");
    common::compile(cc, &["-shared", "-fPIC"], &library, &shared).unwrap();
    for level in ["-O0", "-O2"] {
        let out = dir.join("program");
        let made = Command::new(cc).args([level, "-w"]).args([&program, &shared]).arg("-o").arg(&out).status().unwrap();
        assert!(made.success());
        let text = bgh(&["triggers", out.to_str().unwrap()]);
        assert!(text.contains("clicked, on_press") && text.contains("destroy, on_close"), "{level}: {text}");
    }
}
