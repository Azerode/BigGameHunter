//! Shared by the integration tests.
#![allow(dead_code)]

pub mod baml;
pub mod forms;
pub mod typelib;

use std::path::{Path, PathBuf};
use std::process::Command;

pub fn programs() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/programs");
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir).unwrap().map(|f| f.unwrap().path()).collect();
    out.sort();
    out
}

/// Programs that only come back whole with their symbols.
pub fn records() -> Vec<PathBuf> {
    ["lists.c", "layouts.c"].map(|f| Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/records").join(f)).to_vec()
}

/// A program with the instructions of newer processors.
pub fn packed(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/packed").join(name)
}

/// The program that only makes sense for 32-bit x86.
pub fn conventions() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/programs32/conventions.c")
}

/// Whether a compiler can make 32-bit programs here. This needs its 32-bit libraries.
pub fn makes_x86(compiler: &str) -> bool {
    let dir = scratch(&format!("x86-{compiler}-{:?}", std::thread::current().id()));
    let source = dir.join("empty.c");
    std::fs::write(&source, "#include <stdio.h>\nint main(void) { return 0; }").unwrap();
    let works = compile(compiler, &["-m32"], &source, &dir.join("empty")).is_ok();
    if !works {
        eprintln!("skipped: {compiler} makes no 32-bit programs here");
    }
    works
}

/// A new, empty directory for one test.
pub fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(option_env!("CARGO_TARGET_TMPDIR").unwrap_or(concat!(env!("CARGO_MANIFEST_DIR"), "/target/tmp"))).join(name);
    drop(std::fs::remove_dir_all(&dir));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub fn installed(command: &str) -> bool {
    Command::new(command).arg("--version").output().is_ok_and(|o| o.status.success())
}

/// Runs a compiler and returns what it complained about.
pub fn compile(compiler: &str, flags: &[&str], source: &Path, out: &Path) -> Result<(), String> {
    let done = Command::new(compiler).args(flags).arg("-w").arg("-o").args([out, source]).arg("-lm").output();
    let done = done.map_err(|e| e.to_string())?;
    if done.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&done.stderr).into_owned()) }
}

/// Makes a Go program for a system and a processor, named as Go does. Returns
/// `false`, with a message, when Go is not installed.
pub fn compile_go([system, processor]: [&str; 2], flags: &[&str], source: &Path, out: &Path) -> bool {
    let mut go = Command::new("go");
    go.args(["build", "-trimpath"]).args(flags).arg("-o").args([out, source]);
    // Without C code, it needs no other compiler for any of them.
    go.envs([("GOOS", system), ("GOARCH", processor), ("CGO_ENABLED", "0"), ("GO111MODULE", "off"), ("GOTOOLCHAIN", "local"), ("GOFLAGS", "")]);
    let Ok(done) = go.output() else {
        eprintln!("skipped: Go is not installed");
        return false;
    };
    assert!(done.status.success(), "{system} {processor}: {}", String::from_utf8_lossy(&done.stderr));
    true
}

pub fn rustc() -> String {
    std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into())
}

/// Makes a Rust program for this system, or for another one. Returns `false`,
/// with a message, when the library or the linker for it is not installed.
pub fn compile_rust(target: Option<&str>, flags: &[&str], source: &Path, out: &Path) -> bool {
    let mut rustc = Command::new(rustc());
    rustc.args(["--edition=2021", "-Awarnings"]).args(flags).arg("-o").args([out, source]);
    if let Some(target) = target {
        rustc.args(["--target", target]);
        if target.starts_with("aarch64") {
            rustc.arg("-Clinker=aarch64-linux-gnu-gcc");
        }
    }
    let done = rustc.output().unwrap();
    let errors = String::from_utf8_lossy(&done.stderr);
    if target.is_some() && (errors.contains("E0463") || errors.contains("linker") && errors.contains("not found")) {
        eprintln!("skipped: cannot make Rust programs for {target:?}");
        return false;
    }
    assert!(done.status.success(), "{target:?}: {errors}");
    true
}

/// Makes a Pascal program for this system. Returns `false`, with a message, when
/// Free Pascal is not installed.
pub fn compile_pascal(flags: &[&str], source: &Path, out: &Path) -> bool {
    // What the compiler makes for each unit goes next to the program.
    let units = format!("-FU{}", out.parent().unwrap().display());
    let done = Command::new("fpc").args(flags).args([units, format!("-o{}", out.display())]).arg(source).output();
    let Ok(done) = done else {
        eprintln!("skipped: Free Pascal is not installed");
        return false;
    };
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stdout));
    true
}

/// The headers of the MinGW compiler for x64 also describe the other systems.
const WINDOWS_HEADERS: &str = "/usr/x86_64-w64-mingw32/include";

