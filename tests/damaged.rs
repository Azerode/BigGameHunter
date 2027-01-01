//! Damaged and hostile files must give a result or an error, never a crash.

mod common;

use bgh::decompile::Decompiler;
use bgh::dotnet::given::Item;
use bgh::dotnet::needs::needs;
use bgh::dotnet::triggers::triggers;
use bgh::dotnet::whole::Whole;
use bgh::dotnet::Assembly;
use bgh::features::{behaviours::behaviours, features};
use bgh::image::{Arch, Image};
use bgh::model::Program;
use bgh::outline;
use bgh::project::Project;
use bgh::signatures;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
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

/// Changes some bytes. A few areas matter more than others.
fn damage(original: &[u8], areas: &[(usize, usize)], r: &mut Random) -> Vec<u8> {
    const VALUES: [u8; 6] = [0, 0xff, 0x7f, 0x80, 1, 0xfe];
    let mut bytes = original.to_vec();
    if r.next(8) == 0 {
        bytes.truncate(r.next(original.len()));
    }
    for _ in 0..=r.next(12) {
        let (start, end) = if r.next(2) == 0 { areas[r.next(areas.len())] } else { (0, bytes.len()) };
        let at = start + r.next(end - start);
        for i in 0..[1, 1, 2, 4, 8][r.next(5)] {
            let value = if r.next(2) == 0 { VALUES[r.next(6)] } else { r.next(256) as u8 };
            if let Some(b) = bytes.get_mut(at + i) {
                *b = value;
            }
        }
    }
    bytes
}

/// Headers hold the sizes and offsets that loaders trust.
const HEADERS: (usize, usize) = (0, 1024);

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
        for (name, flags) in [("switches", "-O0"), ("numbers", "-O2"), ("orders", "-O2")] {
            let out = dir.join(format!("{name}{i}"));
            let orders = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/structs/orders.c");
            let source = common::programs().into_iter().chain([orders]).find(|p| p.ends_with(format!("{name}.c"))).unwrap();
            common::compile(c, &[flags, target, "-s"], &source, &out).unwrap();
            let out = if out.exists() { out } else { out.with_extension("exe") };
            originals.push(std::fs::read(out).unwrap());
        }
    }
    try_damaged(&dir, originals.len(), 400, &|i, r| Image::load(&damage(&originals[i], &[HEADERS], r)).ok().map(|i| (i, Project::default())));
}

#[test]
fn damaged_forms_never_crash() {
    let dir = common::scratch("damaged-forms");
    let (native, places) = common::forms::program(true);
    let originals = [native, common::forms::program(false).0];
    // The tables come after the code.
    let start = (places["frmMain.links"] - 0x40_1000) as usize + 0x200;
    let areas = [(start, originals[0].len()), ((places["form data"] - 0x40_1000) as usize + 0x200, originals[0].len()), HEADERS];
    try_damaged(&dir, originals.len(), 3000, &|i, r| Image::load(&damage(&originals[i], &areas, r)).ok().map(|i| (i, Project::default())));
}

/// The libraries of other makers that a program of the same folder uses.
#[test]
fn damaged_type_libraries_never_crash() {
    let dir = common::scratch("damaged-type-libraries");
    let program = common::forms::program(true).0;
    let library = common::typelib::library();
    let whole = bgh::typelib::read(&library);
    assert_eq!(whole.len(), 1);
    for at in 0..library.len() {
        drop(bgh::typelib::read(&library[..at]));
        for value in [0, 1, 0x7f, 0x80, 0xff] {
            let mut bad = library.clone();
            bad[at] = value;
            drop(bgh::typelib::read(&bad));
        }
    }
    try_damaged(&dir, 1, 1000, &|_, r| {
        let mut image = Image::load(&program).ok()?;
        image.types = bgh::typelib::read(&damage(&library, &[(0, library.len())], r));
        Some((image, Project::default()))
    });
}

