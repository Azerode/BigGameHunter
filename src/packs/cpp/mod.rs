//! C++. Its machine code is shown as C, so what concerns the libraries of C is
//! the same.

mod caught;
mod gnu;
mod itanium;
mod library;
mod microsoft;
mod names;
mod registered;
mod visual;

use super::c::CPack;
use super::{DeclaredTypes, Detection, LanguagePack, Manifest, Owner, Structure, CONTRACT};
use crate::classes::{Class, Slot, MOST_SLOTS, MOST_ZEROS};
use crate::packs::{Memory, TextObject};
use crate::ctype::{CType, Prototype};
use crate::exceptions::{Exceptions, Step};
use crate::image::{Abi, Format, Image};
use names::{decode, Decoded, Role};

pub struct CppPack;

/// The libraries of the language, by the start of their names.
const LIBRARIES: &[&str] = &["libstdc++", "libc++", "msvcp", "vcruntime140_1", "mfc", "libgcc_s_dw2", "libsupc++"];

/// Functions that only compiled C++ calls.
const RUNTIME: &[&str] = &["__gxx_personality_v0", "__cxa_throw", "__cxa_begin_catch", "__cxa_pure_virtual", "__CxxFrameHandler3", "__CxxFrameHandler4", "_CxxThrowException"];

impl LanguagePack for CppPack {
    fn manifest(&self) -> Manifest {
        Manifest { name: "C++", version: "1.0", contract: CONTRACT, architectures: &["x86", "x64", "ARM64"], systems: &["Windows", "Linux"] }
    }

    fn detect(&self, image: &Image) -> Detection {
        let mut evidence = Vec::new();
        let library = |l: &&String| LIBRARIES.iter().any(|n| l.to_lowercase().starts_with(n));
        evidence.extend(image.libraries.iter().find(library).map(|l| format!("uses the C++ library {l}")));
        let runtime = image.imports.values().find(|i| RUNTIME.contains(&i.name.as_str()));
        evidence.extend(runtime.map(|i| format!("calls {}, of the C++ runtime", i.name)));
        let symbols = image.symbols.iter().chain(&image.exports).map(|s| s.name.as_str()).chain(image.imports.values().map(|i| i.name.as_str()));
        // Tools of Microsoft put a few of these names in C programs too.
        let named: Vec<&str> = symbols.filter(|n| n.starts_with(['_', '?'])).take(100_000).filter(|n| decode(n).is_some()).take(3).collect();
        if let [_, _, last] = named[..] {
            evidence.push(format!("has the names of C++, such as {last}"));
        }
        let classes = gnu::has_classes(image) || visual::has_classes(image);
        evidence.extend(classes.then(|| "describes its classes".to_string()));
        Detection { score: [0, 85, 95, 100][evidence.len().min(3)], evidence }
    }

    fn prepare(&self, image: &mut Image) {
        // Small objects of two parts, such as a place in a map and whether it is
        // new. Windows gives them by their address, except on ARM64.
        image.told.pairs = image.format == Format::Elf || image.abi == Abi::WinArm64;
        image.told.rare_pairs = image.told.pairs;
        let (protected, apart) = registered::find(image);
        image.protected.extend(protected);
        image.unwind.extend(apart);
    }

    fn classes(&self, image: &Image) -> Vec<Class> {
        let mut out = gnu::classes(image);
        let first = out.len();
        out.extend(visual::classes(image));
        for b in out[first..].iter_mut().flat_map(|c| &mut c.bases) {
            b.class += first;
        }
        out
    }

    fn has_classes(&self) -> bool {
        true
    }

    fn readable(&self, symbol: &str) -> Option<(String, String)> {
        let d = decode(symbol).or_else(|| names::plain(symbol))?;
        let mut short = d.identifier();
        // A function of the program can have the name of one of C.
        if d.path.len() == 1 && (CPack.header(&short).is_some() || CPack.is_runtime(&short) || CPack.never_returns(&short) || short == "main") {
            short.push_str("_cpp");
        }
        Some((short, d.full))
    }

    fn method_name(&self, symbol: &str) -> Option<String> {
        let d = decode(symbol).filter(|d| d.path.len() > 1 && matches!(d.role, Role::Other | Role::Conversion))?;
        Some(crate::model::identifier(d.path.last()?))
    }

    fn is_abstract(&self, name: &str) -> bool {
        matches!(name, "__cxa_pure_virtual" | "_purecall" | "__purecall")
    }

    fn frees(&self, name: &str) -> bool {
        matches!(name, "free" | "_free_dbg") || ["_ZdlPv", "__ZdlPv", "??3@YAXP"].iter().any(|n| name.starts_with(n))
    }

    fn destroys_in_two(&self, image: &Image) -> bool {
        // MinGW also makes programs for Windows, with the format of GCC.
        image.format == Format::Elf || !visual::has_classes(image) && gnu::made(image)
    }

    fn declared_types(&self, symbol: &str) -> Option<DeclaredTypes> {
        let d = decode(symbol)?;
        let class = d.class();
        let params = d.params?;
        Some(DeclaredTypes { class, params })
    }

