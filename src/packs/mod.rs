//! Language packs: everything that depends on the language a program was
//! written in. The core only uses the `LanguagePack` trait.

mod c;
mod cpp;
mod csharp;
mod go;
mod pascal;
mod rust;
mod vb6;

use crate::classes::Class;
use crate::ctype::{CType, Prototype};
use crate::decompile::Output;
use crate::dotnet::needs::Selection;
use crate::dotnet::signature::Type;
use crate::dotnet::Assembly;
use crate::exceptions::{Exceptions, Step};
use crate::image::Image;
use crate::model::Program;
use crate::objects::Meaning;
use crate::outline::Outline;
use crate::symbols::{LibraryType, NamedValues, Record};
use std::panic::{catch_unwind, AssertUnwindSafe};

/// Version of the `LanguagePack` contract.
pub const CONTRACT: &str = "1.0";

pub struct Manifest {
    pub name: &'static str,
    pub version: &'static str,
    pub contract: &'static str,
    pub architectures: &'static [&'static str],
    pub systems: &'static [&'static str],
}

pub struct Detection {
    /// Confidence from 0 to 100.
    pub score: u8,
    pub evidence: Vec<String>,
}

/// A type of a library, for programs that no symbols describe.
pub struct Structure {
    /// `struct` or `union`, then its name.
    pub name: String,
    pub record: Record,
    /// Name for the variables of this type, or nothing when they must not have
    /// it.
    pub short: &'static str,
}

/// What the symbol of a function says about its parameters.
#[derive(PartialEq)]
pub struct DeclaredTypes {
    /// The class or the namespace that it belongs to.
    pub class: Option<String>,
    /// As the author wrote them, without the object of a method.
    pub params: Vec<String>,
}

/// The class that a symbol puts a function in.
#[derive(Debug, Clone, PartialEq)]
pub struct Owner {
    /// As the author wrote it.
    pub name: String,
    /// What the names of its functions start with in C.
    pub short: String,
    /// Whether it can only be a class. Some languages write the name of a
    /// namespace in the same way.
    pub sure: bool,
}

/// A statement of the source that the program asks its runtime to do. The
/// numbers are positions of parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phrase {
    /// Starts a loop on the elements of a list. `address` when the element is not
    /// a variant: the parameter is then the place of its value.
    Each { item: usize, list: usize, address: bool },
    /// Starts a loop with a counter that can hold any type.
    Count { counter: usize, first: usize, last: usize, step: usize },
    /// Goes to the next turn of such loops, and says whether there is one.
    Next,
    /// Says what to do after an error. The program comes back there.
    Errors,
    /// Leaves the code that answers an error.
    Resume,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Memory {
    Take,
    Give,
}

/// How a library keeps a text whose memory it manages: the distance of each part
/// from the start of the object. Short texts are inside.
#[derive(Debug, Clone, Copy)]
pub struct TextObject {
    pub text: u64,
    pub length: u64,
    pub small: u64,
    pub capacity: u64,
    pub size: u64,
    /// The name of the structure.
    pub record: &'static str,
    /// The symbol of what gives its memory back.
    pub destructor: &'static str,
    /// That of what compares two texts.
    pub compare: Option<&'static str>,
    /// That of what takes memory for many characters, and the name to show for
    /// what makes a text from characters and their number.
    pub taker: &'static str,
    pub maker: &'static str,
    /// The start of the symbols of what does it from the first one and the end.
    pub filler: &'static str,
}

/// The end of the names of what works on lists. The start is that of the
/// structure, up to the first `_`.
#[derive(Debug, Clone, Copy)]
pub struct ListCalls {
    /// Makes an empty one.
    pub new: &'static str,
    /// Adds one element.
    pub push: &'static str,
    /// Makes room for one element that takes several values, and gives its
    /// address.
    pub add: &'static str,
    /// Adds several bytes: their address, then their number.
    pub append: &'static str,
    /// Gives its memory back.
    pub free: &'static str,
}