#[test]
fn damaged_classes_never_crash() {
    let dir = common::scratch("damaged-classes");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/classes/shapes.cpp");
    let mut files = Vec::new();
    for compiler in ["g++", "clang++"].into_iter().filter(|c| common::installed(c) && (*c == "g++" || !cfg!(windows))) {
        files.push(dir.join(format!("{compiler}-gnu.exe")));
        common::compile(compiler, &["-O1"], &source, files.last().unwrap()).unwrap();
    }
    for processor in [["x86_64", "i386:x86-64"], ["i686", "i386"]].into_iter().filter(|_| common::makes_visual()) {
        files.push(dir.join(format!("{}.exe", processor[0])));
        common::compile_visual(processor, &["-O1", "-Xclang", "-cfguard"], &source, files.last().unwrap()).unwrap();
    }
    if files.is_empty() {
        return;
    }
    let originals: Vec<Vec<u8>> = files.iter().map(|f| std::fs::read(f).unwrap()).collect();
    // The names, the descriptions and the tables are in the data.
    let areas: Vec<Vec<(usize, usize)>> = originals
        .iter()
        .map(|bytes| {
            let image = Image::load(bytes).unwrap();
            let sections = image.sections.iter().filter(|s| !s.exec && s.data.len() > 64);
            sections.filter_map(|s| bytes.windows(64).position(|w| w == &s.data[..64]).map(|at| (at, at + s.data.len()))).collect()
        })
        .collect();
    try_damaged(&dir, originals.len(), 1000, &|i, r| Image::load(&damage(&originals[i], &areas[i], r)).ok().map(|i| (i, Project::default())));
}

/// The tables of exceptions are lists that can lead anywhere, even back to
/// themselves.
#[test]
fn damaged_exceptions_never_crash() {
    let dir = common::scratch("damaged-exceptions");
    let source = |name: &str| Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join(name);
    let mut files = Vec::new();
    for compiler in ["g++", "x86_64-w64-mingw32-g++", "i686-w64-mingw32-g++"].into_iter().filter(|c| common::installed(c)) {
        files.push(dir.join(format!("{compiler}.exe")));
        common::compile(compiler, &["-O1"], &source("classes/shapes.cpp"), files.last().unwrap()).unwrap();
    }
    if common::makes_visual() {
        files.push(dir.join("visual.exe"));
        common::compile_visual(["x86_64", "i386:x86-64"], &["-fexceptions", "-fcxx-exceptions", "-O1"], &source("exceptions/visual.cpp"), files.last().unwrap()).unwrap();
        for name in ["visual.cpp", "registered.s"] {
            files.push(dir.join(format!("{name}.x86.exe")));
            let code = source(&format!("exceptions/{name}"));
            let flags: &[&str] = if name.ends_with(".s") { &[] } else { &["-fexceptions", "-fcxx-exceptions", "-O1"] };
            common::compile_visual(["i686", "i386"], flags, &code, files.last().unwrap()).unwrap();
        }
    }
    if files.is_empty() {
        return;
    }
    let originals: Vec<Vec<u8>> = files.iter().map(|f| std::fs::read(f).unwrap()).collect();
    let areas: Vec<Vec<(usize, usize)>> = originals
        .iter()
        .map(|bytes| {
            let image = Image::load(bytes).unwrap();
            let tables = image.sections.iter().filter(|s| [".eh_fram", ".gcc_exc", ".xdata", ".rdata"].iter().any(|n| s.name.starts_with(n)) && s.data.len() > 64);
            tables.filter_map(|s| bytes.windows(64).position(|w| w == &s.data[..64]).map(|at| (at, at + s.data.len()))).collect()
        })
        .collect();
    try_damaged(&dir, originals.len(), 1000, &|i, r| Image::load(&damage(&originals[i], &areas[i], r)).ok().map(|i| (i, Project::default())));
}