    fn owner(&self, symbol: &str) -> Option<Owner> {
        let d = decode(symbol).or_else(|| names::plain(symbol))?;
        Some(Owner { name: d.class()?, short: d.owner_identifier(), sure: d.is_method() })
    }

    fn class_asked(&self, name: &str) -> Option<usize> {
        match name {
            "__dynamic_cast" => Some(2),
            "__RTDynamicCast" | "___RTDynamicCast" => Some(3),
            _ => None,
        }
    }

    fn abstract_as_zero(&self, image: &Image) -> bool {
        // MinGW only links the function that tells the mistake when something
        // else needs it.
        image.format == Format::Pe && self.destroys_in_two(image)
    }

    fn prototype(&self, name: &str, image: &Image) -> Option<Prototype> {
        memory(name, image).or_else(|| library::prototype(name, image)).or_else(|| CPack.prototype(name, image))
    }

    fn exceptions(&self, image: &Image) -> Exceptions {
        caught::read(image)
    }

    fn caught(&self, what: &str, image: &Image) -> Option<CType> {
        library::caught(what, image)
    }

    fn thrown(&self, image: &Image, description: u64) -> Option<String> {
        caught::thrown(image, description)
    }

    fn method_of(&self, class: &str, position: u64, image: &Image) -> Option<String> {
        caught::method_of(class, position, image)
    }

    fn text_object(&self, image: &Image) -> Option<TextObject> {
        let word = u64::from(image.abi.word());
        let destructor = "_ZNSt7__cxx1112basic_stringIcSt11char_traitsIcESaIcEED1Ev";
        let compare = Some("_ZNKSt7__cxx1112basic_stringIcSt11char_traitsIcESaIcEE7compareERKS4_");
        let taker = "_ZNSt7__cxx1112basic_stringIcSt11char_traitsIcESaIcEE9_M_createERmm";
        // Several constructors have the same name in C.
        let maker = "std_string_from";
        let filler = "_ZNSt7__cxx1112basic_stringIcSt11char_traitsIcESaIcEE12_M_constructI";
        self.destroys_in_two(image).then_some(TextObject { text: 0, length: word, small: 2 * word, capacity: 2 * word, size: 2 * word + 16, record: "struct std_string", destructor, compare, taker, maker, filler })
    }

    fn adds(&self) -> Option<(&'static str, &'static str)> {
        Some(("std_vector_push_back", "std_vector_emplace_back"))
    }

    fn memory(&self, symbol: &str) -> Option<Memory> {
        // Those of arrays have another name.
        match self.readable(symbol)?.0.as_str() {
            "operator_new" => Some(Memory::Take),
            "operator_delete" => Some(Memory::Give),
            _ => None,
        }
    }

    fn made_by(&self, symbol: &str) -> Option<String> {
        let d = decode(symbol).filter(|d| d.role == Role::Constructor)?;
        d.identifier().strip_suffix("_constructor").map(str::to_string)
    }

    fn step(&self, name: &str) -> Option<Step> {
        Some(match name {
            "__cxa_begin_catch" | "__cxa_get_exception_ptr" => Step::Begin,
            "__cxa_end_catch" => Step::End,
            "__cxa_allocate_exception" => Step::Prepare,
            "__cxa_throw" | "_CxxThrowException" => Step::Throw,
            "__cxa_rethrow" => Step::Again,
            "_Unwind_Resume" | "__cxa_end_cleanup" => Step::Resume,
            _ => return None,
        })
    }

    fn structures(&self, symbol: &str, image: &Image) -> Vec<Structure> {
        library::structures(symbol, image)
    }

    fn library_variable(&self, symbol: &str, image: &Image) -> Option<CType> {
        library::variable(symbol, image)
    }

    fn library_types(&self, symbol: &str, image: &Image) -> (Option<CType>, Vec<Option<CType>>) {
        library::types_of(symbol, image)
    }

    fn in_registers(&self, name: &str, image: &Image) -> usize {
        library::in_registers(name, image)
    }

    fn removed(&self, name: &str, image: &Image) -> Option<u32> {
        library::removed(name, image)
    }

    fn result_place(&self, name: &str, image: &Image) -> Option<usize> {
        library::result_place(name, image)
    }

    fn never_returns(&self, name: &str) -> bool {
        /// Functions of the library that only throw, by the start of their name.
        const THROWING: &[&str] = &["_ZSt9terminatev", "_ZSt10unexpectedv", "?terminate@@", "?_Throw_"];
        let runtime = ["__cxa_throw", "__cxa_rethrow", "__cxa_pure_virtual", "__cxa_bad_cast", "__cxa_bad_typeid", "__cxa_throw_bad_array_new_length", "_Unwind_Resume", "_CxxThrowException", "__clang_call_terminate"];
        let throws = |n: &str| n.starts_with("_ZSt") && n.contains("__throw_") || n.starts_with("?_X") && n.contains("@std@@") || THROWING.iter().any(|t| n.starts_with(t));
        runtime.contains(&name) || throws(name) || CPack.never_returns(name)
    }
}

