//! The C# language pack. It writes .NET programs, whatever the language they
//! come from: C#, Visual Basic and F# give the same intermediate code.

mod body;
mod coerce;
mod comments;
mod declare;
mod hidden;
mod infer;
mod late;
mod library;
mod lines;
mod locals;
mod machine;
mod names;
mod print;
mod record;
mod sugar;
mod patterns;
mod tuples;
mod waits;

use super::{Detection, ManagedPack, Manifest};
use crate::decompile::{Link, Output, SourceFile};
use crate::dotnet::needs::Selection;
use crate::dotnet::signature::Type;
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

    fn constant(&self, a: &Assembly, ty: &Type, value: i64) -> Option<String> {
        library::named(a, ty, value)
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
                out.items.extend(part.items.into_iter().map(|i| (i.0, i.1 + start)));
                out.links.extend(part.links.into_iter().map(|l| Link { line: l.line + start, ..l }));
            }
        }
        let mut refused = Vec::new();
        let lost = comments::add(a, &mut out, &mut types);
        if only.is_none() {
            refused.extend(lost.into_iter().map(|at| format!("0x{at:x}: this comment belongs to nothing that the source shows")));
            let renamed = names.renamed.borrow();
            let asked = a.given.locals.iter().flat_map(|(m, l)| l.keys().map(|old| (*m, old.clone())));
            refused.extend(asked.filter(|l| !renamed.contains(l)).map(|(m, old)| format!("{}: its variable `{old}` cannot have this name, or is not there", a.title(m))));
        }
        let mut items: Vec<(u64, usize)> = out.items;
        items.sort_unstable();
        Output { refused, items: items.into_iter().collect(), locals: written.locals, files: vec![SourceFile { name: FILE.into(), text: out.text, links: out.links }], functions: written.summaries, types, calls: written.calls, pieces: written.pieces, places: out.methods.into_iter().map(|m| (m.0, (m.1, m.2))).collect(), ..Output::default() }
    }
}

/// The methods that keep their long form, and why.
pub fn refused(a: &Assembly) -> Vec<(usize, &'static str)> {
    let all: Vec<body::Code> = (0..a.methods.len()).filter_map(|m| body::prepare(a, m)).collect();
    let inside: BTreeSet<usize> = all.iter().flat_map(|c| &c.absorbed).copied().collect();
    all.iter().filter(|c| !inside.contains(&c.method)).filter_map(|c| Some((c.method, c.refused?))).collect()
}
