//! The C# language pack. It writes .NET programs, whatever the language they
//! come from: C#, Visual Basic and F# give the same intermediate code.

mod body;
mod coerce;
mod declare;
mod hidden;
mod infer;
mod library;
mod lines;
mod locals;
mod machine;
mod names;
mod print;
mod record;
mod sugar;

use super::{Detection, ManagedPack, Manifest};
use crate::decompile::{Link, Output, SourceFile};
use crate::dotnet::needs::Selection;
use crate::dotnet::Assembly;
use declare::{automatic, Declarer};
use lines::Lines;
use names::{space_name, Names};
use std::collections::BTreeSet;

pub struct CSharpPack;

/// The file that has everything.
pub const NAME: &str = "C#";
pub const FILE: &str = "program.cs";

impl ManagedPack for CSharpPack {
    fn manifest(&self) -> Manifest {
        Manifest {
            name: NAME,
            version: "1.0",
            contract: super::CONTRACT,
            architectures: &["any .NET processor"],
            systems: &["Windows", "Linux"],
        }
    }

    fn detect(&self, a: &Assembly) -> Detection {
        let mut evidence = vec![format!("a .NET program, for the runtime {}", a.tables.version)];
        let uses = |name: &str| a.libraries.iter().any(|l| l == name);
        let score = if uses("Microsoft.VisualBasic") || uses("Microsoft.VisualBasic.Core") {
            evidence.push("it uses the library of Visual Basic, so its source was probably in that language".into());
            60
        } else if uses("FSharp.Core") {
            evidence.push("it uses the library of F#, so its source was probably in that language".into());
            40
        } else {
            100
        };
        Detection { score, evidence }
    }

    fn write(&self, a: &Assembly, only: Option<&Selection>) -> Output {
        let mut names = Names::new(a);
        let auto = automatic(a, &mut names);
        // Some types only show that they need a name once the text is written.
        let (written, code, about) = loop {
            let mut d = Declarer::new(a, &names, auto.clone());
            let (mut code, mut about) = (Lines::default(), Lines::default());
            d.program(only, &mut code);
            if only.is_none() {
                d.assembly(&mut about);
            }
            if !names.name_needed() {
                break (d.out, code, about);
            }
        };
        let mut types = written.types;
        let mut out = Lines::default();
        for space in names.spaces.borrow().iter() {
            out.line(&format!("using {};", space_name(space)));
        }
        for (part, has_types) in [(about, false), (code, true)] {
            if part.count > 0 {
                out.space();
                let start = out.count;
                types.iter_mut().filter(|_| has_types).for_each(|t| t.first += start);
                out.text.push_str(&part.text);
                out.count += part.count;
                out.methods.extend(part.methods.into_iter().map(|m| (m.0, m.1 + start, m.2)));
                out.links.extend(part.links.into_iter().map(|l| Link { line: l.line + start, ..l }));
            }
        }
        Output { files: vec![SourceFile { name: FILE.into(), text: out.text, links: out.links }], functions: written.summaries, types, calls: written.calls, pieces: written.pieces, places: out.methods.into_iter().map(|m| (m.0, (m.1, m.2))).collect(), ..Output::default() }
    }
}

/// The methods that keep their long form, and why.
pub fn refused(a: &Assembly) -> Vec<(usize, &'static str)> {
    let all: Vec<body::Code> = (0..a.methods.len()).filter_map(|m| body::prepare(a, m)).collect();
    let inside: BTreeSet<usize> = all.iter().flat_map(|c| &c.absorbed).copied().collect();
    all.iter().filter(|c| !inside.contains(&c.method)).filter_map(|c| Some((c.method, c.refused?))).collect()
}
