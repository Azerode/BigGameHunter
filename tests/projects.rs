//! Names, types and comments that a user adds in a project.

mod common;

use bgh::image::Image;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

fn bgh(args: &[&str]) -> (bool, String, String) {
    let done = Command::new(env!("CARGO_BIN_EXE_bgh")).args(args).output().unwrap();
    let text = |b: Vec<u8>| String::from_utf8_lossy(&b).into_owned();
    (done.status.success(), text(done.stdout), text(done.stderr))
}

/// The same program without symbols, and the addresses that they gave.
struct Stripped {
    file: PathBuf,
    full: Image,
}

impl Stripped {
    fn build(test: &str, cc: &str, flags: &[&str]) -> Stripped {
        let dir = common::scratch(test);
        let source = &common::records()[0];
        let (file, full) = (dir.join("program.exe"), dir.join("full.exe"));
        common::compile(cc, &[flags, &["-s"]].concat(), source, &file).unwrap();
        common::compile(cc, flags, source, &full).unwrap();
        Stripped { file, full: Image::load(&std::fs::read(full).unwrap()).unwrap() }
    }

    fn at(&self, name: &str) -> String {
        // Compilers add something around the names of static variables.
        let same = |s: &str| s == name || s.strip_prefix('_') == Some(name) || s.starts_with(&format!("{name}."));
        let s = self.full.symbols.iter().find(|s| same(&s.name)).unwrap_or_else(|| panic!("no {name}"));
        format!("0x{:x}", s.addr)
    }

    fn path(&self) -> &str {
        self.file.to_str().unwrap()
    }

    /// Makes a project with these lines, where `{name}` stands for an address.
    fn project(&self, lines: &[&str]) -> PathBuf {
        let project = self.file.with_file_name("work.bgh");
        let path = project.to_str().unwrap();
        let (ok, _, error) = bgh(&["project", "new", self.path(), "--out", path, "--force"]);
        assert!(ok, "{error}");
        if lines.is_empty() {
            return project;
        }
        let lines: Vec<String> = lines.iter().map(|l| self.fill(l)).collect();
        let mut args = vec!["project", "set", path];
        args.extend(lines.iter().map(String::as_str));
        let (ok, _, error) = bgh(&args);
        assert!(ok, "{error}");
        project
    }

    fn fill(&self, line: &str) -> String {
        match line.split_once('<').and_then(|(a, rest)| Some((a, rest.split_once('>')?))) {
            Some((before, (name, after))) => format!("{before}{}{after}", self.at(name)),
            None => line.to_string(),
        }
    }

    /// The header, the code, and the messages.
    fn decompile(&self, project: &Path) -> (String, String, String) {
        let out = self.file.with_file_name("out");
        let (out_path, project) = (out.to_str().unwrap(), project.to_str().unwrap());
        let (ok, _, error) = bgh(&["decompile", self.path(), "--project", project, "--out", out_path, "--force"]);
        assert!(ok, "{error}");
        let read = |name| std::fs::read_to_string(out.join(name)).unwrap();
        (read("program.h"), read("program.c"), error)
    }
}

const DECISIONS: [&str; 14] = [
    "union either { int whole; float part; };",
    "struct point { int x, y; };",
    "struct item { char name[16]; double value; struct point at[2]; union either u; void *b; unsigned flags; int kind; bool on; };",
    "struct node { struct node *next; struct item *item; int count; int (*check)(int); };",
    "function <positive> int positive(int x)",
    "function <total> double total(struct node *n)",
    "function <push> struct node *push(struct node *list, struct item *item)",
    "function <main> int main(int argc, char **argv)",
    "comment <push> Adds an item in front of the list.",
    "variable <head> struct node *head",
    "variable <table> struct item table[3]",
    "variable <calls> int calls",
    "comment <calls> Number of loops, C:\\",
    "local <positive> x number",
];

/// Compilers of this machine, with an option, and whether their programs run here.
fn compilers() -> Vec<(&'static str, &'static str, bool)> {
    let native = common::compiler();
    let mut out: Vec<_> = native.into_iter().map(|c| (c, "-g0", !cfg!(windows))).collect();
    out.extend(native.filter(|c| common::makes_x86(c)).map(|c| (c, "-m32", true)));
    let others = ["x86_64-w64-mingw32-gcc", "i686-w64-mingw32-gcc", "aarch64-linux-gnu-gcc"];
    out.extend(others.into_iter().filter(|c| !cfg!(windows) && common::installed(c)).map(|c| (c, "-g0", false)));
    out
}

