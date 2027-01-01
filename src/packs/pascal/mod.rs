//! Free Pascal, shown as C. This pack is the example of `docs/packs.md`: it is
//! small, and it only says what the program surely has.

mod names;
mod tables;

use super::c::CPack;
use super::{DeclaredTypes, Detection, LanguagePack, Manifest, Owner, CONTRACT};
use crate::classes::Class;
use crate::image::{Abi, Image, Section, SymbolKind};
use crate::machine::Operand;
use crate::model::Program;

pub struct PascalPack;

/// What the functions of the library are called in the list of libraries.
const LIBRARY: &str = "Free Pascal library";

/// Functions of the runtime, which the compiler calls by these names.
const RUNTIME: [&str; 2] = ["fpc_", "FPC_"];

/// Calls that end the program, or go to the nearest `except`.
const STOPPING: &[&str] = &["fpc_do_exit", "fpc_handleerror", "fpc_raiseexception", "fpc_reraise", "fpc_rangeerror", "fpc_overflow", "fpc_divbyzero"];

/// Before the names of the tables that describe classes and types.
const TABLES: [&str; 3] = ["VMT_$", "RTTI_$", "INIT_$"];

/// Position of the start of the program in the table that the entry point gives
/// to the library, in addresses.
const MAIN: u64 = 5;

/// The function with the source of the program, when no symbol tells it.
fn find_main(program: &Program) -> Option<u64> {
    let image = &program.image;
    let start = program.functions.get(&image.entry?)?;
    let table = start.instructions().find(|i| i.name == "lea").and_then(|i| match i.operands[..] {
        [_, Operand::Mem(m)] if m.rip => Some(m.disp as u64),
        _ => None,
    })?;
    let word = u64::from(image.abi.word());
    image.read_uint(table.checked_add(MAIN * word)?, word).filter(|a| image.is_code(*a))
}

/// The compiler leaves its version in every program: `FPC 3.2.2 [...]`.
fn made_with(image: &Image) -> Option<String> {
    const START: &[u8] = b"FPC ";
    /// Bytes of the longest version.
    const MOST: usize = 24;
    let found = |s: &Section| {
        let mut places = s.data.windows(START.len() + 1).enumerate();
        let (at, _) = places.find(|(_, w)| w.starts_with(START) && w[START.len()].is_ascii_digit())?;
        let version = s.data[at + START.len()..].iter().take(MOST).take_while(|b| b.is_ascii_graphic());
        Some(version.map(|b| char::from(*b)).collect::<String>())
    };
    image.sections.iter().filter(|s| !s.exec).find_map(found)
}

/// The constant texts of a section, by address. They are aligned like numbers.
/// The usual ones (`ansistring`) come after how many places use them, -1 for a
/// constant, and their length. The short ones have their length in their first
/// byte. Both also end with a zero.
fn texts(s: &Section, word: usize) -> (Vec<(u64, u64)>, Vec<(u64, String)>) {
    let (mut long, mut short) = (Vec::new(), Vec::new());
    let number = |at: usize| s.data[at..at + word].iter().rev().fold(0u64, |v, b| v << 8 | u64::from(*b));
    let read = |at: usize, length: usize| {
        let bytes = s.data.get(at..at.checked_add(length)?)?;
        let ended = s.data.get(at + length) == Some(&0);
        let text = std::str::from_utf8(bytes).ok().filter(|t| ended && !t.is_empty())?;
        (!text.contains(|c: char| c.is_control() && !matches!(c, '\t' | '\r' | '\n'))).then_some(text)
    };
    for at in (0..s.data.len()).step_by(word) {
        let address = s.addr + at as u64;
        let constant = at >= 2 * word && number(at - 2 * word) == u64::MAX >> (64 - 8 * word);
        if let Some(text) = Some(at).filter(|_| constant).and_then(|at| read(at, number(at - word) as usize)) {
            long.push((address, text.len() as u64));
        } else if let Some(text) = read(at + 1, s.data[at].into()) {
            short.push((address, text.to_string()));
        }
    }
    (long, short)
}

impl LanguagePack for PascalPack {
    fn manifest(&self) -> Manifest {
        Manifest { name: "Free Pascal", version: "1.0", contract: CONTRACT, architectures: &["x64"], systems: &["Linux"] }
    }

    fn detect(&self, image: &Image) -> Detection {
        let version = made_with(image).map(|v| format!("made with Free Pascal {v}"));
        let named = image.symbols.iter().find(|s| names::read(&s.name).is_some_and(|n| n.is_library()));
        let named = named.map(|s| format!("has the names of its library, such as {}", s.name));
        let evidence: Vec<String> = version.into_iter().chain(named).collect();
        Detection { score: [0, 95, 100][evidence.len()], evidence }
    }

