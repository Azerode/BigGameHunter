//! Go. Its machine code is shown as C, but its functions call each other in
//! their own way, and its programs keep a table of their functions.

mod blocks;
mod code;
mod library;
mod names;
mod stack;
mod table;
mod types;

use super::c::CPack;
use super::{Detection, LanguagePack, Manifest, Owner, Postpone, CONTRACT};
use crate::ctype::Prototype;
use crate::decompile::ir::VECTOR;
use crate::image::{Abi, Arch, Convention, Held, Image, Received, Symbol, SymbolKind};
use crate::model::Program;
use crate::symbols::{FunctionSymbols, Variable};
use code::{Code, Constants, Helper};
use std::collections::{BTreeMap, BTreeSet};
use table::{Entry, Table, Version};

pub struct GoPack;

/// The calling convention on x64. `r14` has the current goroutine, `rdx` leads to
/// the variables of a function around, and the last vector register is zero.
static X64: Convention = Convention {
    arm64: false,
    general: &[0, 3, 1, 7, 6, 8, 9, 10, 11],
    floats: 15,
    kept: &[4, 5, 14, VECTOR + 15, VECTOR + 47],
    zeros: &[VECTOR + 15, VECTOR + 47],
    thread: 14,
    outer: 2,
};

/// The same on ARM64, where `x4` is location 31 and the stack pointer 4.
static ARM64: Convention = Convention {
    arm64: true,
    general: &[0, 1, 2, 3, 31, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    floats: 16,
    kept: &[4, 18, 28, 29],
    zeros: &[],
    thread: 28,
    outer: 26,
};

/// What the functions of the runtime are called in the list of libraries.
const LIBRARY: &str = "Go standard library";

/// The version of Go that made the program, in a place that `go version` reads.
fn made_with(image: &Image) -> Option<String> {
    const MARK: &[u8] = b"\xff Go buildinf:";
    /// Set when the texts come just after the header.
    const INLINE: u8 = 2;
    const HEADER: usize = 32;
    let data = image.sections.iter().filter(|s| !s.exec).find_map(|s| {
        let at = s.data.chunks_exact(16).position(|b| b.starts_with(MARK))? * 16;
        s.data.get(at..)
    })?;
    if data.get(15)? & INLINE == 0 {
        return None;
    }
    let length = usize::from(*data.get(HEADER).filter(|n| **n < 0x80)?);
    let text = std::str::from_utf8(data.get(HEADER + 1..HEADER + 1 + length)?).ok()?;
    Some(text.to_string()).filter(|t| t.starts_with("go") || t.starts_with("devel"))
}

/// The way to call functions, by the version of the table. There is no table of
/// its own for 1.17, the first version that uses registers on x64: its functions
/// save them before their stack grows.
fn convention(image: &Image, version: Version) -> Option<&'static Convention> {
    match image.arch {
        Arch::X64 if version >= Version::V16 => Some(&X64),
        Arch::Arm64 if version >= Version::V18 => Some(&ARM64),
        _ => None,
    }
}

/// Functions that the compiler calls without a trace in the source.
fn helper(name: &str) -> Option<Helper> {
    let name = name.strip_suffix(".abi0").unwrap_or(name);
    if name.starts_with("runtime.morestack") {
        Some(Helper::Stack)
    } else if name.starts_with("runtime.gcWriteBarrier") || name.starts_with("runtime.wbZero") || name.starts_with("runtime.wbMove") {
        Some(Helper::Barrier)
    } else if name.starts_with("runtime.deferproc") {
        Some(Helper::Defer)
    } else {
        None
    }
}

/// The parameters of a function, from its description and from what it saves.
fn received(f: &Entry, shown: &code::Shown, c: Option<&Convention>, word: u8) -> Option<Vec<Received>> {
    let slot = |place: u8| Held::Stack((place / word).into());
    // Functions written in assembly receive everything on the stack.
    let on_stack = c.is_none() || f.name.ends_with(".abi0");
    if let Some(count) = names::assembly(&f.name).filter(|_| !on_stack) {
        return Some((0..count).map(|n| Received { place: Held::General(n), size: word }).collect());
    }
    let told = f.parameters.as_ref();
    if on_stack {
        return told.filter(|t| !t.is_empty()).map(|t| stack::slots(t, word));
    }
    if let Some(saved) = &shown.saved {
        let told = told.map_or(&[][..], |t| t);
        // Generic functions also receive a description of the types, which the
        // table leaves out.
        let first = saved.iter().filter(|s| told.iter().all(|t| u64::from(t.0) != *s.0)).map(|s| *s.1);
        // The parts that do not fit in the registers are on the stack.
        let others = told.iter().map(|t| saved.get(&t.0.into()).copied().unwrap_or(Received { place: slot(t.0), size: t.1 }));
        return Some(stack::joined(first.chain(others), word));
    }
    let told = told.filter(|t| !f.name.contains('[') && !shown.vectors && t.len() <= c.map_or(0, |c| c.general.len()))?;
    Some(told.iter().enumerate().map(|(n, p)| Received { place: Held::General(n), size: p.1 }).collect())
}