/// What a function of the runtime does with a call that the source writes with
/// `go` or `defer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Postpone {
    /// Starts it, and goes on. The first argument leads to its code.
    Start,
    /// Keeps it for the end of the function, in the same way.
    End,
    /// Keeps it too, with a description of it made by the caller: its code is
    /// behind the fourth word.
    Kept,
    /// Makes those that were kept.
    Return,
}

pub trait LanguagePack: Sync {
    fn manifest(&self) -> Manifest;

    /// Estimates whether the program uses this language.
    fn detect(&self, image: &Image) -> Detection;

    /// Whether programs of this language, such as this file, take their names from
    /// the type libraries of other files.
    fn uses_type_libraries(&self, _file: &[u8]) -> bool {
        false
    }

    /// Adds to the image what the tables of the language say: how functions call
    /// each other, their names, their texts. Comes before everything else.
    fn prepare(&self, _image: &mut Image) {}

    /// Declaration of a standard library function.
    fn prototype(&self, name: &str, image: &Image) -> Option<Prototype> {
        c::CPack.prototype(name, image)
    }

    /// The values that have a name, for a type of the declarations above.
    fn named_values(&self, list: &str) -> Option<&'static NamedValues> {
        c::constants::list(list)
    }

    /// The name of a number that a library function receives as an address.
    /// `parameter` counts from 0.
    fn named_address(&self, function: &str, parameter: usize, value: u64, image: &Image) -> Option<&'static str> {
        c::constants::address(function, parameter, value, image)
    }

    /// The name of a handle that the system has for every program.
    fn named_handle(&self, value: u64, image: &Image) -> Option<&'static str> {
        c::constants::handle(value, image)
    }

    /// Fixed declaration of a function the program itself must define, such as
    /// the one that starts it.
    fn role(&self, name: &str, image: &Image) -> Option<Prototype> {
        c::CPack.role(name, image)
    }

    /// Shorter way to write a library call with constant arguments.
    fn rename_call(&self, name: &str, args: &[u64]) -> Option<&'static str> {
        c::CPack.rename_call(name, args)
    }

    /// Plain version of a library function with extra checks: its name, and the
    /// positions of the arguments to leave out.
    fn unchecked(&self, name: &str) -> Option<(&'static str, &'static [usize])> {
        c::CPack.unchecked(name)
    }

    /// Argument that gives the size of the memory another argument points to.
    fn size_argument(&self, name: &str, pointer: usize) -> Option<usize> {
        c::CPack.size_argument(name, pointer)
    }

    /// Number of arguments a call passes in place of `...`, when the library
    /// decides it. `known` has the value of each declared argument that is constant.
    fn extra_arguments(&self, name: &str, known: &[Option<u64>], image: &Image) -> Option<usize> {
        c::CPack.extra_arguments(name, known, image)
    }

    /// Header that declares a standard library function.
    fn header(&self, name: &str) -> Option<&'static str> {
        c::CPack.header(name)
    }

    /// The same, with the functions of the system that the program is made for.
    fn system_header(&self, name: &str, image: &Image) -> Option<&'static str> {
        c::CPack.system_header(name, image)
    }

    /// Header and type of a variable defined by the standard library.
    fn library_object(&self, name: &str) -> Option<(&'static str, CType)> {
        c::CPack.library_object(name)
    }

    /// A structure that a library header declares, by its name in the symbols.
    fn library_type(&self, name: &str, image: &Image) -> Option<LibraryType> {
        c::CPack.library_type(name, image)
    }

    /// Functions added by the compiler or the runtime, hidden by default.
    fn is_runtime(&self, name: &str) -> bool {
        c::CPack.is_runtime(name)
    }

    /// Calls added by the compiler that change nothing the source can see.
    fn is_invisible(&self, name: &str) -> bool {
        c::CPack.is_invisible(name)
    }

    fn never_returns(&self, name: &str) -> bool {
        c::CPack.never_returns(name)
    }

    /// Finds functions by following the language's start-up code.
    fn find_functions(&self, program: &Program) -> Vec<(u64, String)> {
        c::CPack.find_functions(program)
    }

    /// Name for the reader of a library function whose own name is not clear.
    fn shown(&self, _name: &str) -> Option<&'static str> {
        None
    }

    /// The real name of a library function imported in another way.
    fn import_name(&self, _name: &str) -> Option<&'static str> {
        None
    }

    /// Parameters of a library function that come in registers on x86, first
    /// `ecx` and then `edx`.
    fn in_registers(&self, _name: &str, _image: &Image) -> usize {
        0
    }

    /// Bytes that a library function takes off the stack itself on x86, when
    /// its name tells.
    fn removed(&self, _name: &str, _image: &Image) -> Option<u32> {
        None
    }

    /// The parameter that has the address of the result of a library function,
    /// for processors that keep a register apart for it.
    fn result_place(&self, _name: &str, _image: &Image) -> Option<usize> {
        None
    }

    /// Structures of a library that a symbol mentions.
    fn structures(&self, _symbol: &str, _image: &Image) -> Vec<Structure> {
        Vec::new()
    }

    /// The structure that a program really has where a library says another one,
    /// when its first field tells: a `struct sockaddr` of the kind `AF_INET` is a
    /// `struct sockaddr_in`.
    fn told_by_first(&self, _structure: &str, _value: u64, _image: &Image) -> Option<&'static str> {
        None
    }

    /// The type of a variable of a library, by its symbol.
    fn library_variable(&self, _symbol: &str, _image: &Image) -> Option<CType> {
        None
    }

    /// Types of the object and of the parameters of a function of the program,
    /// by its symbol, when they lead to objects of a library.
    fn library_types(&self, _symbol: &str, _image: &Image) -> (Option<CType>, Vec<Option<CType>>) {
        Default::default()
    }

    /// What a function of the runtime does for the source, when it is not
    /// simply a call.
    fn meaning(&self, _name: &str) -> Option<Meaning> {
        None
    }

    /// Functions that receive a number at the top of the floating point stack.
    fn takes_float(&self, _name: &str) -> bool {
        false
    }

    /// Calls that reserve on the stack the number of bytes in the register of
    /// the result.
    fn reserves_stack(&self, name: &str) -> bool {
        name == "__chkstk"
    }

    /// Calls that send errors to another place of the function: the address of
    /// their table, and the number that chooses the place, give it.
    fn error_handler(&self, _image: &Image, _name: &str, _table: u64, _number: u64) -> Option<u64> {
        None
    }

    /// Function of a system library that some code of the program finds when it
    /// runs, and then calls.
    fn found_later(&self, _image: &Image, _addr: u64) -> Option<String> {
        None
    }

    /// Whether functions can leave through an address that they put on the
    /// stack, just after the `ret` that takes it.
    fn leaves_through_stack(&self) -> bool {
        false
    }

    /// What to say at the start of the source, in lines of text.
    fn introduction(&self) -> &'static str {
        ""
    }

    /// A constant text that the usual rules do not find.
    fn text_at(&self, _image: &Image, _addr: u64) -> Option<String> {
        None
    }

    /// What the program says about its classes.
    fn classes(&self, _image: &Image) -> Vec<Class> {
        Vec::new()
    }

    /// Names of the words that come before the methods in the tables of classes,
    /// when objects have the address of the first one.
    fn table_words(&self) -> &'static [&'static str] {
        &[]
    }

    /// Names of the first methods, when all the classes have the same ones.
    fn first_methods(&self) -> &'static [&'static str] {
        &[]
    }

    /// Whether the code can have classes that the program does not describe.
    fn has_classes(&self) -> bool {
        false
    }

    /// A name for C, and the name as the author wrote it, for a symbol that
    /// compilers encode.
    fn readable(&self, _symbol: &str) -> Option<(String, String)> {
        None
    }

    /// Name of a method without its class, from its symbol.
    fn method_name(&self, _symbol: &str) -> Option<String> {
        None
    }

    /// What the tables of classes have in place of a method without code.
    fn is_abstract(&self, _name: &str) -> bool {
        false
    }

    /// Whether a function gives back the memory of its first argument.
    fn frees(&self, _name: &str) -> bool {
        false
    }

    /// Whether tables have two functions to destroy an object: the first one
    /// keeps its memory, and the next one gives it back. Otherwise they have one,
    /// and its caller tells whether to give the memory back.
    fn destroys_in_two(&self, _image: &Image) -> bool {
        false
    }

    /// The class of a method and the types of its parameters, from its symbol.
    fn declared_types(&self, _symbol: &str) -> Option<DeclaredTypes> {
        None
    }

    /// The class, or the type with methods, that a function is part of, by its
    /// symbol.
    fn owner(&self, _symbol: &str) -> Option<Owner> {
        None
    }

    /// For a function that gives an object of the class that it is asked for:
    /// which argument has the description of this class.
    fn class_asked(&self, _name: &str) -> Option<usize> {
        None
    }

    /// Whether abstract methods are zeros in the tables.
    fn abstract_as_zero(&self, _image: &Image) -> bool {
        false
    }

    /// Where the program goes when something is thrown, by address.
    fn exceptions(&self, _image: &Image) -> Exceptions {
        Exceptions::default()
    }

    /// What a function of the runtime does about exceptions.
    fn step(&self, _name: &str) -> Option<Step> {
        None
    }

    /// The type of what a `catch` receives: the address of an object, or an
    /// address that was thrown.
    fn caught(&self, _what: &str, _image: &Image) -> Option<CType> {
        None
    }

    /// The type that a description given to the function that throws is for.
    fn thrown(&self, _image: &Image, _description: u64) -> Option<String> {
        None
    }

    /// The method at a position in the table of a class of the library.
    fn method_of(&self, _class: &str, _position: u64, _image: &Image) -> Option<String> {
        None
    }

    /// The statement behind a function of the runtime.
    fn phrase(&self, _name: &str) -> Option<Phrase> {
        None
    }

    /// The words of the source for a phrase about errors, by its first parameter.
    fn errors(&self, _phrase: Phrase, _value: i32) -> Option<&'static str> {
        None
    }

    /// The texts of the library, when compilers copy its code into programs.
    fn text_object(&self, _image: &Image) -> Option<TextObject> {
        None
    }

    /// What adds one value at the end of a list that grows, and what makes it there
    /// from several others, when compilers copy this code into programs.
    fn adds(&self) -> Option<(&'static str, &'static str)> {
        None
    }

    /// What to call the work on the lists of the library, which compilers copy
    /// into programs, when `Types::short` names their structures.
    fn list_calls(&self) -> Option<ListCalls> {
        None
    }

    /// Whether a function takes or gives back the memory of one object, for
    /// languages where a word of the source does it.
    fn memory(&self, _symbol: &str) -> Option<Memory> {
        None
    }

    /// Whether a function starts a call, or keeps it for later.
    fn postpones(&self, _symbol: &str) -> Option<Postpone> {
        None
    }

    /// The class that a constructor makes, by its symbol: a name for C.
    fn made_by(&self, _symbol: &str) -> Option<String> {
        None
    }

    /// What the program says about its own source, when the language keeps it.
    fn outline(&self, _image: &Image) -> Option<Outline> {
        None
    }
}