/// A class that is only known by its name.
fn named(name: &Decoded) -> Class {
    Class { name: name.full.clone(), short: name.identifier(), ..Class::default() }
}

/// Declaration of the functions that give memory to objects and take it back, and
/// of those behind `dynamic_cast`.
fn memory(name: &str, image: &Image) -> Option<Prototype> {
    if name.trim_start_matches('_') == "dynamic_cast" || name.trim_start_matches('_') == "RTDynamicCast" {
        let (object, number) = (CType::Void.pointer(), CType::Int(image.abi.word(), true));
        let params = match name.contains("RTD") {
            true => vec![object.clone(), CType::Int(4, true), object.clone(), object.clone(), CType::Int(4, true)],
            false => vec![object.clone(), object.clone(), object.clone(), number],
        };
        return Some(Prototype { name: name.to_string(), result: object, params, variadic: false });
    }
    let any = CType::Void.pointer();
    let (result, params) = match name {
        "__cxa_throw" => (CType::Void, vec![any.clone(), any.clone(), any]),
        "_CxxThrowException" => (CType::Void, vec![any.clone(), any]),
        "__cxa_allocate_exception" => (any, vec![CType::Int(image.abi.word(), false)]),
        "__cxa_free_exception" => (CType::Void, vec![any]),
        "__cxa_rethrow" => (CType::Void, Vec::new()),
        _ => (CType::Void, Vec::new()),
    };
    if name.contains("exception") || name.starts_with("__cxa_") && name.ends_with("throw") || name == "_CxxThrowException" {
        return CppPack.step(name).or_else(|| (name == "__cxa_free_exception").then_some(Step::End)).map(|_| Prototype { name: name.to_string(), result, params, variadic: false });
    }
    if !["_Zn", "_Zd", "__Zn", "__Zd", "??2@", "??3@", "??_U@", "??_V@"].iter().any(|start| name.starts_with(start)) {
        return None;
    }
    let d = decode(name).filter(|d| d.path.len() == 1)?;
    let word = image.abi.word();
    let types = d.params.as_ref()?.iter().map(|p| match p.as_str() {
        "void*" => CType::Void.pointer(),
        p if p.starts_with("unsigned") => CType::Int(word, false),
        // How to align the memory, and what to do without memory.
        p if p.starts_with("std::align_val_t") => CType::Int(word, false),
        _ => CType::Void.pointer(),
    });
    let result = if d.path[0].starts_with("operator_new") { CType::Void.pointer() } else { CType::Void };
    Some(Prototype { name: d.identifier(), result, params: types.collect(), variadic: false })
}

/// Text before a zero, in any kind of data.
fn text(image: &Image, addr: u64) -> Option<&str> {
    let bytes = image.bytes_at(addr);
    let end = bytes.iter().take(4096).position(|&b| b == 0)?;
    std::str::from_utf8(&bytes[..end]).ok()
}

/// Every aligned place of the data whose value is wanted.
fn places<'a>(image: &'a Image, wanted: &'a dyn Fn(u64) -> bool, size: usize) -> impl Iterator<Item = (u64, u64)> + 'a {
    let sections = image.sections.iter().filter(|s| !s.exec || s.name == ".text" && image.sections.len() < 3);
    sections.flat_map(move |s| {
        let values = s.data.chunks_exact(size).enumerate();
        values.filter_map(move |(i, b)| {
            let value = b.iter().rev().fold(0, |v, &b| v << 8 | u64::from(b));
            wanted(value).then_some((s.addr + (i * size) as u64, value))
        })
    })
}

/// A table that starts at an address, and stops where `ends` says so.
/// With `zeros`, abstract methods can be zeros.
fn slots(image: &Image, address: u64, zeros: bool, ends: &dyn Fn(u64) -> bool) -> Vec<Slot> {
    let word = u64::from(image.abi.word());
    let most = if zeros { MOST_ZEROS } else { 2 };
    let mut out = Vec::new();
    let mut empty = 0;
    for i in 0..MOST_SLOTS as u64 {
        let place = address + i * word;
        let slot = match image.imports.get(&place) {
            Some(i) if CppPack.is_abstract(&i.name) || i.name.contains("deleted_virtual") => Slot::Abstract,
            Some(i) if decode(&i.name).is_some_and(|d| !matches!(d.role, Role::Table | Role::Description)) => Slot::Import(i.name.clone()),
            Some(_) => break,
            None => match image.read_uint(place, word) {
                // Abstract classes have no function to destroy their objects.
                Some(0) if empty < most && !ends(place) => {
                    empty += 1;
                    continue;
                }
                Some(a) if image.is_code(a) && !ends(place) => Slot::Code(a),
                _ => break,
            },
        };
        // The functions to destroy the object are the first two.
        let nothing = if out.is_empty() && empty >= 2 || !zeros { empty.min(2) } else { 0 };
        out.extend(std::iter::repeat_n(Slot::Empty, nothing));
        out.extend(std::iter::repeat_n(Slot::Abstract, empty - nothing));
        empty = 0;
        out.push(slot);
    }
    out
}