    fn prepare(&self, image: &mut Image) {
        // Numbers that the compiler gives to constants, not names.
        image.symbols.retain(|s| !s.name.contains("$_Ld") && !s.name.starts_with(".L"));
        let classes = tables::find(image);
        let known = classes.iter().filter(|c| c.name.bytes().all(|b| b.is_ascii_alphanumeric())).map(|c| (c.name.to_uppercase(), c.name.clone())).collect();
        for s in &mut image.symbols {
            if let Some(name) = names::with_classes(&s.name, &known) {
                s.name = name;
            }
        }
        let is_class = |name: &str| classes.iter().any(|c| names::plain(&c.name) == name);
        for s in image.symbols.iter().filter(|s| s.kind == SymbolKind::Function && image.abi == Abi::SysV) {
            image.told.named.extend(names::read(&s.name).map(|n| (s.addr, n.registers(&is_class))).filter(|n| !n.1.is_empty()));
        }
        // Without symbols, the tables still tell where some of the library is.
        for c in classes.iter().filter(|c| c.unit.as_deref().is_some_and(names::is_library)) {
            image.told.included.extend(c.methods.iter().map(|m| (*m, LIBRARY)));
        }
        for s in image.symbols.iter().filter(|s| s.kind == SymbolKind::Function) {
            let library = names::read(&s.name).map_or_else(|| self.is_runtime(&s.name), |n| n.is_library());
            if library {
                image.told.included.insert(s.addr, LIBRARY);
            }
        }
        // The names of its functions do not have the types of the results.
        image.told.silent_library = true;
        let tables = image.symbols.iter().filter(|s| s.kind == SymbolKind::Object && TABLES.iter().any(|t| s.name.starts_with(t)));
        image.told.internal = tables.map(|s| (s.addr, s.addr.saturating_add(s.size))).collect();
        let word = usize::from(image.abi.word());
        image.told.internal.extend(classes.iter().map(|c| (c.address, c.address.saturating_add(((tables::WORDS.len() + c.methods.len() + 1) * word) as u64))));
        for s in image.sections.iter().filter(|s| !s.exec && !s.write) {
            let (long, short) = texts(s, word);
            image.told.lengths.extend(long);
            image.told.written.extend(short);
        }
    }

    fn find_functions(&self, program: &Program) -> Vec<(u64, String)> {
        let main = find_main(program).map(|a| (a, "main".to_string()));
        main.into_iter().chain(CPack.find_functions(program)).collect()
    }

    fn readable(&self, symbol: &str) -> Option<(String, String)> {
        names::read(symbol).map(|n| (n.short(), n.full()))
    }

    fn classes(&self, image: &Image) -> Vec<Class> {
        tables::classes(image, &names::is_library)
    }

    fn has_classes(&self) -> bool {
        true
    }

    fn table_words(&self) -> &'static [&'static str] {
        &tables::WORDS
    }

    fn method_name(&self, symbol: &str) -> Option<String> {
        names::read(symbol).filter(|n| n.owner().is_some()).map(|n| n.own())
    }

    fn declared_types(&self, symbol: &str) -> Option<DeclaredTypes> {
        let name = names::read(symbol)?;
        Some(DeclaredTypes { class: name.owner().map(|o| o.name), params: name.received() })
    }

    fn first_methods(&self) -> &'static [&'static str] {
        &tables::METHODS
    }

    fn is_abstract(&self, name: &str) -> bool {
        name.to_lowercase().starts_with("fpc_abstracterror")
    }

    fn owner(&self, symbol: &str) -> Option<Owner> {
        names::read(symbol)?.owner()
    }

    fn is_runtime(&self, name: &str) -> bool {
        RUNTIME.iter().any(|r| name.starts_with(r)) || CPack.is_runtime(name)
    }

    fn is_invisible(&self, name: &str) -> bool {
        // After each `write`, unless the author looks for errors.
        matches!(name, "FPC_IOCHECK" | "FPC_STACKCHECK") || CPack.is_invisible(name)
    }

    fn never_returns(&self, name: &str) -> bool {
        STOPPING.contains(&name.to_lowercase().as_str()) || CPack.never_returns(name)
    }

    fn introduction(&self) -> &'static str {
        "This is C with the functions of Free Pascal: it is made to be read, not to\n\
         be compiled. Most names are in small letters, since the program only has capitals."
    }
}