/// The function table of Go leads to names, files, and descriptions of the
/// parameters.
#[test]
fn damaged_go_programs_never_crash() {
    let dir = common::scratch("damaged-go");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/go/shop.go");
    let mut originals: Vec<(Vec<u8>, Vec<(usize, usize)>)> = Vec::new();
    for target in [["linux", "amd64"], ["windows", "386"], ["linux", "arm64"]] {
        let file = dir.join(format!("{}.exe", target[1]));
        if !common::compile_go(target, &["-ldflags=-s -w"], &source, &file) {
            return;
        }
        let bytes = std::fs::read(file).unwrap();
        // The start of the table, then the place that leads to all the others.
        let header = |b: &[u8]| b[1..6] == [0xff, 0xff, 0xff, 0, 0] && b[0] == 0xf1 && matches!(b[6..8], [1 | 4, 4 | 8]);
        let table = bytes.windows(8).position(header).unwrap();
        let image = Image::load(&bytes).unwrap();
        let home = image.sections.iter().find(|s| s.data.windows(8).any(|w| header(w) && w == &bytes[table..table + 8])).unwrap();
        let addr = home.addr + home.data.windows(8).position(header).unwrap() as u64;
        let word = usize::from(image.abi.word());
        let module = bytes.windows(word).position(|w| w == &addr.to_le_bytes()[..word]).unwrap();
        originals.push((bytes, vec![(table, table + 128), (table, table + 200_000), (module, module + 400)]));
    }
    // Most of the time goes into programs that are no longer known as Go, which
    // the other tests damage enough.
    let known = |image: &Image| bgh::packs::select(image).1.score > 0 && bgh::packs::select(image).0.manifest().name == "Go";
    try_damaged(&dir, originals.len(), 150, &|i, r| {
        let (bytes, areas) = &originals[i];
        Image::load(&damage(bytes, areas, r)).ok().filter(known).map(|i| (i, Project::default()))
    });
}

/// The version, the names, the constant texts, the tables of the classes and the
/// table that leads to the start of the program.
#[test]
fn damaged_pascal_programs_never_crash() {
    let dir = common::scratch("damaged-pascal");
    let sources = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pascal");
    let mut originals: Vec<(Vec<u8>, Vec<(usize, usize)>)> = Vec::new();
    for (name, symbols) in [("shop", "-Xs-"), ("shop", "-Xs"), ("zoo", "-Xs-"), ("zoo", "-Xs")] {
        let file = dir.join(format!("{name}{symbols}.exe"));
        if !common::compile_pascal(&["-O2", symbols], &sources.join(format!("{name}.pas")), &file) {
            return;
        }
        let bytes = std::fs::read(file).unwrap();
        let image = Image::load(&bytes).unwrap();
        let sections = image.sections.iter().filter(|s| [".rodata", ".data"].contains(&s.name.as_str()) && s.data.len() > 64);
        let place = |s: &[u8]| bytes.windows(64).position(|w| w == &s[..64]).map(|at| (at, at + s.len()));
        let mut areas: Vec<(usize, usize)> = sections.filter_map(|s| place(&s.data)).collect();
        // The table is at the start of the variables.
        areas.extend(areas.clone().iter().map(|a| (a.0, a.0 + 64)));
        areas.extend(bytes.windows(7).position(|w| w == b"P$SHOP_").map(|at| (at, at + 400)));
        // The name of a class is between its table and the next one.
        let class = bytes.windows(5).position(|w| w == b"\x04TDog").map(|at| (at - 240, at + 240));
        areas.extend([class; 4].into_iter().flatten());
        assert!(areas.len() >= 4, "{areas:?}");
        originals.push((bytes, areas));
    }
    let known = |image: &Image| bgh::packs::select(image).0.manifest().name == "Free Pascal";
    try_damaged(&dir, originals.len(), 100, &|i, r| {
        let (bytes, areas) = &originals[i];
        Image::load(&damage(bytes, areas, r)).ok().filter(known).map(|i| (i, Project::default()))
    });
}

