//! Rust. Its machine code is shown as C, with the names of the author, and
//! without the standard library that is inside every program.

mod code;
mod format;
mod known;
mod library;
mod names;
mod places;
mod tables;

use super::c::CPack;
use super::{Detection, LanguagePack, Manifest, CONTRACT};
use crate::ctype::{CType, Prototype};
use crate::image::{Format, Image, Symbol, SymbolKind};
use crate::model::Program;
use crate::symbols::LibraryType;
use code::{Constants, Function};
use places::{Owner, Place};
use std::collections::{BTreeMap, BTreeSet};

pub struct RustPack;

/// What the functions of the library are called in the list of libraries.
const LIBRARY: &str = "Rust standard library";

/// Symbols that every program has, when it keeps some.
const RUNTIME: &[&str] = &["rust_eh_personality", "rust_begin_unwind", "rust_panic", "__rust_alloc"];

/// The version of the compiler: `.comment` has it on Linux, and the paths of the
/// library have the number of its source everywhere.
fn made_with(image: &Image) -> Option<String> {
    let path = image.sections.iter().filter(|s| !s.exec).find_map(|s| {
        const START: &[u8] = b"/rustc/";
        const DIGITS: usize = 40;
        let starts = s.data.windows(START.len()).enumerate().filter(|(_, w)| *w == START).map(|(n, _)| n + START.len());
        let mut hashes = starts.filter_map(|n| s.data.get(n..n + DIGITS)).filter(|h| h.iter().all(u8::is_ascii_hexdigit));
        hashes.next().map(|h| String::from_utf8_lossy(&h[..9]).into_owned())
    })?;
    Some(format!("has places in the sources of the Rust library (version {path})"))
}

/// The names of the functions that the program keeps.
fn functions(image: &Image) -> impl Iterator<Item = &Symbol> {
    image.symbols.iter().filter(|s| s.kind == SymbolKind::Function)
}

/// The function that the author calls `main`. The one of C only gives it to the
/// library, with the table of its type.
fn find_main(image: &Image, all: &[Function]) -> Option<(u64, u64)> {
    let word = u64::from(image.abi.word());
    let starts: BTreeSet<u64> = all.iter().map(|f| f.start).collect();
    let is_table = |a: &u64| {
        let slot = |n: u64| image.read_uint(a + n * word, word);
        // Older versions have a function that gives the value back, with nothing
        // in it.
        let first = slot(0).is_some_and(|f| f == 0 || image.is_code(f));
        first && (slot(1), slot(2)) == (Some(word), Some(word)) && (3..6).all(|n| slot(n).is_some_and(|f| image.is_code(f)))
    };
    all.iter().filter(|f| f.uses.len() <= 4 && f.uses.iter().any(is_table)).find_map(|f| {
        let main = f.uses.iter().find(|a| starts.contains(a) && **a != f.start)?;
        Some((f.start, *main))
    })
}

/// What a place says about a function whose name is lost. Code from other files
/// can be copied in it, so the file with the most places wins.
fn source<'a>(f: &Function, places: &'a BTreeMap<u64, Place>) -> Option<&'a Place> {
    let used: Vec<&Place> = f.uses.iter().filter_map(|a| places.get(a)).collect();
    let owner = used.iter().map(|p| p.owner()).max()?;
    let own: Vec<&Place> = used.into_iter().filter(|p| p.owner() == owner).collect();
    let count = |file: &str| own.iter().filter(|p| p.file == file).count();
    let file = own.iter().max_by_key(|p| (count(&p.file), std::cmp::Reverse(&p.file)))?.file.as_str();
    own.into_iter().filter(|p| p.file == file).min_by_key(|p| p.line)
}

impl LanguagePack for RustPack {
    fn manifest(&self) -> Manifest {
        Manifest { name: "Rust", version: "1.0", contract: CONTRACT, architectures: &["x86", "x64", "ARM64"], systems: &["Windows", "Linux"] }
    }

    fn detect(&self, image: &Image) -> Detection {
        let mut evidence = Vec::new();
        evidence.extend(made_with(image));
        let names = image.symbols.iter().chain(&image.exports).map(|s| s.name.as_str());
        let named: Vec<&str> = names.clone().take(100_000).filter(|n| names::decode(n).is_some()).take(3).collect();
        if let [_, _, last] = named[..] {
            evidence.push(format!("has the names of Rust, such as {last}"));
        }
        evidence.extend(names.clone().find(|n| RUNTIME.contains(n)).map(|n| format!("has {n}, of its library")));
        Detection { score: [0, 90, 100, 100][evidence.len()], evidence }
    }