/// Parameters that are parts of the same value, by their place in `received`.
fn joined(f: &Entry, received: usize, in_registers: bool, word: u8) -> Vec<(usize, usize)> {
    let Some(told) = f.parameters.as_ref().filter(|t| t.len() <= received) else {
        // The first ones are at the start.
        let known = f.parameters.is_none() && in_registers && !f.name.contains('[');
        return if known { f.joined.clone() } else { Vec::new() };
    };
    // What the table leaves out comes first. Small parameters can share a slot.
    let before = if in_registers { received - told.len() } else { 0 };
    let parts = |j: &&(usize, usize)| told[..j.0 + j.1].iter().all(|p| p.1 == word);
    f.joined.iter().filter(parts).map(|j| (j.0 + before, j.1)).collect()
}

/// What the author wrote starts at a line of a file.
fn origin(f: &Entry) -> Option<String> {
    (!f.file.is_empty() && !is_made(f)).then(|| format!("{}, line {}", f.file, f.line))
}

/// Methods that the compiler makes, to reach others in another way.
fn is_made(f: &Entry) -> bool {
    f.file == "<autogenerated>"
}

impl LanguagePack for GoPack {
    fn manifest(&self) -> Manifest {
        Manifest { name: "Go", version: "1.0", contract: CONTRACT, architectures: &["x86", "x64", "ARM64"], systems: &["Windows", "Linux"] }
    }

    fn detect(&self, image: &Image) -> Detection {
        // Without its table, nothing tells the functions of the author from the others.
        if Table::read(image).is_none() {
            return Detection { score: 0, evidence: Vec::new() };
        }
        let mut evidence = vec!["has the function table of Go".to_string()];
        evidence.extend(made_with(image).map(|v| format!("was made with {v}")));
        Detection { score: 100, evidence }
    }

    fn prepare(&self, image: &mut Image) {
        let Some(mut table) = Table::read(image) else { return };
        let version = table.version;
        let minor = made_with(image).and_then(|v| v.strip_prefix("go1.")?.split(|c: char| !c.is_ascii_digit()).next()?.parse::<u32>().ok());
        table.counted = minor.is_some_and(|m| m < 22);
        let entries = table.entries(image);
        let helpers: BTreeMap<u64, Helper> = entries.iter().filter_map(|f| Some((f.start, helper(&f.name)?))).collect();
        let mut c = convention(image, version);
        let mut constants = Constants::default();
        let look = |c: Option<&Convention>, constants: &mut Constants| -> Vec<code::Shown> {
            let code = Code { image, general: c.map_or(&[], |c| c.general), floats: c.map_or(0, |c| c.floats) };
            entries.iter().map(|f| code.look(f, &helpers, constants)).collect()
        };
        let mut shown = look(c, &mut constants);
        if version == Version::V16 && shown.iter().all(|s| s.saved.as_ref().is_none_or(BTreeMap::is_empty)) {
            c = None;
            shown = look(c, &mut constants);
        }
        let code = Code { image, general: &[], floats: 0 };
        code.collect_data(&mut constants);
        let lengths = code.texts(&constants, table::constants(image));

        let word = image.abi.word();
        // Where the sources of Go were, empty when the paths were shortened.
        let root = entries.iter().find(|f| f.name == "runtime.main").and_then(|f| f.file.strip_suffix("runtime/proc.go"));
        let mut told = image.told.clone();
        if c.is_none() && image.arch != Arch::Arm64 {
            told.outer = Some(X64.outer);
        }
        for (f, s) in entries.iter().zip(&shown) {
            told.decided.extend(s.decided.iter().copied());
            told.received.extend(received(f, s, c, word).map(|p| (f.start, p)));
            // Those of ARM64 before Go 1.18 are not read.
            if c.is_none() && image.arch != Arch::Arm64 {
                let (params, results) = code.on_stack(f);
                told.received.insert(f.start, params);
                told.returned.insert(f.start, results);
                told.given.extend(code.given(f));
            }
            let parts = told.received.get(&f.start).map_or(0, Vec::len);
            told.joined.insert(f.start, joined(f, parts, c.is_some(), word));
            told.makers.extend(names::maker(&f.name).map(|m| (f.start, m)));
            told.postponed.extend(f.postponed.map(|p| (f.start, p)));
            if names::is_wrapper(&f.name) {
                told.wrappers.insert(f.start);
            }
            if names::is_silent(&f.name) {
                told.silent.insert(f.start);
            }
            told.origins.extend(origin(f).map(|o| (f.start, o)));
            let library = root.is_some_and(|r| f.file.strip_prefix(r).is_some_and(names::is_standard));
            if names::is_included(&f.name) || library || is_made(f) {
                told.included.insert(f.start, LIBRARY);
            }
        }
        told.blocks = code.blocks(&entries);
        told.internal = table::types(image).into_iter().collect();
        told.lengths = lengths;
        told.lengths.retain(|a, _| !told.internal.iter().any(|r| (r.0..r.1).contains(a)));
        told.clears = true;
        told.starts = constants.into_starts();
        told.complete = true;
        let described = table::reader(image).map(|r| r.read_all(&entries));
        let (mut types, symbols) = described.unwrap_or_default();
        types.text = Some(library::text());
        types.list = Some(library::slice());
        types.add_whole(word);
        let library = library::Library::read();
        for f in entries.iter().filter(|f| told.included.contains_key(&f.start)) {
            let received = told.received.get(&f.start).map_or(0, Vec::len);
            told.groups.extend(library.groups(&f.name, received).map(|g| (f.start, g)));
            // On the stack, the code shows where the results are.
            if let Some(results) = library.results(&f.name, received, word).filter(|_| c.is_some()) {
                let outputs = results.into_iter().map(|t| Variable { name: String::new(), t }).collect();
                types.functions.entry(f.start).or_insert_with(|| FunctionSymbols { name: f.name.clone(), outputs: Some(outputs), ..FunctionSymbols::default() });
            }
        }
        told.types = types;
        image.symbols.extend(symbols);
        image.told = told;
        if let Some(c) = c {
            image.abi = Abi::Own(c);
        }
        let known: BTreeSet<u64> = image.symbols.iter().filter(|s| s.kind == SymbolKind::Function).map(|s| s.addr).collect();
        for f in entries {
            image.unwind.push((f.start, f.end));
            if !known.contains(&f.start) {
                image.symbols.push(Symbol { name: f.name, addr: f.start, size: f.end - f.start, kind: SymbolKind::Function });
            }
        }
        // Names for the limits of the code and of some data: nothing is there.
        image.symbols.retain(|s| s.kind == SymbolKind::Function || s.size > 0);
        image.symbols.retain(|s| !matches!(s.name.as_str(), "runtime.text" | "runtime.etext"));
        image.unwind.sort_unstable();
        image.unwind.dedup_by_key(|u| u.0);
    }