/// The names of Rust, the places of its errors, the tables of its types and the
/// lengths of its texts.
#[test]
fn damaged_rust_programs_never_crash() {
    let dir = common::scratch("damaged-rust");
    let sources = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/rust");
    let mut originals: Vec<(Vec<u8>, Vec<(usize, usize)>)> = Vec::new();
    let named = &["-O", "-Csymbol-mangling-version=v0"][..];
    let stripped = &["-O", "-Cstrip=symbols"][..];
    let (windows, arm) = (Some("i686-pc-windows-gnu"), Some("aarch64-unknown-linux-gnu"));
    let builds = [("shop.rs", None, named), ("shop.rs", windows, stripped), ("shop.rs", arm, stripped), ("drawing.rs", None, named), ("drawing.rs", arm, stripped), ("lists.rs", None, stripped), ("lists.rs", windows, named)];
    for (n, (source, target, flags)) in builds.into_iter().enumerate() {
        let file = dir.join(format!("{n}.exe"));
        if !common::compile_rust(target, flags, &sources.join(source), &file) {
            continue;
        }
        let bytes = std::fs::read(file).unwrap();
        let image = Image::load(&bytes).unwrap();
        const CONSTANTS: &[&str] = &[".rodata", ".rdata", ".data.rel.ro", ".eh_frame", ".pdata"];
        let sections = image.sections.iter().filter(|s| CONSTANTS.contains(&s.name.as_str()) && s.data.len() > 64);
        let place = |s: &[u8]| bytes.windows(64).position(|w| w == &s[..64]).map(|at| (at, at + s.len()));
        let mut areas: Vec<(usize, usize)> = sections.filter_map(|s| place(&s.data)).collect();
        // The names, where there are some.
        areas.extend(bytes.windows(4).position(|w| w == b"_RNv").map(|at| (at, at + 20_000)));
        assert!(!areas.is_empty());
        originals.push((bytes, areas));
    }
    let known = |image: &Image| bgh::packs::select(image).0.manifest().name == "Rust";
    try_damaged(&dir, originals.len(), 60, &|i, r| {
        let (bytes, areas) = &originals[i];
        Image::load(&damage(bytes, areas, r)).ok().filter(known).map(|i| (i, Project::default()))
    });
}

#[test]
fn damaged_symbols_never_crash() {
    let Some(cc) = common::compiler() else { return };
    let dir = common::scratch("damaged-symbols");
    // A program, and its symbols in one or more places.
    let mut originals: Vec<(Vec<u8>, BTreeMap<String, Vec<u8>>)> = Vec::new();
    let mut add = |out: &Path, compile: &dyn Fn(&Path)| {
        for source in common::records() {
            compile(&source);
            let bytes = std::fs::read(out).unwrap();
            let mut image = Image::load(&bytes).unwrap();
            if let Ok(pdb) = std::fs::read(out.with_extension("pdb")) {
                image.attach_symbols(&pdb).unwrap();
            }
            assert!(!image.debug.is_empty());
            originals.push((bytes, image.debug));
        }
    };
    let out = dir.join("program.exe");
    for flags in [["-gdwarf-4", "-O0"], ["-gdwarf-5", "-O2"]] {
        add(&out, &|source| common::compile(cc, &flags, source, &out).unwrap());
    }
    if !cfg!(windows) && common::makes_windows() {
        for (machine, flag) in [(common::WINDOWS_X64, "-O2"), (common::WINDOWS_X86, "-O0")] {
            let (flags, out) = (["-g", "-gcodeview", flag], dir.join(format!("{}.exe", machine[0])));
            add(&out, &|source| common::compile_windows(machine, &flags, source, &out).unwrap());
        }
    }
    try_damaged(&dir, originals.len(), 300, &|i, r| {
        let (program, debug) = &originals[i];
        let mut image = Image::load(program).ok()?;
        let hit = r.next(debug.len());
        let change = |(n, (name, bytes)): (usize, (&String, &Vec<u8>))| {
            (name.clone(), if n == hit { damage(bytes, &[(0, bytes.len().min(4096))], r) } else { bytes.clone() })
        };
        image.debug = debug.iter().enumerate().map(change).collect();
        Some((image, Project::default()))
    });
}

