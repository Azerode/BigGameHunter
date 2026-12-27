//! Language packs: everything that depends on the language a program was
//! written in. The core only uses the `LanguagePack` trait.

mod c;
mod cpp;
mod csharp;
mod go;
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
use crate::symbols::{LibraryType, Record};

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

pub trait LanguagePack: Sync {
    fn manifest(&self) -> Manifest;

    /// Estimates whether the program uses this language.
    fn detect(&self, image: &Image) -> Detection;

    /// Adds to the image what the tables of the language say: how functions call
    /// each other, their names, their texts. Comes before everything else.
    fn prepare(&self, _image: &mut Image) {}

    /// Declaration of a standard library function.
    fn prototype(&self, name: &str, image: &Image) -> Option<Prototype>;

    /// Fixed declaration of a function the program itself must define, such as
    /// the one that starts it.
    fn role(&self, name: &str, image: &Image) -> Option<Prototype>;

    /// Shorter way to write a library call with constant arguments.
    fn rename_call(&self, name: &str, args: &[u64]) -> Option<&'static str>;

    /// Plain version of a library function with extra checks: its name, and the
    /// positions of the arguments to leave out.
    fn unchecked(&self, name: &str) -> Option<(&'static str, &'static [usize])>;

    /// Argument that gives the size of the memory another argument points to.
    fn size_argument(&self, name: &str, pointer: usize) -> Option<usize>;

    /// Number of arguments a call passes in place of `...`, when the library
    /// decides it. `known` has the value of each declared argument that is constant.
    fn extra_arguments(&self, name: &str, known: &[Option<u64>], image: &Image) -> Option<usize>;

    /// Header that declares a standard library function.
    fn header(&self, name: &str) -> Option<&'static str>;

    /// Header and type of a variable defined by the standard library.
    fn library_object(&self, name: &str) -> Option<(&'static str, CType)>;

    /// A structure that a library header declares, by its name in the symbols.
    fn library_type(&self, name: &str, image: &Image) -> Option<LibraryType>;

    /// Functions added by the compiler or the runtime, hidden by default.
    fn is_runtime(&self, name: &str) -> bool;

    /// Calls added by the compiler that change nothing the source can see.
    fn is_invisible(&self, name: &str) -> bool;

    fn never_returns(&self, name: &str) -> bool;

    /// Finds functions by following the language's start-up code.
    fn find_functions(&self, program: &Program) -> Vec<(u64, String)>;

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

static PACKS: &[&dyn LanguagePack] = &[&c::CPack, &vb6::Vb6Pack, &rust::RustPack, &cpp::CppPack, &go::GoPack];

pub fn all() -> &'static [&'static dyn LanguagePack] {
    PACKS
}

/// The pack with the best detection score.
pub fn select(image: &Image) -> (&'static dyn LanguagePack, Detection) {
    let mut best: Option<(&'static dyn LanguagePack, Detection)> = None;
    for &pack in PACKS {
        let found = pack.detect(image);
        if best.as_ref().is_none_or(|(_, d)| found.score > d.score) {
            best = Some((pack, found));
        }
    }
    best.expect("at least one pack is compiled in")
}

/// The .NET methods whose source has a part that the compiler took out and that
/// could not be put back, and why.
pub fn refused(a: &crate::dotnet::Assembly) -> Vec<(usize, &'static str)> {
    csharp::refused(a)
}