/// Whether `compile_windows` works here.
pub fn makes_windows() -> bool {
    ["clang", "ld.lld"].into_iter().all(installed)
        && Command::new("llvm-dlltool").output().is_ok()
        && Path::new(WINDOWS_HEADERS).exists()
}

/// What Clang and its linker call the processors.
pub const WINDOWS_X64: [&str; 3] = ["x86_64", "i386:x86-64", "i386pep"];
pub const WINDOWS_X86: [&str; 3] = ["i686", "i386", "i386pe"];
pub const WINDOWS_ARM64: [&str; 3] = ["aarch64", "arm64", "arm64pe"];

/// Makes a program for Windows without any library for it: the C functions come
/// from a DLL that is only described here. With `-gcodeview` in the options,
/// its symbols go to a PDB file next to it.
pub fn compile_windows([cpu, machine, emulation]: [&str; 3], flags: &[&str], source: &Path, out: &Path) -> Result<(), String> {
    const FUNCTIONS: &str = "calloc ceil exit floor fmod fprintf free malloc memcpy memmove memset printf putchar puts qsort sprintf sqrt sscanf strcat strchr strcmp strcpy strlen";
    let target = &format!("--target={cpu}-w64-windows-gnu");
    let file = |extension| out.with_extension(extension);
    let write = |path: &Path, text: String| std::fs::write(path, text).map_err(|e| e.to_string());
    let run = |command: &mut Command| {
        let done = command.output().map_err(|e| e.to_string())?;
        if done.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&done.stderr).into_owned()) }
    };
    // Compilers call these in every program that needs them. Names for x86 have
    // one more underscore.
    let empty = ["__main", "___main", "__chkstk", "___chkstk_ms"].map(|n| format!(".globl {n}\n{n}: ret\n"));
    write(&file("s"), empty.concat())?;
    let arm64 = if cpu == "aarch64" { "__acrt_iob_func\n" } else { "" };
    write(&file("def"), format!("LIBRARY msvcrt.dll\nEXPORTS\n{arm64}{}\n", FUNCTIONS.replace(' ', "\n")))?;
    let plain = ["-D__MSVCRT_VERSION__=0x700", "-D__USE_MINGW_ANSI_STDIO=0", "-isystem", WINDOWS_HEADERS];
    run(Command::new("clang").arg(target).args(plain).args(flags).args(["-w", "-c", "-o"]).args([&file("o"), source]))?;
    run(Command::new("clang").args([target, "-c", "-o"]).args([file("start.o"), file("s")]))?;
    run(Command::new("llvm-dlltool").args(["-m", machine, "-d"]).arg(file("def")).arg("-l").arg(file("lib")))?;
    let mut link = Command::new("ld.lld");
    if flags.contains(&"-gcodeview") {
        link.arg(format!("--pdb={}", file("pdb").display()));
    }
    let entry = if cpu == "i686" { "_main" } else { "main" };
    let inputs = [file("o"), file("start.o"), file("lib")];
    run(link.args(["-m", emulation, "-e", entry]).args(inputs).arg("-o").arg(out))
}

/// The compiler for this system, or `None` with a message when there is none.
pub fn compiler() -> Option<&'static str> {
    let found = ["gcc", "clang"].into_iter().find(|c| installed(c));
    if found.is_none() {
        eprintln!("skipped: no C compiler");
    }
    found
}

pub fn dotnet_source(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/dotnet/{name}.cs"))
}

/// A compiler for .NET programs.
pub struct DotNet {
    pub name: &'static str,
    /// The compiler, and the libraries that programs are made for. Without them,
    /// the compiler is the one of Mono.
    modern: Option<(PathBuf, Vec<PathBuf>)>,
    /// Version of the runtime that starts the programs.
    version: String,
}

impl DotNet {
    /// Those that work here, the one of the .NET kit first.
    pub fn all() -> Vec<DotNet> {
        let Some(kit) = DotNet::kit() else {
            eprintln!("skipped: no .NET kit");
            return Vec::new();
        };
        let old = installed("mcs").then(|| DotNet { name: "mcs", modern: None, version: kit.version.clone() });
        [kit].into_iter().chain(old).collect()
    }