#[test]
fn damaged_libraries_never_crash() {
    let Some(cc) = common::compiler() else { return };
    let dir = common::scratch("damaged-libraries");
    let mut compilers = vec![(cc, "-O2")];
    let others = [("x86_64-w64-mingw32-gcc", "-O2"), ("i686-w64-mingw32-gcc", "-O2"), ("aarch64-linux-gnu-gcc", "-O2")];
    compilers.extend(others.into_iter().filter(|c| common::installed(c.0)));
    // Each time a program, one of its object files, and the signatures of it.
    let mut originals = Vec::new();
    for (i, (cc, flag)) in compilers.iter().enumerate() {
        let source = common::programs().into_iter().find(|p| p.ends_with("numbers.c")).unwrap();
        let (object, program) = (dir.join(format!("{i}.o")), dir.join(format!("{i}.exe")));
        common::compile(cc, &[flag, "-c"], &source, &object).unwrap();
        common::compile(cc, &[flag, "-s"], &source, &program).unwrap();
        let object = std::fs::read(object).unwrap();
        let library = signatures::read(&object, &|_| false).unwrap();
        let set = signatures::Set::new("numbers", library.target, &[library]);
        assert!(!set.signatures.is_empty());
        originals.push((std::fs::read(program).unwrap(), object, signatures::encode(&set)));
    }
    let mut r = Random(1);
    let mut used = 0;
    for round in 0..3000 {
        let (program, object, set) = &originals[round % originals.len()];
        let areas = [HEADERS, (object.len().saturating_sub(2048), object.len())];
        if let Ok(library) = signatures::read(&damage(object, &areas, &mut r), &|_| false) {
            signatures::Set::new("damaged", library.target, &[library]);
        }
        if let Ok(set) = signatures::decode(&damage(set, &[(0, set.len())], &mut r)) {
            let image = Image::load(program).unwrap();
            let starts: Vec<u64> = image.unwind.iter().map(|u| u.0).collect();
            signatures::search(&image, &[set], &starts);
            used += 1;
        }
    }
    assert!(used > 100, "only {used} damaged files were read");
}

#[test]
fn damaged_dotnet_programs_never_crash() {
    let dir = common::scratch("damaged-dotnet");
    let mut originals = Vec::new();
    for compiler in common::DotNet::all() {
        for (name, release) in [("Flow", true), ("Values", false), ("Objects", true), ("Unsafe", false), ("Sugar", true), ("Lambdas", false), ("Modern", true), ("Made", true), ("Machines", true), ("Dynamic", true), ("Features", true), ("Window", true), ("Long", true), ("Waits", true), ("Waits", false), ("Tuples", true), ("Patterns", true)] {
            let out = dir.join(format!("{name}-{release}-{}.exe", compiler.name));
            if matches!(name, "Modern" | "Made" | "Machines" | "Dynamic" | "Long" | "Waits" | "Tuples" | "Patterns") && compiler.is_old() {
                continue;
            }
            if name == "Window" {
                compiler.compile_window(&out).unwrap();
            } else {
                compiler.compile(&common::dotnet_source(name), &out, release).unwrap();
            }
            let bytes = std::fs::read(out).unwrap();
            // The code of the methods is before the tables.
            let tables = bytes.windows(4).position(|w| w == b"BSJB").unwrap();
            let areas = [HEADERS, (512, tables), (tables, tables + 256), (tables, bytes.len().min(tables + 8192))];
            originals.push((bytes, areas));
        }
    }
    if originals.is_empty() {
        return;
    }
    // A program with a window in a file, damaged there.
    for compiler in common::DotNet::all() {
        let bytes = std::fs::read(compiler.compile_markup(&dir).unwrap()).unwrap();
        let window = common::baml::window();
        let start = bytes.windows(window.len()).position(|w| w == window).unwrap();
        let area = (start, start + window.len());
        originals.push((bytes, [area, area, area, (start - 100, start)]));
    }
    try_damaged(&dir, originals.len(), 3000, &|i, r| {
        let (bytes, areas) = &originals[i];
        Image::load(&damage(bytes, areas, r)).ok().map(|i| (i, Project::default()))
    });
}