/// A pack for the programs that keep the intermediate code of .NET. It writes
/// the source itself, since this code already has the types and the names.
pub trait ManagedPack: Sync {
    fn manifest(&self) -> Manifest;

    /// Estimates whether the source of the program was in this language.
    fn detect(&self, assembly: &Assembly) -> Detection;

    /// Writes the program, or only a part of it.
    fn write(&self, assembly: &Assembly, only: Option<&Selection>) -> Output;

    /// The names of the value of an enumeration of a library.
    fn constant(&self, assembly: &Assembly, ty: &Type, value: i64) -> Option<String>;
}

static MANAGED: &[&dyn ManagedPack] = &[&csharp::CSharpPack];

/// The language in which .NET programs are written, and the file with their source.
pub const MANAGED_SOURCE: (&str, &str) = (csharp::NAME, csharp::FILE);

/// The pack for a .NET program, with the best detection score.
pub fn managed(assembly: &Assembly) -> (&'static dyn ManagedPack, Detection) {
    let found = MANAGED.iter().map(|p| (*p, p.detect(assembly)));
    found.max_by_key(|f| f.1.score).expect("at least one pack is compiled in")
}

/// What is known about every pack.
pub fn manifests() -> Vec<Manifest> {
    PACKS.iter().map(|p| p.manifest()).chain(MANAGED.iter().map(|p| p.manifest())).collect()
}