    fn kit() -> Option<DotNet> {
        let list = Command::new("dotnet").arg("--list-sdks").output().ok()?;
        // Lines such as `8.0.134 [/usr/lib/dotnet/sdk]`. The oldest is enough.
        let list = String::from_utf8_lossy(&list.stdout).into_owned();
        list.lines().find_map(|line| {
            let (version, dir) = line.split_once(" [")?;
            let dir = Path::new(dir.trim_end().strip_suffix(']')?);
            let compiler = dir.join(version).join("Roslyn/bincore/csc.dll");
            let mut parts = version.split('.');
            let major = parts.next()?;
            let version = format!("{major}.{}", parts.next()?);
            let packs = std::fs::read_dir(dir.parent()?.join("packs/Microsoft.NETCore.App.Ref")).ok()?;
            let pack = packs.flatten().find(|p| p.file_name().to_string_lossy().starts_with(&format!("{version}.")))?;
            let files = std::fs::read_dir(pack.path().join("ref").join(format!("net{version}"))).ok()?;
            let libraries = files.flatten().map(|f| f.path()).filter(|p| p.extension().is_some_and(|e| e == "dll")).collect();
            compiler.exists().then_some(DotNet { name: "csc", modern: Some((compiler, libraries)), version })
        })
    }

    /// Whether it only knows the older versions of the language.
    pub fn is_old(&self) -> bool {
        self.modern.is_none()
    }

    pub fn compile(&self, source: &Path, out: &Path, release: bool) -> Result<(), String> {
        self.compile_with(source, out, release, "none")
    }

    /// `symbols` is `none`, or what the .NET kit calls `portable` (a file next
    /// to the program) and `embedded`.
    pub fn compile_with(&self, source: &Path, out: &Path, release: bool, symbols: &str) -> Result<(), String> {
        self.build(source, out, &[if release { "-optimize+" } else { "-optimize-" }.into()], symbols)
    }

    /// Compiles a library.
    pub fn library(&self, source: &Path, out: &Path) -> Result<(), String> {
        self.build(source, out, &["-target:library".into()], "none")
    }

    /// Compiles a program with a library of the tests and a file inside, which
    /// has a name there.
    pub fn compile_holding(&self, source: &Path, out: &Path, library: &Path, (file, name): (&Path, &str)) -> Result<(), String> {
        self.build(source, out, &["-optimize+".into(), format!("-r:{}", library.display()), format!("-resource:{},{name}", file.display())], "none")
    }

    /// Compiles the program that makes its windows with code. The texts of one
    /// of them are in a file.
    pub fn compile_window(&self, out: &Path) -> Result<(), String> {
        let (library, list) = (out.with_extension("forms.dll"), out.with_extension("about.resources"));
        self.library(&dotnet_source("libraries/Forms"), &library)?;
        let texts = [("$this.Text", "About Notes"), ("words.Text", "Written for the \"tests\"")];
        std::fs::write(&list, baml::resources(&[], &texts)).map_err(|e| e.to_string())?;
        self.compile_holding(&dotnet_source("Window"), out, &library, (&list, "Notes.About.resources"))
    }

    /// Compiles the program that has a window in a file.
    pub fn compile_markup(&self, dir: &Path) -> Result<PathBuf, String> {
        let [library, list, out] = ["wpf.dll", "g.resources", "markup.exe"].map(|f| dir.join(format!("{}-{f}", self.name)));
        self.library(&dotnet_source("libraries/Markup"), &library)?;
        std::fs::write(&list, baml::resources(&[("mainwindow.baml", baml::window())], &[])).map_err(|e| e.to_string())?;
        self.compile_holding(&dotnet_source("Markup"), &out, &library, (&list, "markup.g.resources"))?;
        Ok(out)
    }

    fn build(&self, source: &Path, out: &Path, options: &[String], symbols: &str) -> Result<(), String> {
        let mut command = match &self.modern {
            None => Command::new("mcs"),
            Some((compiler, libraries)) => {
                let mut command = Command::new("dotnet");
                command.arg("exec").arg(compiler).args(["-nologo", "-noconfig", "-nostdlib", "-langversion:latest", "-warn:0"]);
                command.arg(if symbols == "none" { "-debug-".into() } else { format!("-debug:{symbols}") });
                command.args(libraries.iter().map(|l| format!("-r:{}", l.display())));
                command
            }
        };
        let done = command.arg("-unsafe").args(options).arg(format!("-out:{}", out.display())).arg(source).output().map_err(|e| e.to_string())?;
        if !done.status.success() {
            return Err(String::from_utf8_lossy(&[done.stdout, done.stderr].concat()).into_owned());
        }
        let version = &self.version;
        let config = format!(
            r#"{{"runtimeOptions":{{"tfm":"net{version}","framework":{{"name":"Microsoft.NETCore.App","version":"{version}.0"}}}}}}"#
        );
        std::fs::write(out.with_extension("runtimeconfig.json"), config).map_err(|e| e.to_string())
    }

