//! What the search for features knows of a program. Machine code and the
//! intermediate code of .NET give it in the same form.

use super::{texts, users};
use crate::decompile::{Called, Contact, Decompiler, Hidden, Output};
use crate::machine::Operand;
use crate::model::Program;
use crate::project::Project;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

/// A text of the program, and where it is used.
#[derive(Debug, Clone, PartialEq)]
pub struct Text {
    /// Its first and last addresses. Arguments of calls are the first one.
    pub start: u64,
    pub end: u64,
    pub text: String,
    /// Functions, each with one of its instructions or its start.
    pub places: Vec<(u64, u64)>,
}

pub struct Subject<'a> {
    /// It is a library, not a program.
    pub library: bool,
    /// Where it starts.
    pub entry: u64,
    /// The functions that the search is about, without those of libraries.
    pub own: BTreeSet<u64>,
    pub names: BTreeMap<u64, String>,
    pub project: &'a Project,
    pub calls: Cow<'a, [Called]>,
    /// The library of each of its functions that the program names, in lower
    /// case.
    pub libraries: BTreeMap<String, String>,
    /// The libraries that it loads.
    pub needed: &'a [String],
    /// In the order of their addresses.
    pub texts: Vec<Text>,
    /// Data of the program, with its address.
    pub data: Vec<(u64, Cow<'a, [u8]>)>,
    /// Which function uses which address, sorted.
    pub uses: Cow<'a, [(u64, u64)]>,
    /// Constants in the code of each function.
    pub numbers: BTreeMap<u64, BTreeSet<u32>>,
    /// Texts and addresses of machines that the code makes.
    pub hidden: Cow<'a, [Hidden]>,
    pub contacts: Cow<'a, [Contact]>,
}

impl<'a> Subject<'a> {
    /// A program in machine code, decompiled whole.
    pub fn native(program: &'a Program, decompiler: &'a Decompiler, output: &'a Output) -> Subject<'a> {
        let own: BTreeSet<u64> = program.own_functions().map(|f| f.addr).collect();
        let texts = texts(&program.image).into_iter().map(|(start, end, text)| {
            let places = users(&output.uses, start, end).into_iter().map(|f| (f, f)).collect();
            Text { start, end, text, places }
        });
        let looked = super::numbers();
        let numbers = own.iter().map(|addr| {
            let operands = program.functions[addr].instructions().flat_map(|i| &i.operands);
            let constants = operands.filter_map(|o| if let Operand::Imm(v) = o { Some(*v as u32) } else { None });
            (*addr, constants.filter(|v| looked.contains(v)).collect())
        });
        let data = program.image.sections.iter().map(|s| {
            let bytes = program.image.bytes_at(s.addr);
            (s.addr, Cow::Borrowed(&bytes[..bytes.len().min(usize::try_from(s.size).unwrap_or(usize::MAX))]))
        });
        Subject {
            library: program.image.library,
            entry: program.image.entry.unwrap_or(0),
            names: program.functions.values().map(|f| (f.addr, f.name.clone())).collect(),
            project: &program.project,
            calls: Cow::Borrowed(&output.calls),
            libraries: program.image.imports.values().map(|i| (i.name.clone(), i.library.to_lowercase())).collect(),
            needed: &program.image.libraries,
            texts: texts.collect(),
            data: data.collect(),
            uses: Cow::Borrowed(&output.uses),
            numbers: numbers.collect(),
            hidden: Cow::Borrowed(&decompiler.hidden),
            contacts: Cow::Borrowed(&decompiler.contacts),
            own,
        }
    }

    pub fn name(&self, addr: u64) -> &str {
        self.names.get(&addr).map_or("", String::as_str)
    }

    /// Calls of own functions to those of libraries.
    pub(super) fn outside(&self) -> impl Iterator<Item = &Called> {
        self.calls.iter().filter(|c| self.own.contains(&c.from) && c.to.is_none_or(|t| !self.own.contains(&t)))
    }

    /// Texts that the code of the program makes, without those of libraries.
    pub fn own_hidden(&self) -> impl Iterator<Item = &Hidden> {
        self.hidden.iter().filter(|h| self.own.contains(&h.function))
    }
}