#[test]
fn decisions_of_the_user_reach_the_source() {
    for (i, (cc, target, runs)) in compilers().into_iter().enumerate() {
        for level in ["-O0", "-O1"] {
            let program = Stripped::build(&format!("project{i}{level}"), cc, &[level, target, "-fno-inline", "-fno-ipa-sra", "-fno-ipa-cp"]);
            let (header, code, messages) = program.decompile(&program.project(&DECISIONS));
            assert_eq!(messages.lines().filter(|l| l.contains("project")).count(), 0, "{cc} {target} {level}: {messages}");
            let expected = [
                "struct point at[2];",
                "struct node *next;",
                "extern struct item table[3];",
            ];
            for text in expected {
                assert!(header.contains(text), "{cc} {target} {level}: no `{text}` in:\n{header}");
            }
            let expected = [
                "found by project\n// Adds an item in front of the list.\nstruct node *push(struct node *list, struct item *item)\n",
                "int positive(int number)\n",
                "    return number > 0;",
                "double total(struct node *n)\n",
                "int main(int argc, char **argv)\n",
                "->next = list;",
                "->item = item;",
                "->check = positive;",
                "->at[1].y",
                "// Number of loops, C:\\.\nint calls;",
                "struct item table[3] = {{\"one\", 1.5, {{1, 2}, {3, 4}}, {7}, (void *)0x9, 11, 5, 1}};",
            ];
            for text in expected {
                assert!(code.contains(text), "{cc} {target} {level}: no `{text}` in:\n{code}");
            }
            // The others contain their own C library, or cannot run here.
            if !runs {
                continue;
            }
            let again = program.file.with_file_name("again.exe");
            let source = program.file.with_file_name("out").join("program.c");
            common::compile(cc, &[target, "-O1", "-std=gnu17", "-fpermissive", "-fwrapv", "-fno-strict-aliasing"], &source, &again).unwrap_or_else(|e| panic!("{cc} {target} {level}: {e}"));
            let output = |p: &Path| Command::new(p).output().unwrap().stdout;
            assert_eq!(output(&program.file), output(&again), "{cc} {target} {level}");
        }
    }
}

/// One decision must not change what it does not concern.
#[test]
fn a_name_only_changes_its_lines() {
    let Some(cc) = common::compiler() else { return };
    let program = Stripped::build("project-name", cc, &["-O1", "-fno-inline"]);
    let (before, after) = (program.project(&[]), "function <positive> int is_positive(int a1)");
    let (_, before, _) = program.decompile(&before);
    let (_, after, _) = program.decompile(&program.project(&[after]));
    let address = program.at("positive");
    let expected = before.replace(&format!("sub_{}", &address[2..]), "is_positive");
    let line = |text: &str| text.lines().filter(|l| !l.starts_with(&format!("// {address}"))).collect::<Vec<_>>().join("\n");
    assert_eq!(line(&expected), line(&after));
}

#[test]
fn what_cannot_be_applied_is_reported() {
    for (i, (cc, target, _)) in compilers().into_iter().enumerate() {
        check_messages(&Stripped::build(&format!("project-messages{i}"), cc, &["-O1", "-fno-inline", target]));
    }
}

fn check_messages(program: &Stripped) {
    let project = program.project(&[
        "function 0x1 nothing",
        "function <positive> same",
        "function <total> same",
        "function <push> struct missing push(int a)",
        "local <positive> zz other",
        "comment 0x2 lost",
        "function <main> int main(int argc, char **argv)",
        "variable <calls> loops",
        "local <main> argc loops",
        "local <main> argv argc",
    ]);
    let (_, code, messages) = program.decompile(&project);
    let expected = [
        "0x1: the program has no function there",
        "the name `same` is used twice",
        "missing",
        "same has no variable `zz`",
        "0x2: this comment belongs to no function, instruction or variable",
        "`argc` cannot be called `loops`",
        "`argv` cannot be called `argc`",
    ];
    for text in expected {
        assert!(messages.contains(text), "no `{text}` in:\n{messages}");
    }
    assert!(code.contains("int main(int argc, char **argv)"), "{code}");
}

/// Two variables can exchange their names.
#[test]
fn names_can_be_exchanged() {
    let Some(cc) = common::compiler() else { return };
    let program = Stripped::build("project-exchange", cc, &["-O1", "-fno-inline"]);
    let main = "function <main> int main(int argc, char **argv)";
    let project = program.project(&[main, "local <main> argc argv", "local <main> argv argc"]);
    let (_, code, messages) = program.decompile(&project);
    assert!(code.contains("int main(int argv, char **argc)"), "{messages}\n{code}");
}