/// Every byte of the description of a window, and of a list of resources, with
/// some other values, and every place where the file can stop.
#[test]
fn damaged_descriptions_never_crash() {
    use bgh::dotnet::{baml, resources};
    let window = common::baml::window();
    let whole = baml::read(&window).unwrap();
    let list = common::baml::resources(&[("a.baml", window.clone())], &[("text", "words")]);
    assert_eq!(resources::list(&list).unwrap()["text"], resources::Entry::Text("words".into()));
    let mut changed = 0;
    // The last byte only says that the file ends.
    for at in 0..window.len() - 1 {
        assert_eq!(baml::read(&window[..at]), None, "{at}");
        for value in [0, 1, 0x7f, 0x80, 0xff] {
            let mut bad = window.clone();
            bad[at] = value;
            changed += u32::from(baml::read(&bad).as_ref() != Some(&whole));
        }
    }
    assert!(changed > 1000, "{changed}");
    for at in 0..list.len() {
        drop(resources::list(&list[..at]));
        for value in [0, 1, 0x7f, 0x80, 0xff] {
            let mut bad = list.clone();
            bad[at] = value;
            drop(resources::list(&bad));
        }
    }
}

/// The names of variables come from a file that can be damaged too.
#[test]
fn damaged_names_never_crash() {
    let dir = common::scratch("damaged-names");
    let Some(compiler) = common::DotNet::all().into_iter().next() else { return };
    let program = dir.join("program.exe");
    compiler.compile_with(&common::dotnet_source("Flow"), &program, true, "portable").unwrap();
    let (bytes, names) = (std::fs::read(&program).unwrap(), std::fs::read(program.with_extension("pdb")).unwrap());
    let areas = [(0, 256), (0, 256), (0, names.len()), (names.len() / 2, names.len())];
    try_damaged(&dir, 1, 1000, &|_, r| {
        let mut image = Image::load(&bytes).ok()?;
        image.debug.insert(bgh::dotnet::names::PORTABLE.to_string(), damage(&names, &areas, r));
        Some((image, Project::default()))
    });
}

/// Projects can be written by anybody, with any type at any place.
#[test]
fn damaged_projects_never_crash() {
    let Some(cc) = common::compiler() else { return };
    let dir = common::scratch("damaged-projects");
    let mut compilers = vec![(cc, "-O1")];
    let others = [("i686-w64-mingw32-gcc", "-O1"), ("aarch64-linux-gnu-gcc", "-O2")];
    compilers.extend(others.into_iter().filter(|c| common::installed(c.0)));
    let build = |(i, (cc, flag)): (usize, &(&str, &str))| {
        let program = dir.join(format!("{i}.exe"));
        common::compile(cc, &[flag, "-s"], &common::records()[0], &program).unwrap();
        let bytes = std::fs::read(program).unwrap();
        let image = || Image::load(&bytes).unwrap();
        let functions: Vec<u64> = Program::analyse(image()).own_functions().map(|f| f.addr).collect();
        let data: Vec<u64> = image().sections.iter().filter(|s| !s.exec).map(|s| s.addr).collect();
        (bytes, functions, data)
    };
    let originals: Vec<_> = compilers.iter().enumerate().map(build).collect();
    let types = [
        "int", "char *", "double", "float", "void", "struct a", "struct a *", "struct b *", "union c", "unsigned char", "long long", "struct missing *",
        "short *", "void **",
    ];
    try_damaged(&dir, originals.len(), 600, &|i, r| {
        let (program, functions, data) = &originals[i];
        let t = |r: &mut Random| types[r.next(types.len())];
        let mut text = Project::new(program).write();
        text += &format!("struct a {{ {} x; {} y[{}]; struct a *next; }};\n", t(r), t(r), r.next(5));
        text += &format!("struct b {{ struct a in; {} (*f)(int); }};\nunion c {{ {} x; struct b y; }};\n", t(r), t(r));
        for (n, f) in functions.iter().enumerate() {
            let params: Vec<String> = (0..r.next(5)).map(|p| format!("{} p{p}", t(r))).collect();
            let inside = if r.next(8) == 0 { r.next(16) as u64 } else { 0 };
            text += &format!("function 0x{:x} {} f{n}({})\nlocal 0x{f:x} v1 v2\n", f + inside, t(r), params.join(", "));
        }
        for (n, d) in data.iter().flat_map(|d| (0..4).map(move |k| d + k * 8)).enumerate() {
            text += &format!("variable 0x{:x} {} d{n}[{}]\n", d + r.next(8) as u64, t(r), 1 + r.next(300));
        }
        if r.next(4) == 0 {
            let len = text.len();
            text = String::from_utf8_lossy(&damage(text.as_bytes(), &[(0, len)], r)).into_owned();
        }
        // Lines that cannot be read are refused; those before them stay.
        let mut project = Project::new(program);
        text.lines().skip(2).for_each(|l| drop(project.set(l)));
        drop(Project::parse(&text));
        Some((Image::load(program).ok()?, project))
    });
}

