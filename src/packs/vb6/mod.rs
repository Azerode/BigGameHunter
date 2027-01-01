//! Visual Basic 6. Its machine code is shown as C, so what concerns libraries
//! is the same as for C.

mod events;
mod form;
mod libraries;
mod members;
mod project;
mod reader;
mod runtime;

use super::c::CPack;
use super::{Detection, LanguagePack, Manifest, Phrase, CONTRACT};
use crate::ctype::Prototype;
use crate::image::Image;
use crate::model::Program;
use crate::objects::Meaning;
use crate::outline::Outline;

/// The few instructions that give the project to the runtime.
const START: &str = "start_project";

pub struct Vb6Pack;

impl LanguagePack for Vb6Pack {
    fn manifest(&self) -> Manifest {
        Manifest { name: "Visual Basic 6", version: "1.0", contract: CONTRACT, architectures: &["x86"], systems: &["Windows"] }
    }

    fn detect(&self, image: &Image) -> Detection {
        if project::header(image).is_none() {
            return Detection { score: 0, evidence: Vec::new() };
        }
        let runtime = image.libraries.iter().find(|l| l.to_lowercase().starts_with("msvbvm"));
        let mut evidence = vec!["has the tables of a Visual Basic project".to_string()];
        evidence.extend(runtime.map(|l| format!("uses the Visual Basic library {l}")));
        Detection { score: if runtime.is_some() { 100 } else { 70 }, evidence }
    }

    fn uses_type_libraries(&self, file: &[u8]) -> bool {
        file.starts_with(b"MZ") && file.windows(project::MAGIC.len()).any(|w| w == project::MAGIC)
    }

    fn outline(&self, image: &Image) -> Option<Outline> {
        project::read(image)
    }

    fn shown(&self, name: &str) -> Option<&'static str> {
        runtime::function(name).map(|f| f.shown)
    }

    fn import_name(&self, name: &str) -> Option<&'static str> {
        runtime::numbered(name)
    }

    fn in_registers(&self, name: &str, _image: &Image) -> usize {
        runtime::function(name).map_or(0, |f| f.in_registers)
    }

    fn meaning(&self, name: &str) -> Option<Meaning> {
        runtime::function(name)?.meaning
    }

    fn phrase(&self, name: &str) -> Option<Phrase> {
        runtime::function(name)?.phrase
    }

    fn errors(&self, phrase: Phrase, value: i32) -> Option<&'static str> {
        match (phrase, value) {
            (Phrase::Errors, -1) => Some("On Error Resume Next"),
            (Phrase::Errors, 0) => Some("On Error GoTo 0"),
            (Phrase::Resume, -1) => Some("Resume Next"),
            (Phrase::Resume, 0) => Some("Resume"),
            _ => None,
        }
    }

    fn takes_float(&self, name: &str) -> bool {
        runtime::function(name).is_some_and(|f| f.takes_float)
    }

    fn reserves_stack(&self, name: &str) -> bool {
        name == "__vbaChkstk"
    }

    fn error_handler(&self, image: &Image, name: &str, table: u64, number: u64) -> Option<u64> {
        /// Set when the table gives the places that receive errors.
        const HANDLERS: u64 = 0x10;
        let read = |at: u64| image.read_uint(at, 4);
        if name != "__vbaOnError" || !(1..=0xffff).contains(&number) || read(table)? & HANDLERS == 0 {
            return None;
        }
        let places = read(table + 0x10)?;
        read(places + 4).filter(|count| number <= *count)?;
        read(places + 4 + 4 * number).filter(|a| image.is_code(*a))
    }

    fn found_later(&self, image: &Image, addr: u64) -> Option<String> {
        project::declared(image, addr)
    }

    fn leaves_through_stack(&self) -> bool {
        true
    }

    fn introduction(&self) -> &'static str {
        "This is C with the objects of Visual Basic: it is made to be read, not to be\n\
         compiled. Me->Text1->Text is a property, read or changed as in the source.\n\
         `On Error GoTo` is a `try`, and the code of its label is in the `catch`. This\n\
         code also answers the errors of what comes after the `try`. Where the two parts\n\
         are mixed, `if (OnError(1))` has the code of the label."
    }

    fn text_at(&self, image: &Image, addr: u64) -> Option<String> {
        runtime::text_at(image, addr)
    }

    fn prototype(&self, name: &str, image: &Image) -> Option<Prototype> {
        runtime::function(name).map(|f| f.prototype.clone()).or_else(|| CPack.prototype(name, image))
    }

    fn role(&self, _: &str, _: &Image) -> Option<Prototype> {
        // The functions that start a C program are not in these ones.
        None
    }

    fn is_runtime(&self, name: &str) -> bool {
        name == START || CPack.is_runtime(name)
    }

    fn is_invisible(&self, name: &str) -> bool {
        name == "__vbaChkstk" || CPack.is_invisible(name)
    }

    fn never_returns(&self, name: &str) -> bool {
        matches!(name, "ThunRTMain" | "__vbaEnd" | "__vbaErrorOverflow" | "__vbaResume" | "__vbaGenerateBoundsError" | "__vbaFailedFriend") || CPack.never_returns(name)
    }

    fn find_functions(&self, program: &Program) -> Vec<(u64, String)> {
        let start = program.image.entry.map(|e| (e, START.to_string()));
        start.into_iter().chain(CPack.find_functions(program)).collect()
    }
}
