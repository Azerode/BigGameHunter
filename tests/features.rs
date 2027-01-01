//! Features found in programs whose features are known.

mod common;

use bgh::decompile::Decompiler;
use bgh::features::subject::Subject;
use bgh::features::{features, Feature};
use bgh::image::Image;
use bgh::model::Program;
use bgh::project::Project;
use std::process::Command;

const COMMON: &str = r#"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdint.h>
#define KEEP __attribute__((noinline))
static const uint32_t k[64] = { 0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5 };
KEEP uint32_t mix_block(const uint8_t *p, int n) { uint32_t h = 7; for (int i = 0; i < n; i++) h = (h << 5 | h >> 27) ^ (p[i] + k[i & 63]); return h; }
KEEP int count_lines(const char *name) { FILE *f = fopen(name, "rb"); int c, n = 0; if (!f) return -1; while ((c = fgetc(f)) != EOF) n += c == 10; fclose(f); return n; }
KEEP int plain_sum(int a, int b) { return a * 31 + b; }
KEEP const char *where_home(void) { char *h = getenv("HOME"); return h ? h : "https://example.org/help"; }
"#;

const LINUX: &str = r#"
#include <sys/socket.h>
#include <netdb.h>
KEEP int dial(const char *host) { struct addrinfo *a; if (getaddrinfo(host, "80", 0, &a)) return -1; int s = socket(a->ai_family, SOCK_STREAM, 0); if (connect(s, a->ai_addr, a->ai_addrlen)) return -1; return s; }
"#;

const WINDOWS: &str = r#"
#include <winsock2.h>
#include <windows.h>
KEEP int dial(const char *host) { struct hostent *h = gethostbyname(host); if (!h) return -1; SOCKET s = socket(AF_INET, SOCK_STREAM, 0); return send(s, host, 4, 0); }
KEEP int tell(const char *text) { return MessageBoxA(0, text, "Title", 0); }
"#;

const MAIN: &str = r#"
int main(int argc, char **argv) {
    printf("%d %s\n", count_lines(argv[0]), where_home());
    printf("%u %d\n", mix_block((uint8_t *)argv[0], argc), plain_sum(argc, 4));
    return dial(argv[0]);
}
"#;

fn found(program: &Program) -> Vec<Feature> {
    let decompiler = Decompiler::new(program, None);
    features(&Subject::native(program, &decompiler, &decompiler.write()))
}

fn names<'a>(program: &'a Program, all: &[Feature], id: &str) -> Vec<&'a str> {
    let members = all.iter().filter(|g| g.id == id).flat_map(|g| &g.members);
    members.map(|m| program.functions[&m.addr].name.as_str()).collect()
}

#[test]
fn known_features_are_found() {
    let native = common::compiler();
    let others = ["x86_64-w64-mingw32-gcc", "i686-w64-mingw32-gcc", "aarch64-linux-gnu-gcc"];
    for cc in native.into_iter().chain(others.into_iter().filter(|c| common::installed(c))) {
        let windows = cc.contains("mingw") || cfg!(windows);
        for flags in [["-O0", "-g0"], ["-O2", "-g0"]] {
            let what = format!("{cc} {flags:?}");
            let folder = common::scratch("features");
            let (source, out) = (folder.join("a.c"), folder.join("a.exe"));
            std::fs::write(&source, format!("{COMMON}{}{MAIN}", if windows { WINDOWS } else { LINUX })).unwrap();
            let mut options = flags.to_vec();
            options.extend(if windows { ["-lws2_32", "-luser32"].as_slice() } else { &[] });
            let mut command = Command::new(cc);
            let done = command.args(["-w", "-o"]).arg(&out).arg(&source).args(&options).output().unwrap();
            assert!(done.status.success(), "{what}: {}", String::from_utf8_lossy(&done.stderr));

            let bytes = std::fs::read(&out).unwrap();
            let program = Program::analyse(Image::load(&bytes).unwrap());
            let all = found(&program);
            assert!(names(&program, &all, "files").contains(&"count_lines"), "{what}: {all:?}");
            assert!(names(&program, &all, "network").contains(&"dial"), "{what}: {all:?}");
            assert!(names(&program, &all, "cryptography").contains(&"mix_block"), "{what}: {all:?}");
            assert!(names(&program, &all, "settings").contains(&"where_home"), "{what}: {all:?}");
            assert!(!windows || names(&program, &all, "windows").contains(&"tell"), "{what}: {all:?}");
            assert!(all.iter().flat_map(|g| &g.members).all(|m| program.functions[&m.addr].name != "plain_sum"), "{what}: {all:?}");
            assert!(all.iter().flat_map(|g| &g.members).all(|m| !m.evidence.is_empty()));

            // The same without the names. The addresses do not change.
            let at = |name: &str| program.functions.values().find(|f| f.name == name).unwrap().addr;
            let done = Command::new(cc).args(["-w", "-s", "-o"]).arg(&out).arg(&source).args(&options).output().unwrap();
            assert!(done.status.success(), "{what}");
            let stripped = found(&Program::analyse(Image::load(&std::fs::read(&out).unwrap()).unwrap()));
            for (id, name) in [("files", "count_lines"), ("network", "dial"), ("cryptography", "mix_block"), ("settings", "where_home")] {
                let group = stripped.iter().find(|g| g.id == id);
                assert!(group.is_some_and(|g| g.members.iter().any(|m| m.addr == at(name))), "{what}, stripped: {name} in {stripped:?}");
            }

            // What the user decides wins.
            let mut project = Project::new(&bytes);
            for line in [
                format!("feature 0x{:x} Licence check", at("plain_sum")),
                format!("feature 0x{:x} none", at("count_lines")),
                "group network Talking".to_string(),
                "group settings talking".to_string(),
            ] {
                project.set(&line).unwrap();
            }
            assert_eq!(Project::parse(&project.write()).unwrap(), project);
            let program = Program::with_project(Image::load(&bytes).unwrap(), Vec::new(), project);
            let all = found(&program);
            assert_eq!(names(&program, &all, "licence-check"), ["plain_sum"], "{what}");
            assert!(!names(&program, &all, "files").contains(&"count_lines"), "{what}");
            let talking: Vec<&Feature> = all.iter().filter(|g| g.title.eq_ignore_ascii_case("talking")).collect();
            assert_eq!(talking.len(), 1, "{what}");
            let merged = names(&program, &all, &talking[0].id);
            assert!(merged.contains(&"dial") && merged.contains(&"where_home"), "{what}: {merged:?}");
        }
    }
}