#[test]
fn commands_check_the_project() {
    let Some(cc) = common::compiler() else { return };
    let program = Stripped::build("project-commands", cc, &["-O1"]);
    let project = program.project(&["function <main> start"]);
    let path = project.to_str().unwrap();
    let written = std::fs::read(&project).unwrap();

    // The same file is not replaced without asking.
    let (ok, _, error) = bgh(&["project", "new", program.path(), "--out", path]);
    assert!(!ok && error.contains("--force"), "{error}");
    let (ok, _, error) = bgh(&["project", "new", program.path()]);
    assert!(!ok && error.contains("--out"), "{error}");
    // One wrong line, and nothing changes.
    for wrong in ["function 0x10", "variable zz int a", "nonsense", "struct {", "local 0x10 a 1b"] {
        let (ok, _, error) = bgh(&["project", "set", path, "function 0x10 fine", wrong]);
        assert!(!ok && error.contains(wrong), "{wrong}: {error}");
    }
    assert_eq!(std::fs::read(&project).unwrap(), written);
    // Every command uses it.
    let (_, text, _) = bgh(&["functions", program.path(), "--project", path]);
    assert!(text.contains("start"), "{text}");
    let (ok, text, error) = bgh(&["disasm", program.path(), "--project", path, "--function", "start"]);
    assert!(ok && text.contains("start"), "{error}");
    let (ok, text, _) = bgh(&["decompile", program.path(), "--project", path, "--function", "start"]);
    assert!(ok && text.contains(" start("), "{text}");

    // Another program, or a file that is no project.
    let other = program.file.with_file_name("full.exe");
    let (ok, _, error) = bgh(&["functions", other.to_str().unwrap(), "--project", path]);
    assert!(!ok && error.contains("another program"), "{error}");
    let (ok, _, error) = bgh(&["functions", program.path(), "--project", program.path()]);
    assert!(!ok && error.contains("project"), "{error}");
}

/// The restricted process that the window keeps.
struct Worker {
    child: Child,
}

impl Worker {
    fn start(more: &[&str]) -> Worker {
        let mut command = Command::new(env!("CARGO_BIN_EXE_bgh"));
        // On Windows, only the application can start it with fewer rights.
        let isolated = if cfg!(windows) { "false" } else { "true" };
        command.args(["--worker", "300", "4096", isolated, "view"]).args(more);
        Worker { child: command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap() }
    }

    fn ask(&mut self, bytes: &[u8]) -> Vec<u8> {
        let stdin = self.child.stdin.as_mut().unwrap();
        stdin.write_all(&(bytes.len() as u64).to_le_bytes()).unwrap();
        stdin.write_all(bytes).unwrap();
        stdin.flush().unwrap();
        let stdout = self.child.stdout.as_mut().unwrap();
        let mut size = [0; 8];
        stdout.read_exact(&mut size).unwrap();
        // How much is done comes before the answer.
        let mut last = 0;
        while size == [0xff; 8] {
            let mut percent = [0];
            stdout.read_exact(&mut percent).unwrap();
            assert!(percent[0] > last && percent[0] <= 100, "{last} then {}", percent[0]);
            last = percent[0];
            stdout.read_exact(&mut size).unwrap();
        }
        let mut answer = vec![0; u64::from_le_bytes(size) as usize];
        stdout.read_exact(&mut answer).unwrap();
        answer
    }

    /// Without questions, it stops by itself.
    fn end(mut self) {
        drop(self.child.stdin.take());
        assert!(self.child.wait().unwrap().success());
    }
}

/// After a change, the window does not read the whole program again. What it
/// shows must be the same as if it did.
#[test]
fn changes_give_the_same_as_a_new_reading() {
    let Some(cc) = common::compiler() else { return };
    let p = Stripped::build("project-again", cc, &["-O1", "-fno-inline"]);
    let bytes = std::fs::read(&p.file).unwrap();
    let project = |lines: &[&str]| std::fs::read(p.project(lines)).unwrap();
    // The project comes after the program.
    let whole = |change: &[u8]| {
        let mut worker = Worker::start(&["--project-file", &change.len().to_string()]);
        let answer = worker.ask(&[&bytes, change].concat());
        worker.end();
        answer
    };
    let name = "function <push> put_first";
    let steps: [&[&str]; 9] = [
        &[name],
        &[name, "comment <push> Adds an item.", "local <push> a1 list"],
        &["function <push> put_before", "function <total> sum"],
        // These change how functions are read, not only their names.
        &["function <push> abort"],
        &["function <push> long long put(long long first, char *second)"],
        &["function <push> long long put_it(long long one, char *other)"],
        &[name, "variable <calls> int calls", "variable <head> void *head"],
        &["struct node { struct node *next; void *item; };", "function <push> struct node *push(struct node *list, void *item)"],
        &[],
    ];
    let mut kept = Worker::start(&[]);
    let first = kept.ask(&bytes);
    for lines in steps {
        let change = project(lines);
        let answer = kept.ask(&change);
        assert!(answer == whole(&change), "{lines:?}");
        assert_eq!(answer == first, lines.is_empty(), "{lines:?}");
    }
    // A project that cannot be read does not stop it.
    assert!(String::from_utf8_lossy(&kept.ask(b"nothing")).contains("not a project"));
    assert!(kept.ask(&project(&[])) == first);
    kept.end();
}