    fn readable(&self, symbol: &str) -> Option<(String, String)> {
        names::readable(symbol)
    }

    fn owner(&self, symbol: &str) -> Option<Owner> {
        names::owner(symbol)
    }

    fn postpones(&self, symbol: &str) -> Option<Postpone> {
        match symbol {
            "runtime.newproc" => Some(Postpone::Start),
            "runtime.deferproc" => Some(Postpone::End),
            "runtime.deferprocStack" => Some(Postpone::Kept),
            "runtime.deferreturn" => Some(Postpone::Return),
            _ => None,
        }
    }

    fn never_returns(&self, name: &str) -> bool {
        /// Functions that stop the program or the goroutine.
        const STOPPING: &[&str] = &[
            "runtime.gopanic", "runtime.goexit", "runtime.Goexit", "runtime.throw", "runtime.fatal", "runtime.fatalthrow", "runtime.block",
            "runtime.goPanic", "runtime.panic", "os.Exit", "runtime.exit", "runtime.abort", "log.Fatal", "log.Panic",
        ];
        /// Those that start the same way and return.
        const OTHERS: &[&str] = &["runtime.panicwrap", "runtime.panicCheck"];
        STOPPING.iter().any(|s| name.starts_with(s)) && !OTHERS.iter().any(|o| name.starts_with(o)) || CPack.never_returns(name)
    }

    fn role(&self, _: &str, _: &Image) -> Option<Prototype> {
        // `main` receives nothing there.
        None
    }

    fn is_runtime(&self, _: &str) -> bool {
        false
    }

    fn is_invisible(&self, _: &str) -> bool {
        false
    }

    fn find_functions(&self, _: &Program) -> Vec<(u64, String)> {
        Vec::new()
    }

    fn introduction(&self) -> &'static str {
        "This is C with the functions of Go: it is made to be read, not to be\n\
         compiled. Functions with several results give the first one, and write\n\
         the others at the addresses that come last. A text is an address and a\n\
         length: `text(p, n)` makes one. A slice also has a capacity: `list(p, n)`\n\
         makes one that is full. `go f(x)` does not wait for the call, and\n\
         `defer f(x)` makes it when the function returns."
    }
}