    /// What a program writes, and the code it ends with.
    pub fn run(program: &Path) -> String {
        let done = Command::new("dotnet").arg("exec").arg(program).output().unwrap();
        format!("{}{}{:?}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr), done.status.code())
    }
}

/// Whether C++ programs can be compiled in the way of Visual C++.
pub fn makes_visual() -> bool {
    let ready = ["clang++", "lld-link"].into_iter().all(installed) && Command::new("llvm-dlltool").output().is_ok();
    if !ready {
        eprintln!("skipped: no compiler in the way of Visual C++");
    }
    ready
}

/// Compiles a C++ program in the way of Visual C++. `cpu` is the name that Clang
/// gives to the processor, `machine` the one of `llvm-dlltool`.
pub fn compile_visual([cpu, machine]: [&str; 2], flags: &[&str], source: &Path, out: &Path) -> Result<(), String> {
    let target = &format!("--target={cpu}-pc-windows-msvc");
    let file = |extension| out.with_extension(extension);
    let write = |path: &Path, text: &str| std::fs::write(path, text).map_err(|e| e.to_string());
    let run = |command: &mut Command| {
        let done = command.output().map_err(|e| e.to_string())?;
        if done.status.success() { Ok(()) } else { Err([done.stdout, done.stderr].map(|t| String::from_utf8_lossy(&t).into_owned()).concat()) }
    };
    // What the library of Visual C++ brings. Names for x86 have one more underscore.
    let (word, handler) = if cpu == "i686" { ("long", "__imp____CxxFrameHandler3") } else { ("quad", "__imp___CxxFrameHandler3") };
    let library = ".globl __main\n__main: ret\n.globl ___main\n___main: ret\n.globl _purecall\n_purecall: ret\n.globl __purecall\n__purecall: ret\n.globl _fltused\n_fltused: ret\n.globl __fltused\n__fltused: ret\n\
                   .section .rdata,\"dr\"\n.globl \"??_7type_info@@6B@\"\n\"??_7type_info@@6B@\": .quad 0\n";
    // What Control Flow Guard calls until Windows replaces it.
    let guard = match cpu {
        "i686" => ".balign 8\n.globl ___guard_check_icall_fptr\n___guard_check_icall_fptr: .long nothing\n.text\nnothing: ret\n",
        "aarch64" => ".balign 8\n.globl __guard_check_icall_fptr\n__guard_check_icall_fptr: .quad nothing\n.text\nnothing: ret\n",
        _ => ".balign 8\n.globl __guard_dispatch_icall_fptr\n__guard_dispatch_icall_fptr: .quad go\n.text\ngo: jmp *%rax\n",
    };
    let guarded = if flags.contains(&"-cfguard") { "/guard:cf" } else { "/guard:no" };
    // A start-up code that calls the main function, as real ones do.
    let (entry, start) = match cpu {
        "i686" => ("start", ".text\n.globl _start\n_start: pushl 8(%esp)\npushl 8(%esp)\npushl 8(%esp)\ncall _main\naddl $12, %esp\nret\n"),
        _ => ("main", ""),
    };
    write(&file("s"), &format!("{library}.{word} {handler}\n{guard}{start}"))?;
    // For x86, some functions say how many bytes they receive.
    let throw = if cpu == "i686" { "_CxxThrowException@8" } else { "_CxxThrowException" };
    write(&file("def"), &format!("LIBRARY msvcrt.dll\nEXPORTS\n{throw}\n__CxxFrameHandler3\n__std_terminate\nfree\nmalloc\nprintf\nputchar\nputs\n"))?;
    run(Command::new("clang++").arg(target).arg("-fno-exceptions").args(flags).args(["-w", "-c", "-o"]).args([&file("o"), source]))?;
    run(Command::new("clang").args([target, "-c", "-o"]).args([file("start.o"), file("s")]))?;
    run(Command::new("llvm-dlltool").args(["-m", machine, "-d"]).arg(file("def")).arg("-l").arg(file("lib")).arg("-k"))?;
    // The program takes the rest from the library of Visual C++.
    let object = std::fs::read(file("o")).map_err(|e| e.to_string())?;
    let names = object.split(|b| *b == 0).filter_map(|n| std::str::from_utf8(n).ok()?.strip_prefix("__imp_?").map(|n| format!("?{n}\n")));
    write(&file("imports.def"), &format!("LIBRARY msvcp140.dll\nEXPORTS\n{}", names.collect::<String>()))?;
    run(Command::new("llvm-dlltool").args(["-m", machine, "-d"]).arg(file("imports.def")).arg("-l").arg(file("imports.lib")))?;
    let inputs = [file("o"), file("start.o"), file("lib"), file("imports.lib")];
    run(Command::new("lld-link").args(["/nologo", &format!("/entry:{entry}"), "/subsystem:console", "/nodefaultlib", "/safeseh:no", guarded]).args(inputs).arg(format!("/out:{}", out.display())))
}