    fn prepare(&self, image: &mut Image) {
        // Numbers that the compiler gives to constants, not names.
        image.symbols.retain(|s| !s.name.starts_with("anon."));
        // Values without any content are at the address of something else.
        if image.format == Format::Elf {
            image.symbols.retain(|s| s.kind == SymbolKind::Function || s.size > 0);
        }
        let places = places::read(image);
        let mut constants = Constants::default();
        let all = code::read(image, &mut constants);
        let named: BTreeMap<u64, Option<String>> = functions(image).map(|s| (s.addr, names::decode(&s.name))).collect();
        let main = find_main(image, &all);
        let mut library = library::find(&all, &places, main.map(|m| m.1));
        // Crates that the author uses, by the places of their files.
        let used: BTreeSet<String> = places.values().filter_map(|p| if let Owner::Crate(c) = p.owner() { Some(c) } else { None }).collect();
        for (addr, full) in &named {
            match full {
                Some(full) if !names::is_included(full) => {
                    // The library has its own copies of some crates.
                    let copied = names::krate(full).filter(|c| places::INSIDE.contains(&c.as_str()));
                    match copied {
                        Some(c) if !used.contains(&c) => _ = library.insert(*addr),
                        Some(_) if library.contains(addr) => {}
                        _ => _ = library.remove(addr),
                    }
                }
                Some(_) => _ = library.insert(*addr),
                None => {}
            }
        }
        let mut told = image.told.clone();
        for f in &all {
            let place = source(f, &places);
            if let Some(p) = place.filter(|p| p.owner() != Owner::Library) {
                told.origins.insert(f.start, format!("{}, around line {}", p.short(), p.line));
            }
            if main.is_some_and(|m| m.0 == f.start) {
                library.insert(f.start);
            }
            if named.contains_key(&f.start) {
                continue;
            }
            let name = match (main, place) {
                (Some((_, main)), _) if main == f.start => "rust_main".to_string(),
                (_, Some(p)) => format!("{}_{:x}", p.module(), f.start),
                _ => continue,
            };
            image.symbols.push(Symbol { name, addr: f.start, size: f.end - f.start, kind: SymbolKind::Function });
        }
        for (addr, p) in &places {
            let name = format!("at_{}_{}", p.module(), p.line);
            image.symbols.push(Symbol { name, addr: *addr, size: 2 * u64::from(image.abi.word()) + 8, kind: SymbolKind::Object });
        }
        told.included.extend(library.into_iter().map(|a| (a, LIBRARY)));
        (told.written, told.lengths) = constants.texts(image);
        told.starts = constants.starts();
        told.types = tables::find(image, &constants.tables, &named);
        known::describe(image, &all, &named, &mut told.types);
        known::describe_forwards(image, &all, &constants.receivers(&told.lengths), &mut told.types);
        told.complete = !image.unwind.is_empty();
        if told.complete {
            image.unwind.extend(code::unlisted(image, &all));
            image.unwind.sort_unstable();
        }
        told.pairs = true;
        told.silent_library = true;
        image.told = told;
    }

    fn readable(&self, symbol: &str) -> Option<(String, String)> {
        names::readable(symbol)
    }

    fn never_returns(&self, name: &str) -> bool {
        CPack.never_returns(name)
    }

    fn prototype(&self, name: &str, image: &Image) -> Option<Prototype> {
        CPack.prototype(name, image)
    }

    fn role(&self, name: &str, image: &Image) -> Option<Prototype> {
        CPack.role(name, image)
    }

    fn rename_call(&self, name: &str, args: &[u64]) -> Option<&'static str> {
        CPack.rename_call(name, args)
    }

    fn unchecked(&self, name: &str) -> Option<(&'static str, &'static [usize])> {
        CPack.unchecked(name)
    }

    fn size_argument(&self, name: &str, pointer: usize) -> Option<usize> {
        CPack.size_argument(name, pointer)
    }

    fn extra_arguments(&self, name: &str, known: &[Option<u64>], image: &Image) -> Option<usize> {
        CPack.extra_arguments(name, known, image)
    }

    fn header(&self, name: &str) -> Option<&'static str> {
        CPack.header(name)
    }

    fn library_object(&self, name: &str) -> Option<(&'static str, CType)> {
        CPack.library_object(name)
    }

    fn library_type(&self, name: &str, image: &Image) -> Option<LibraryType> {
        CPack.library_type(name, image)
    }

    fn is_runtime(&self, name: &str) -> bool {
        CPack.is_runtime(name)
    }

    fn is_invisible(&self, name: &str) -> bool {
        // Only there for the linker.
        name.contains("no_alloc_shim_is_unstable") || CPack.is_invisible(name)
    }

    fn find_functions(&self, program: &Program) -> Vec<(u64, String)> {
        CPack.find_functions(program)
    }

    fn introduction(&self) -> &'static str {
        "This is C with the functions of Rust: it is made to be read, not to be\n\
         compiled. A text or a slice is an address and a length."
    }
}