/// Cases that run now, in all the tests of this file.
static RUNNING: Mutex<usize> = Mutex::new(0);
static ENDED: Condvar = Condvar::new();

/// A processor for one case. The tests run side by side, and the time that a
/// case spends waiting for the others tells nothing about the application.
struct Turn;

impl Turn {
    fn wait() -> Turn {
        let most = std::thread::available_parallelism().map_or(1, |n| n.get());
        *ENDED.wait_while(RUNNING.lock().unwrap(), |n| *n >= most).unwrap() += 1;
        Turn
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        *RUNNING.lock().unwrap() -= 1;
        ENDED.notify_one();
    }
}

/// Analyses damaged programs, and reports those that crash or take too long.
fn try_damaged(dir: &Path, originals: usize, rounds: usize, make: &(dyn Fn(usize, &mut Random) -> Option<(Image, Project)> + Sync)) {
    let number = |name: &str, default| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default);
    let (rounds, seed) = (number("BGH_FUZZ_ROUNDS", rounds), number("BGH_FUZZ_SEED", 1));
    let failures = Mutex::new(Vec::new());
    let slowest = Mutex::new((Duration::ZERO, 0, 0));
    std::panic::set_hook(Box::new(|_| ()));
    let next = AtomicUsize::new(0);
    let worker = || loop {
        let i = next.fetch_add(1, Ordering::Relaxed);
        if i >= rounds {
            break;
        }
        let turn = Turn::wait();
        let mut r = Random(((i + seed * 1_000_000) as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        r.next(1);
        // This file exists while the case runs, so that one that never ends can be found.
        // Its number and the seed are enough to make the same damage again.
        let file = dir.join(format!("case{i}"));
        std::fs::write(&file, format!("seed {seed}")).unwrap();
        let start = Instant::now();
        // A program that contains a library can have two thousand functions, and
        // damage can hide that they belong to it.
        let functions = AtomicUsize::new(0);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let Some((image, project)) = make(i % originals, &mut r) else { return Vec::new() };
            if image.dotnet.is_some() {
                let Ok(mut a) = Assembly::load(&image) else { return Vec::new() };
                (0..a.methods.len()).filter_map(|m| a.body(m)).for_each(|b| b.code.iter().for_each(|i| drop(a.show(b.addr, i))));
                let whole = Whole::new(&a, None);
                let subject = whole.subject(&a, &project);
                drop((features(&subject), behaviours(&subject), triggers(&a, &whole)));
                drop(bgh::dotnet::forms::windows(&a, &whole).map(|o| o.pages()));
                let some = needs(&a, &(0..a.methods.len()).skip(i % a.methods.len().max(1)).take(1).collect(), None);
                drop(bgh::packs::managed(&a).0.write(&a, Some(&some)));
                // Another name and a comment for all that has one.
                let mut names = Project::default();
                for item in a.items() {
                    let list = if let Item::Type(_) = item { &mut names.types } else { &mut names.functions };
                    list.insert(a.item_address(item), format!("n{}", a.item_address(item)));
                    names.comments.insert(a.item_address(item), "Here.".into());
                }
                a.apply(&names);
                let output = bgh::packs::managed(&a).0.write(&a, None);
                return output.functions.into_iter().filter(|f| f.notes.iter().any(|n| n.starts_with("this program made an error"))).map(|f| f.name).collect();
            }
            if !matches!(image.arch, Arch::X86 | Arch::X64 | Arch::Arm64) {
                return Vec::new();
            }
            let program = Program::with_project(image, Vec::new(), project);
            let decompiler = Decompiler::new(&program, None);
            let output = decompiler.write();
            let triggers = bgh::features::triggers::triggers(&program, &decompiler, &output);
            drop(bgh::features::forms::windows(&program, &triggers).map(|o| o.pages()));
            drop(bgh::classes::text::pages(&program));
            drop(program.outline.iter().map(|o| outline::text(&o.pages(), &|a| a.to_string())).collect::<Vec<String>>());
            functions.store(output.functions.len(), Ordering::Relaxed);
            output.functions.into_iter().filter(|f| f.level == "L0").map(|f| f.name).collect()
        }));
        let (time, functions) = (start.elapsed(), functions.load(Ordering::Relaxed));
        drop(turn);
        let mut longest = slowest.lock().unwrap();
        *longest = (*longest).max((time, i, functions));
        drop(longest);
        let problem = match result {
            Err(_) => "crash".to_string(),
            Ok(lost) if !lost.is_empty() => format!("cannot decompile {lost:?}"),
            Ok(_) if time > Duration::from_secs(20) + Duration::from_millis(20) * functions as u32 => format!("too slow, {time:.1?} for {functions} functions"),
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
    // Not through `eprintln`, which only shows in tests that fail.
    let (time, case, functions) = slowest.into_inner().unwrap();
    let _ = writeln!(std::io::stderr(), "{}: case {case} is the slowest, {time:.1?} for {functions} functions", dir.file_name().unwrap().display());
    let failures = failures.into_inner().unwrap();
    assert!(failures.is_empty(), "{failures:#?}");
}