static PACKS: &[&dyn LanguagePack] = &[&c::CPack, &vb6::Vb6Pack, &rust::RustPack, &cpp::CppPack, &go::GoPack, &pascal::PascalPack];

/// The pack for a program when no other one can read it.
static PLAIN: &dyn LanguagePack = &c::CPack;

pub fn all() -> &'static [&'static dyn LanguagePack] {
    PACKS
}

/// Whether the files next to a program can give it names.
pub fn uses_type_libraries(file: &[u8]) -> bool {
    PACKS.iter().any(|p| p.uses_type_libraries(file))
}

/// The pack with the best detection score. One that crashes does not count.
pub fn select(image: &Image) -> (&'static dyn LanguagePack, Detection) {
    if let Some(name) = image.told.abandoned {
        let evidence = vec![format!("the {name} pack cannot read this program")];
        return (PLAIN, Detection { score: 0, evidence });
    }
    let mut best: Option<(&'static dyn LanguagePack, Detection)> = None;
    for &pack in PACKS {
        let Ok(found) = catch_unwind(AssertUnwindSafe(|| pack.detect(image))) else { continue };
        if best.as_ref().is_none_or(|(_, d)| found.score > d.score) {
            best = Some((pack, found));
        }
    }
    best.expect("at least one pack is compiled in")
}

/// Works on a program with the pack of its language, or as plain C when this
/// crashes: then it also returns the name of the pack.
pub fn or_plain<T>(image: Image, work: impl Fn(Image) -> T) -> (T, Option<&'static str>) {
    let name = select(&image).0.manifest().name;
    if name == PLAIN.manifest().name {
        return (work(image), None);
    }
    let mut spare = image.clone();
    if let Ok(done) = catch_unwind(AssertUnwindSafe(|| work(image))) {
        return (done, None);
    }
    spare.told.abandoned = Some(name);
    (work(spare), Some(name))
}

/// The .NET methods whose source has a part that the compiler took out and that
/// could not be put back, and why.
pub fn refused(a: &crate::dotnet::Assembly) -> Vec<(usize, &'static str)> {
    csharp::refused(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program that only has a text, which ties it to a language.
    fn image() -> Image {
        const TEXT: &[u8] = b"FPC 3.2.2 ";
        /// Sizes of the header, and of the only entry that says what to load.
        const HEADER: (u16, u16) = (64, 56);
        let mut file = b"\x7fELF\x02\x01\x01".to_vec();
        file.resize(16, 0);
        let halves = |file: &mut Vec<u8>, all: &[u16]| all.iter().for_each(|v| file.extend(v.to_le_bytes()));
        let words = |file: &mut Vec<u8>, all: &[u64]| all.iter().for_each(|v| file.extend(v.to_le_bytes()));
        // A program, for x64, version 1. Then its entry point, and where to read.
        halves(&mut file, &[2, 62, 1, 0]);
        words(&mut file, &[0, HEADER.0.into(), 0]);
        halves(&mut file, &[0, 0, HEADER.0, HEADER.1, 1, 0, 0, 0]);
        // To load, for reading only: its place, its addresses, its sizes.
        halves(&mut file, &[1, 0, 4, 0]);
        let (place, size) = (u64::from(HEADER.0 + HEADER.1), TEXT.len() as u64);
        words(&mut file, &[place, 0x40_0000, 0x40_0000, size, size, 1]);
        file.extend(TEXT);
        Image::load(&file).unwrap()
    }

    #[test]
    fn a_pack_that_crashes_leaves_the_program_as_plain_c() {
        assert_eq!(select(&image()).0.manifest().name, "Free Pascal");
        let work = |image: Image| {
            let name = select(&image).0.manifest().name;
            assert_eq!(name, PLAIN.manifest().name, "this pack crashes");
            name
        };
        assert_eq!(or_plain(image(), work), ("C", Some("Free Pascal")));
        assert_eq!(or_plain(image(), |i| select(&i).0.manifest().name), ("Free Pascal", None));
    }
}