/// Functions with texts of zlib, one that they use, and one that nothing calls.
const INSIDE: &str = r#"
#define KEEP __attribute__((noinline))
struct stream { const char *message; int state, left; };
KEEP int fail(struct stream *s, const char *why) { s->message = why; s->state = 29; return -3; }
KEEP int head(struct stream *s, int v) { if (v % 31) return fail(s, "incorrect header check"); if ((v & 15) != 8) return fail(s, "unknown compression method"); return v >> 8; }
KEEP int room(struct stream *s, int v) { s->left = v * 7; return v > 15 ? fail(s, "invalid window size") : v; }
KEEP int take(struct stream *s, int v) { s->left -= v; return s->left * v; }
KEEP int block(struct stream *s, int v) { if (v == 3) return fail(s, "invalid block type"); return take(s, v) + 1; }
KEEP int stored(struct stream *s, int v) { if (v != 9) return fail(s, "invalid stored block lengths"); return take(s, v) ^ 5; }
KEEP int far_back(struct stream *s, int v) { if (v > s->left) return fail(s, "invalid distance too far back"); return take(s, v) | 2; }
int unpack(struct stream *s, int v) { return head(s, v) + room(s, v) + block(s, v) + stored(s, v) + far_back(s, v); }
"#;

const AROUND: &str = r#"
#include <stdio.h>
#define KEEP __attribute__((noinline))
struct stream { const char *message; int state, left; };
int unpack(struct stream *s, int v);
KEEP int price(int v) { return v * 31 + 4; }
KEEP int show(const char *text) { return puts(text); }
KEEP int open_archive(int v) { struct stream s = { 0, 0, 0 }; int r = unpack(&s, v); if (s.message) show("The archive is damaged"); return r; }
int main(int argc, char **argv) { return open_archive(argc) + price(argc); }
"#;

#[test]
fn a_library_inside_is_apart() {
    let others = ["x86_64-w64-mingw32-gcc", "i686-w64-mingw32-gcc", "aarch64-linux-gnu-gcc"];
    for cc in common::compiler().into_iter().chain(others.into_iter().filter(|c| common::installed(c))) {
        for level in ["-O0", "-O2"] {
            let what = format!("{cc} {level}");
            let folder = common::scratch("inside");
            let (program, library, out) = (folder.join("a.c"), folder.join("b.c"), folder.join("a.exe"));
            std::fs::write(&program, AROUND).unwrap();
            std::fs::write(&library, INSIDE).unwrap();
            let build = |more: &[&str]| {
                let done = Command::new(cc).args(["-w", "-g0", level, "-o"]).arg(&out).args([&program, &library]).args(more).output().unwrap();
                assert!(done.status.success(), "{what}: {}", String::from_utf8_lossy(&done.stderr));
                Program::analyse(Image::load(&std::fs::read(&out).unwrap()).unwrap())
            };
            let named = build(&[]);
            // The addresses do not change without the names.
            for program in [build(&["-s"]), build(&[])] {
                let all = found(&program);
                let of = |id: &str| names(&named, &all, id);
                let inside = of("inside-zlib");
                for name in ["fail", "head", "room", "take", "block", "stored", "far_back"] {
                    assert!(inside.contains(&name), "{what}: {name} in {all:?}");
                }
                assert!(["price", "show", "open_archive", "main"].iter().all(|n| !inside.contains(n)), "{what}: {inside:?}");
                // At the edge, nothing tells to whom the first function belongs.
                let using = of("compression");
                assert!(!using.is_empty() && using.iter().all(|n| ["unpack", "open_archive"].contains(n)), "{what}: {all:?}");
            }
        }
    }
}