/// A frame whose rules go on in the memory that starts as zeros, for a gigabyte.
/// Only what is in the file is read.
#[test]
#[cfg(target_os = "linux")]
fn sizes_that_the_file_does_not_have_take_no_time() {
    if !common::installed("g++") {
        return;
    }
    const SIZE: u32 = 0x4000_0000;
    let dir = common::scratch("damaged-sizes");
    let file = dir.join("shapes");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/classes/shapes.cpp");
    common::compile("g++", &["-O1"], &source, &file).unwrap();
    let mut bytes = std::fs::read(file).unwrap();
    let number = |bytes: &[u8], at: usize, size: usize| bytes[at..at + size].iter().rev().fold(0, |v, b| v << 8 | usize::from(*b));
    let header = |n: usize| number(&bytes, 0x28, 8) + 64 * n;
    let names = number(&bytes, header(number(&bytes, 0x3e, 2)) + 0x18, 8);
    let section = |name: &[u8]| header((0..number(&bytes, 0x3c, 2)).find(|n| bytes[names + number(&bytes, header(*n), 4)..].starts_with(name)).unwrap());
    let (frames, zeros) = (section(b".eh_frame\0"), section(b".bss\0"));
    let [table, table_at, zeros_at] = [frames + 0x10, frames + 0x18, zeros + 0x10].map(|at| number(&bytes, at, 8));
    // A function whose shared part has the place of what to do with exceptions.
    let mut at = table_at;
    loop {
        let shared = at + 4 - number(&bytes, at + 4, 4);
        if number(&bytes, at + 4, 4) != 0 && bytes[shared + 9..].starts_with(b"zPLR\0") {
            break;
        }
        at += 4 + number(&bytes, at, 4);
    }
    // Its rules start after a length, which is written here with four bytes.
    let length = at + 16;
    let distance = zeros_at + 16 - (table + length + 4 - table_at);
    let written = [0, 7, 14, 21].map(|shift| (distance >> shift) as u8 & 0x7f | if shift < 21 { 0x80 } else { 0 });
    bytes[length..length + 4].copy_from_slice(&written);
    bytes[at..at + 4].copy_from_slice(&(SIZE - 0x1_0000).to_le_bytes());
    bytes[zeros + 0x20..zeros + 0x28].copy_from_slice(&u64::from(SIZE).to_le_bytes());
    let start = Instant::now();
    Image::load(&bytes).unwrap();
    assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
}
