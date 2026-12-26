//! Language packs: everything that depends on the language a program was
//! written in. The core only uses the `LanguagePack` trait.

mod c;
mod csharp;
mod vb6;

use crate::ctype::{CType, Prototype};
use crate::decompile::Output;
use crate::dotnet::needs::Selection;
use crate::dotnet::Assembly;
use crate::image::Image;
use crate::model::Program;
use crate::outline::Outline;
use crate::symbols::LibraryType;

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

pub trait LanguagePack: Sync {
    fn manifest(&self) -> Manifest;

    /// Estimates whether the program uses this language.
    fn detect(&self, image: &Image) -> Detection;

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

static PACKS: &[&dyn LanguagePack] = &[&c::CPack, &vb6::Vb6Pack];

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
