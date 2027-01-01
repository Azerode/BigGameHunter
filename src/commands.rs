//! What the restricted process does, and how it answers.

use crate::bundle::bundle;
use crate::json::Json;
use crate::sandbox;
use bgh::changes::only_names;
use bgh::decompile::{Alone, Decompiler, Known, Output};
use bgh::features::subject::Subject;
use bgh::features::triggers::{triggers, Trigger};
use bgh::features::{features, Feature};
use bgh::image::{Arch, Image};
use bgh::model::{Function, Program};
use bgh::classes::{Kind, Slot};
use bgh::outline::{self, Control, Outline};
use bgh::packs;
use bgh::dotnet::packed;
use bgh::project::{fingerprint, Project};
use bgh::signatures::Set;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::process::ExitCode;

/// Machine-readable result of `decompile`.
pub const REPORT: &str = "report.json";

/// The windows of a program that describes them.
pub const FORMS: &str = "forms.txt";

/// The file with the classes, in the source.
pub const CLASSES: &str = "classes.txt";

/// Every file `decompile` and `export` can write, apart from bundles.
pub const FILES: &[&str] = &["program.h", "program.c", "program.cs", "feature.c", "needed.c", FORMS, CLASSES, REPORT];

/// Announce the length of another file that follows the program in the input.
/// These two are symbols, which the user chose or not.
pub const ASKED: &str = "--symbols-asked";
pub const BESIDE: &str = "--symbols-beside";
/// A file next to the program with a type library.
pub const TYPES: &str = "--types-beside";
/// Signatures of a library, and a library to make signatures from.
pub const SIGNATURES: &str = "--signatures-file";
pub const LIBRARY: &str = "--library-file";
/// What the user decided, and lines to add to it.
pub const PROJECT: &str = "--project-file";
pub const DECISION: &str = "--decision";
/// How to call the program in a bundle.
pub const PROGRAM: &str = "--program-name";
/// Which library of a .NET program that is only one file.
pub const INSIDE: &str = "--inside";
/// What to search.
pub const TEXT: &str = "--text";

#[derive(Default)]
pub struct Answer {
    pub text: String,
    pub files: Vec<(String, String)>,
    /// A file that is not text.
    pub data: Vec<u8>,
    pub error: Option<String>,
    /// Said to the user, although the answer is complete.
    pub warning: Option<String>,
}

impl Answer {
    /// A list of (kind, length, bytes). A file is its name, then its content.
    fn encode(&self) -> Vec<u8> {
        let texts = self.files.iter().map(|f| f.0.len() + f.1.len() + 32).sum::<usize>();
        let mut out = Vec::with_capacity(self.data.len() + self.text.len() + texts + 1024);
        let mut put_bytes = |kind: u8, bytes: &[u8]| {
            out.push(kind);
            out.extend((bytes.len() as u64).to_le_bytes());
            out.extend(bytes);
        };
        if !self.data.is_empty() {
            put_bytes(b'D', &self.data);
        }
        let mut put = |kind: u8, text: &str| put_bytes(kind, text.as_bytes());
        put(b'T', &self.text);
        for (name, text) in &self.files {
            put(b'N', name);
            put(b'F', text);
        }
        if let Some(e) = &self.error {
            put(b'E', e);
        }
        if let Some(w) = &self.warning {
            put(b'W', w);
        }
        out
    }

    pub fn decode(mut bytes: &[u8]) -> Result<Answer, String> {
        let mut answer = Answer::default();
        let mut name = String::new();
        let broken = || "the analysis process gave an incomplete answer".to_string();
        if bytes.is_empty() {
            return Err(broken());
        }
        while let Some((&kind, rest)) = bytes.split_first() {
            let (length, rest) = rest.split_first_chunk::<8>().ok_or_else(broken)?;
            let length = usize::try_from(u64::from_le_bytes(*length)).map_err(|_| broken())?;
            let text = rest.get(..length).ok_or_else(broken)?;
            bytes = &rest[length..];
            if kind == b'D' {
                answer.data = text.to_vec();
                continue;
            }
            let text = String::from_utf8_lossy(text).into_owned();
            match kind {
                b'T' => answer.text = text,
                b'N' => name = text,
                b'F' => answer.files.push((std::mem::take(&mut name), text)),
                b'E' => answer.error = Some(text),
                b'W' => answer.warning = Some(text),
                _ => return Err(broken()),
            }
        }
        Ok(answer)
    }
}

/// Entry point of the restricted process.
pub fn worker(args: impl Iterator<Item = String>) -> ExitCode {
    let request = sandbox::enter(args);
    // Deeply nested code needs a large stack.
    let work = std::thread::Builder::new().stack_size(256 << 20).spawn(move || -> std::io::Result<()> {
        let Some(input) = sandbox::next()? else { return Ok(()) };
        // When nobody reads this any more, the answer fails as well.
        bgh::progress::listen(|percent| drop(sandbox::send_progress(&mut std::io::stdout().lock(), percent)));
        let (mut change, mut known) = (None, None);
        loop {
            bgh::progress::restart();
            let answer = answer(&input, &request, change.as_deref(), &mut known).unwrap_or_else(|e| Answer { error: Some(e), ..Answer::default() });
            let bytes = answer.encode();
            drop(answer);
            sandbox::send(&mut std::io::stdout().lock(), &bytes)?;
            drop(bytes);
            // Then the window only gives the project, after each change.
            change = sandbox::next()?;
            if change.is_none() {
                return Ok(());
            }
        }
    });
    match work.map(|t| t.join()) {
        Ok(Ok(Ok(()))) => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}

pub struct Request<'a> {
    pub json: bool,
    pub all: bool,
    /// Machine code under each line of C.
    pub asm: bool,
    pub function: Option<&'a str>,
    /// What to export.
    pub feature: Option<&'a str>,
    pub trigger: Option<&'a str>,
    pub depth: Option<&'a str>,
    /// A bundle for an AI, with parts of this size.
    pub for_ai: bool,
    pub part_size: Option<&'a str>,
    pub text: &'a str,
    /// Name of the file under study.
    pub program: &'a str,
    /// The libraries of a .NET program that is only one file.
    pub packed: &'a [String],
}

/// The library to study in a .NET program that is only one file.
struct Unpacked {
    bytes: Vec<u8>,
    /// Names of all the libraries.
    names: Vec<String>,
    symbols: Option<Vec<u8>>,
}

fn unpack(input: &[u8], wanted: Option<&str>) -> Result<Option<Unpacked>, String> {
    let Some(files) = packed::files(input) else {
        return if wanted.is_some() { Err("--inside is for .NET programs that contain their libraries, and this is not one".into()) } else { Ok(None) };
    };
    let names: Vec<String> = files.iter().filter(|f| f.is_library()).map(|f| f.name.clone()).collect();
    let chosen = match wanted {
        Some(name) => Some(packed::find(&files, name).ok_or_else(|| format!("no library `{name}` is inside. There are: {}", names.join(", ")))?),
        None => packed::main(&files),
    };
    let Some(chosen) = chosen else { return Ok(None) };
    let bytes = chosen.read(input).ok_or_else(|| format!("{}, inside this program, is damaged", chosen.name))?;
    let symbols = chosen.name.rsplit_once('.').and_then(|n| packed::find(&files, &format!("{}.pdb", n.0))).and_then(|f| f.read(input));
    Ok(Some(Unpacked { bytes, names, symbols }))
}

/// The last reading of a program, for the next one.
pub struct Read {
    program: Program,
    known: Known,
}

/// `change` is a project that takes the place of the one in the request.
pub fn answer(input: &[u8], request: &[String], change: Option<&[u8]>, last: &mut Option<Read>) -> Result<Answer, String> {
    let has = |flag: &str| request.iter().any(|a| a == flag);
    let value = |flag: &str| request.iter().position(|a| a == flag).and_then(|i| request.get(i + 1)).map(String::as_str);
    let mut options =
        Request { packed: &[], json: has("--json"), all: has("--all"), asm: has("--asm"), function: value("--function"), feature: value("--feature"), trigger: value("--trigger"), depth: value("--depth"), for_ai: has("--for-ai"), part_size: value("--part-size"), program: value(PROGRAM).unwrap_or("program"), text: value(TEXT).unwrap_or_default() };
    let command = request.first().map_or("", String::as_str);
    if command == "packs" {
        return Ok(list_packs(&options));
    }
    // Other files follow the program, in the order of the request.
    let mut attached: Vec<(&str, usize)> = Vec::new();
    for (i, how) in request.iter().enumerate().filter(|a| [ASKED, BESIDE, TYPES, SIGNATURES, LIBRARY, PROJECT, DECISION].contains(&a.1.as_str())) {
        attached.push((how, request.get(i + 1).and_then(|n| n.parse().ok()).ok_or("wrong request")?));
    }
    let total: usize = attached.iter().map(|a| a.1).sum();
    let (input, mut rest) = input.split_at_checked(input.len().wrapping_sub(total)).ok_or("wrong request")?;
    let mut symbols = None;
    let mut types = Vec::new();
    let (mut sets, mut libraries) = (Vec::new(), Vec::new());
    let mut project = None;
    let mut decisions = Vec::new();
    for (how, length) in attached {
        let file;
        (file, rest) = rest.split_at(length);
        match how {
            SIGNATURES => sets.push(bgh::signatures::decode(file).map_err(|e| e.to_string())?),
            LIBRARY => libraries.push(file),
            TYPES => types.extend(bgh::typelib::read(file)),
            ASKED if bgh::typelib::is_inside(file) => {
                let found = bgh::typelib::read(file);
                if found.is_empty() {
                    return Err("the type library of this file cannot be read".into());
                }
                types.splice(..0, found);
            }
            PROJECT => project = Some(read_project(file)?),
            DECISION => decisions.push(std::str::from_utf8(file).map_err(|_| "wrong request")?),
            _ => symbols = Some((how, file)),
        }
    }
    if let Some(text) = change {
        project = Some(read_project(text)?);
    }
    if command == "signatures" {
        return make_signatures(&libraries, request);
    }
    if command == "project-set" {
        let mut project = project.ok_or("wrong request")?;
        for d in &decisions {
            project.set(d).map_err(|e| format!("{d}: {e}"))?;
        }
        return Ok(Answer { data: project.write().into_bytes(), ..Answer::default() });
    }
    let unpacked = unpack(input, value(INSIDE))?;
    if let Some(u) = &unpacked {
        options.packed = &u.names;
        symbols = symbols.or(u.symbols.as_deref().map(|s| (BESIDE, s)));
    }
    let input = unpacked.as_ref().map_or(input, |u| &u.bytes);
    let mut image = Image::load(input).map_err(|e| e.to_string())?;
    image.types = types;
    if command == "project-new" {
        return Ok(Answer { data: Project::new(input).write().into_bytes(), ..Answer::default() });
    }
    if project.as_ref().is_some_and(|p| p.program != fingerprint(input)) {
        return Err("this project was made for another program, or another version of it".into());
    }
    let mut warning = packed::only_starts(input).then(|| "this program only starts a .NET library, a .dll file of the same name that has all the code: open that one".to_string());
    if let Some((how, symbols)) = symbols {
        match image.attach_symbols(symbols) {
            Ok(()) => {}
            Err(e) if how == ASKED => return Err(e.to_string()),
            Err(e) => warning = Some(format!("the symbols next to the program are not used: {e}")),
        }
    }
    if image.dotnet.is_some() {
        return crate::managed::analyse(&image, &project.unwrap_or_else(|| Project::new(input)), command, &options);
    }
    let project = project.unwrap_or_else(|| Project::new(input));
    let last = RefCell::new(last);
    let (answer, abandoned) = packs::or_plain(image, |image| analyse(image, sets.clone(), project.clone(), command, &options, &last));
    let answer = answer?;
    let abandoned = abandoned.map(|name| format!("the {name} pack failed on this program, which is shown as plain C"));
    let warnings: Vec<String> = warning.into_iter().chain(abandoned).chain(answer.warning).collect();
    Ok(Answer { warning: Some(warnings.join("\n")).filter(|w| !w.is_empty()), ..answer })
}

fn read_project(text: &[u8]) -> Result<Project, String> {
    Project::parse(std::str::from_utf8(text).map_err(|_| "the project is not a text file in UTF-8")?)
}

/// What the window shows. After a change of names, the analysis serves again.
fn shown(program: Program, last: &mut Option<Read>, summary: String) -> Answer {
    let before = last.take().filter(|l| only_names(&l.program, &program));
    let decompiler = match before {
        Some(l) => Decompiler::again(&program, l.known),
        None => Decompiler::new(&program, None),
    };
    let (view, refused, known) = crate::links::view(&program, decompiler, summary);
    let answer = Answer { data: view.encode(), warning: unusable(&refused), ..Answer::default() };
    *last = known.map(|known| Read { program, known });
    answer
}

fn analyse(image: Image, sets: Vec<Set>, project: Project, command: &str, options: &Request, last: &RefCell<&mut Option<Read>>) -> Result<Answer, String> {
    if command == "identify" {
        return Ok(identify(&image, sets, options));
    }
    if !matches!(image.arch, Arch::X64 | Arch::X86 | Arch::Arm64) {
        return Err(format!(
            "this is a {} program. This version only analyses x64, x86 and ARM64; `bgh identify` works on it",
            image.arch.describe()
        ));
    }
    // The window and the bundles also show what `identify` says.
    let summary = if command == "view" || options.for_ai { identify(&image, Vec::new(), options).text } else { String::new() };
    let program = Program::with_project(image, sets, project);
    if command == "view" {
        return Ok(shown(program, *last.borrow_mut(), summary));
    }
    let chosen = match options.function {
        Some(name) => Some(program.find(name).ok_or(format!("no function `{name}`. `bgh functions` lists them"))?),
        None => None,
    };
    let answer = match command {
        "functions" => functions(&program, chosen, options),
        "disasm" => disassemble(&program, chosen, options),
        "decompile" => {
            let only = chosen.map(|f| BTreeSet::from([f.addr]));
            let decompiler = Decompiler::new(&program, only.as_ref());
            let output = decompiler.write();
            let mut described: Vec<(String, String)> = Vec::new();
            if chosen.is_none() {
                described.extend(windows(&program, &decompiler, &output).map(|w| (FORMS.to_string(), forms_text(&program, &w))));
                described.extend(classes_text(&program).map(|c| (CLASSES.to_string(), c)));
            }
            source(&program, output, described, options)
        }
        "export" => export(&program, chosen, &summary, options)?,
        "triggers" => {
            let decompiler = Decompiler::new(&program, None);
            let found = triggers(&program, &decompiler, &decompiler.write());
            let name = |a: u64| program.functions.get(&a).map_or("", |f| f.name.as_str());
            crate::links::triggers(&found, &name, options)
        }
        "features" | "behaviours" => {
            let decompiler = Decompiler::new(&program, None);
            let output = decompiler.write();
            let subject = Subject::native(&program, &decompiler, &output);
            if command == "features" { crate::links::features(&subject, chosen.map(|f| f.addr), options) } else { crate::links::behaviours(&subject, options) }
        }
        "forms" => {
            let decompiler = Decompiler::new(&program, None);
            let found = windows(&program, &decompiler, &decompiler.write());
            forms(found.as_ref(), &|a| program.functions.get(&a).map(|f| f.name.clone()), options)
        }
        "classes" => classes(&program, options),
        "calls" => crate::links::calls(&program, chosen, options),
        "search" => crate::links::search(&program, chosen, options),
        _ => return Err("unknown command".to_string()),
    };
    let warnings: Vec<String> = unusable(&program.refused).into_iter().chain(unreadable(&program)).chain(program.image.origin.hidden.as_ref().map(|h| h.warning())).chain(answer.warning).collect();
    Ok(Answer { warning: Some(warnings.join("\n")).filter(|w| !w.is_empty()), ..answer })
}

/// Why the code of the program is not shown.
fn unreadable(program: &Program) -> Option<String> {
    program.outline.as_ref()?.unreadable.clone()
}

/// A warning about decisions of the project that nothing can use.
pub fn unusable(refused: &[String]) -> Option<String> {
    let lines: Vec<String> = refused.iter().map(|r| format!("the project says something that cannot be used: {r}")).collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// The parts of the program and its windows, as text.
pub fn forms_text(program: &Program, windows: &Outline) -> String {
    let name = |a: u64| program.functions.get(&a).map_or(format!("0x{a:x}"), |f| f.name.clone());
    outline::text(&windows.pages(), &name)
}

/// The classes of the program, as text. Nothing when it has none.
pub fn classes_text(program: &Program) -> Option<String> {
    let name = |a: u64| program.functions.get(&a).map_or(format!("0x{a:x}"), |f| f.name.clone());
    let pages = bgh::classes::text::pages(program);
    (!pages.is_empty()).then(|| outline::text(&pages, &name))
}

/// `bgh classes`: the classes of a program, their bases and their methods.
fn classes(program: &Program, options: &Request) -> Answer {
    if !options.json {
        return text(classes_text(program).unwrap_or("no class was found in this program\n".into()));
    }
    let all = &program.classes;
    let name = |a: &u64| program.functions.get(a).map_or(Json::text(""), |f| Json::text(&f.name));
    let slot = |s: &Slot| match s {
        Slot::Code(a) => Json::Object(vec![("address", Json::address(*a)), ("name", name(a))]),
        Slot::Import(n) => Json::Object(vec![("library", Json::text(bgh::model::shown(program.pack, n)))]),
        Slot::Abstract => Json::Object(vec![("abstract", Json::Bool(true))]),
        Slot::Empty => Json::Object(Vec::new()),
    };
    json(Json::list(all.list.iter().enumerate(), |(i, c)| {
        let bases = Json::list(&c.bases, |b| {
            let mut fields = vec![("name", Json::text(&all.list[b.class].name)), ("public", Json::Bool(b.public)), ("virtual", Json::Bool(b.shared))];
            fields.extend(b.offset.and_then(|o| u64::try_from(o).ok()).map(|o| ("offset", Json::Number(o))));
            Json::Object(fields)
        });
        let tables = Json::list(&c.tables, |t| {
            Json::Object(vec![("address", Json::address(t.address)), ("offset", Json::Number(t.offset.unsigned_abs())), ("methods", Json::list(&t.slots, slot))])
        });
        let own = |kind: Kind| Json::list(all.methods.iter().filter(|m| m.1.class == i && m.1.kind == kind), |m| name(m.0));
        Json::Object(vec![
            ("name", Json::text(&c.name)),
            ("library", Json::Bool(c.elsewhere)),
            ("bases", bases),
            ("constructors", own(Kind::Constructor)),
            ("destructors", own(Kind::Destructor)),
            ("tables", tables),
        ])
    }))
}

/// The windows of a program, with the code that answers them.
pub fn windows(program: &Program, decompiler: &Decompiler, output: &Output) -> Option<Outline> {
    // Only what is apart from the code needs a search.
    let search = program.image.resources != Default::default();
    let triggers = if search { triggers(program, decompiler, output) } else { Vec::new() };
    bgh::features::forms::windows(program, &triggers)
}

/// `bgh forms`: the parts of a program and its windows. `name` gives the
/// functions of the program.
pub fn forms(windows: Option<&Outline>, name: &dyn Fn(u64) -> Option<String>, options: &Request) -> Answer {
    let Some(described) = windows else {
        return match options.json {
            true => json(Json::Object(vec![("parts", Json::List(Vec::new()))])),
            false => text("this program does not describe its windows in a way that is known here\n".into()),
        };
    };
    if !options.json {
        return text(outline::text(&described.pages(), &|a| name(a).unwrap_or_else(|| format!("0x{a:x}"))));
    }
    json(Json::Object(vec![
        ("project", Json::text(&described.name)),
        (
            "parts",
            Json::list(&described.parts, |p| {
                let mut fields = vec![("name", Json::text(&p.name)), ("kind", Json::text(p.kind))];
                fields.extend(p.window.as_ref().map(|w| ("window", control(w, name))));
                Json::Object(fields)
            }),
        ),
    ]))
}

fn control(c: &Control, name: &dyn Fn(u64) -> Option<String>) -> Json {
    let properties = Json::list(&c.properties, |(name, value)| Json::Object(vec![("name", Json::text(name)), ("value", Json::text(value))]));
    let handlers = Json::list(&c.handlers, |h| {
        let mut fields = vec![("event", Json::text(&h.event))];
        if let Some(a) = h.function {
            fields.extend(name(a).map(|f| ("function", Json::text(f))));
            fields.push(("address", Json::address(a)));
            fields.extend(h.part.then(|| ("part", Json::Bool(true))));
        }
        Json::Object(fields)
    });
    let mut fields = vec![("name", Json::text(&c.name)), ("kind", Json::text(&c.kind))];
    fields.extend(c.index.map(|i| ("index", Json::Number(i.into()))));
    fields.extend([("properties", properties), ("events", handlers), ("controls", Json::list(&c.children, |c| control(c, name)))]);
    Json::Object(fields)
}

fn make_signatures(libraries: &[&[u8]], request: &[String]) -> Result<Answer, String> {
    let name = request.iter().position(|a| a == "--name").and_then(|i| request.get(i + 1)).ok_or("the library has no name")?;
    let known = |n: &str| packs::all().iter().any(|p| p.header(n).is_some());
    let mut read = Vec::new();
    for (i, l) in libraries.iter().enumerate() {
        read.push(bgh::signatures::read(l, &known).map_err(|e| format!("library {}: {e}", i + 1))?);
    }
    let target = read.first().ok_or("which library?")?.target;
    if read.iter().any(|l| l.target != target) {
        return Err("these libraries are made for different systems or processors".into());
    }
    let set = Set::new(name, target, &read);
    let count = set.signatures.len();
    if count == 0 {
        return Err("there is no code to recognise in it. The library may only describe a DLL".into());
    }
    let text = format!("{count} signatures of {name}, for {} programs on {}\n", target.format.describe(), target.arch.describe());
    Ok(Answer { text, data: bgh::signatures::encode(&set), ..Answer::default() })
}

pub fn text(text: String) -> Answer {
    Answer { text, ..Answer::default() }
}

pub fn json(value: Json) -> Answer {
    text(format!("{value}\n"))
}

fn list_packs(options: &Request) -> Answer {
    let strings = |s: &[&'static str]| Json::list(s, |s| Json::text(*s));
    if options.json {
        return json(Json::list(packs::manifests(), |m| {
            Json::Object(vec![
                ("name", Json::text(m.name)),
                ("version", Json::text(m.version)),
                ("contract", Json::text(m.contract)),
                ("architectures", strings(m.architectures)),
                ("systems", strings(m.systems)),
            ])
        }));
    }
    let mut out = String::new();
    for m in packs::manifests() {
        let _ = writeln!(
            out,
            "{} {} (contract {}): {} on {}",
            m.name,
            m.version,
            m.contract,
            m.architectures.join(", "),
            m.systems.join(", ")
        );
    }
    text(out)
}

fn identify(image: &Image, mut sets: Vec<Set>, options: &Request) -> Answer {
    sets.extend(bgh::signatures::included(image));
    let included = bgh::signatures::libraries(image, &sets);
    let (pack, found) = packs::select(image);
    let language = pack.manifest().name;
    let outline = pack.outline(image);
    if options.json {
        let mut fields = vec![
            ("format", Json::text(image.format.describe())),
            ("architecture", Json::text(image.arch.describe())),
            ("library", Json::Bool(image.library)),
            ("dotnet", Json::Bool(false)),
            ("base", Json::address(image.base)),
        ];
        if let Some(e) = image.entry {
            fields.push(("entry", Json::address(e)));
        }
        fields.extend([
            ("language", Json::text(language)),
            ("confidence", Json::Number(found.score.into())),
            ("evidence", Json::list(found.evidence, Json::text)),
            ("machine_code", Json::Bool(outline.is_none_or(|o| o.unreadable.is_none()))),
            ("made_with", Json::list(&image.origin.tools, Json::text)),
            ("packed", Json::Bool(image.origin.hidden.is_some())),
            ("packed_with", Json::text(image.origin.hidden.as_ref().and_then(|h| h.tool).unwrap_or(""))),
            ("symbols", Json::text(symbols(image))),
            (
                "sections",
                Json::list(&image.sections, |s| {
                    Json::Object(vec![
                        ("name", Json::text(&s.name)),
                        ("address", Json::address(s.addr)),
                        ("size", Json::Number(s.size)),
                        ("write", Json::Bool(s.write)),
                        ("execute", Json::Bool(s.exec)),
                    ])
                }),
            ),
            ("libraries", Json::list(&image.libraries, Json::text)),
            (
                "included",
                Json::list(&included, |(name, count)| {
                    Json::Object(vec![("library", Json::text(name)), ("functions", Json::Number(*count as u64))])
                }),
            ),
            (
                "imports",
                Json::list(image.imported(), |i| {
                    Json::Object(vec![("name", Json::text(&i.name)), ("library", Json::text(&i.library))])
                }),
            ),
        ]);
        return json(Json::Object(fields));
    }
    let mut out = String::new();
    let kind = if image.library { "library" } else { "program" };
    let _ = writeln!(out, "Format        {} {kind}", image.format.describe());
    let _ = writeln!(out, "Architecture  {}", image.arch.describe());
    if let Some(e) = image.entry {
        let _ = writeln!(out, "Entry point   0x{e:x}");
    }
    let _ = writeln!(out, "Language      {language} ({}% sure)", found.score);
    for e in &found.evidence {
        let _ = writeln!(out, "              {e}");
    }
    for (i, tool) in image.origin.tools.iter().enumerate() {
        let _ = writeln!(out, "{:<13} {tool}", if i == 0 { "Made with" } else { "" });
    }
    if let Some(h) = &image.origin.hidden {
        let _ = writeln!(out, "Packed        {}: {}", h.tool.unwrap_or("by an unknown tool"), h.evidence);
    }
    if let Some(o) = &outline {
        let _ = writeln!(out, "Project       {}, {} parts, {} of them with a window", o.name, o.parts.len(), o.windows().count());
        if let Some(why) = &o.unreadable {
            let _ = writeln!(out, "              {why}");
        }
    }
    let _ = writeln!(out, "Symbols       {}", symbols(image));
    let _ = writeln!(out, "Libraries     {}", if image.libraries.is_empty() { "none".into() } else { image.libraries.join(", ") });
    for (i, (name, count)) in included.iter().enumerate() {
        let _ = writeln!(out, "{:<13} {name}, {count} functions recognised", if i == 0 { "Included" } else { "" });
    }
    let _ = writeln!(out, "Imports       {}", image.imported().len());
    out.push_str("Sections\n");
    for s in &image.sections {
        let rights = match (s.write, s.exec) {
            (true, true) => "write, execute",
            (true, false) => "write",
            (false, true) => "execute",
            (false, false) => "",
        };
        let _ = writeln!(out, "{}", format!("  {:<20} 0x{:<12x} {:>10} bytes  {rights}", s.name, s.addr, s.size).trim_end());
    }
    text(out)
}

/// What the symbols of a program tell.
fn symbols(image: &Image) -> &'static str {
    match () {
        _ if image.debug.contains_key(bgh::symbols::PDB) => "PDB file: names, types and variables",
        _ if image.debug.contains_key(".debug_info") => "DWARF: names, types and variables",
        _ if !image.symbols.is_empty() => "names only",
        _ => "none",
    }
}

fn functions(program: &Program, chosen: Option<&Function>, options: &Request) -> Answer {
    let own: BTreeSet<u64> = program.own_functions().map(|f| f.addr).collect();
    let shown: Vec<&Function> = program
        .functions
        .values()
        .filter(|f| match chosen {
            Some(c) => c.addr == f.addr,
            None => options.all || own.contains(&f.addr),
        })
        .collect();
    if options.json {
        return json(Json::list(shown, |f| {
            Json::Object(vec![
                ("name", Json::text(&f.name)),
                ("address", Json::address(f.addr)),
                ("instructions", Json::Number(f.code.len() as u64)),
                ("found_by", Json::text(f.found.describe())),
                ("runtime", Json::Bool(!own.contains(&f.addr))),
                ("library", Json::Bool(f.library)),
            ])
        }));
    }
    let mut out = String::new();
    for f in &shown {
        let _ = writeln!(out, "0x{:<12x} {:>6} instructions  {:<18} {}", f.addr, f.code.len(), f.found.describe(), f.name);
    }
    let hidden = program.functions.len() - shown.len();
    if hidden > 0 && chosen.is_none() {
        let _ = writeln!(out, "{hidden} functions of libraries or added by the compiler are hidden; --all shows them");
    }
    text(out)
}

fn disassemble(program: &Program, chosen: Option<&Function>, options: &Request) -> Answer {
    let shown: Vec<&Function> = match chosen {
        Some(f) => vec![f],
        None if options.all => program.functions.values().collect(),
        None => program.own_functions().collect(),
    };
    let target = |i: &bgh::x64::Insn| i.target().and_then(|t| program.functions.get(&t)).map(|f| f.name.clone());
    if options.json {
        return json(Json::list(shown, |f| {
            let code = Json::list(f.code.iter(), |(a, i)| {
                let mut fields = vec![("address", Json::address(*a)), ("text", Json::text(f.written(*a, i)))];
                if let Some(name) = target(i) {
                    fields.push(("target", Json::text(name)));
                }
                Json::Object(fields)
            });
            Json::Object(vec![("name", Json::text(&f.name)), ("address", Json::address(f.addr)), ("code", code)])
        }));
    }
    let mut out = String::new();
    for f in shown {
        let _ = writeln!(out, "{}:", f.name);
        for (a, i) in &f.code {
            if f.leaders.contains(a) && *a != f.addr {
                let _ = writeln!(out, "0x{a:x}:");
            }
            let note = target(i).map(|n| format!("  ; {n}")).unwrap_or_default();
            let _ = writeln!(out, "  0x{a:x}  {}{note}", f.written(*a, i));
        }
        out.push('\n');
    }
    text(out)
}

pub const NOTHING_CHOSEN: &str = "`export` needs one of --feature, --trigger and --function";

/// The feature that has this short name or this title.
pub fn feature<'a>(all: &'a [Feature], name: &str) -> Result<&'a Feature, String> {
    let same = |g: &&Feature| g.id.eq_ignore_ascii_case(name) || g.title.to_lowercase() == name.to_lowercase();
    all.iter().find(same).ok_or(format!("no feature `{name}`. `bgh features` lists them"))
}

/// The trigger that has this short name, when its code is known.
pub fn trigger<'a>(all: &'a [Trigger], id: &str) -> Result<&'a Trigger, String> {
    let found = all.iter().find(|t| t.id == id).ok_or(format!("no trigger `{id}`. `bgh triggers` lists them"))?;
    if found.answers.is_empty() { Err(format!("the code that `{id}` runs was not found")) } else { Ok(found) }
}

/// `bgh export`: a feature, a trigger or a function, with all that it needs.
fn export(program: &Program, chosen: Option<&Function>, summary: &str, options: &Request) -> Result<Answer, String> {
    let decompiler = Decompiler::new(program, None);
    let own = |f: &Function| program.own_functions().any(|o| o.addr == f.addr);
    if options.for_ai && chosen.is_none() && options.feature.is_none() && options.trigger.is_none() {
        return bundle(program, options.program, summary, None, &decompiler, options.part_size);
    }
    let mut alone = match (chosen, options.feature, options.trigger) {
        (Some(f), None, None) if own(f) => Alone { functions: BTreeSet::from([f.addr]), ..Alone::default() },
        (Some(f), None, None) => return Err(format!("{} belongs to a library or to the compiler", f.name)),
        (None, Some(name), None) => {
            let all = features(&Subject::native(program, &decompiler, &decompiler.write()));
            Alone { functions: feature(&all, name)?.members.iter().map(|m| m.addr).collect(), ..Alone::default() }
        }
        (None, None, Some(id)) => {
            let all = triggers(program, &decompiler, &decompiler.write());
            trigger(&all, id)?.alone()
        }
        _ => return Err(NOTHING_CHOSEN.into()),
    };
    alone.depth = options.depth.map(|d| d.parse().map_err(|_| format!("`{d}` is not a valid number"))).transpose()?;
    if options.for_ai {
        return bundle(program, options.program, summary, Some(&alone), &decompiler, options.part_size);
    }
    let output = decompiler.write_alone(&alone);
    let needed = output.functions.iter().filter(|f| !alone.functions.contains(&f.addr)).count();
    let mut answer = source(program, output, Vec::new(), options);
    if !options.json {
        answer.text = format!("{}{needed} of them are there because the others need them.\n", answer.text);
    }
    Ok(answer)
}

fn source(program: &Program, output: Output, described: Vec<(String, String)>, options: &Request) -> Answer {
    let warning = unusable(&output.refused);
    let complete = output.functions.iter().filter(|f| f.notes.is_empty()).count();
    let total = output.functions.len();
    let report = || vec![
        ("tool", Json::text(concat!("bgh ", env!("CARGO_PKG_VERSION")))),
        ("language", Json::text(program.pack.manifest().name)),
        (
            "functions",
            Json::list(&output.functions, |f| {
                Json::Object(vec![
                    ("name", Json::text(&f.name)),
                    ("address", Json::address(f.addr)),
                    ("level", Json::text(f.level)),
                    ("notes", Json::list(&f.notes, Json::text)),
                    ("gotos", Json::Number(f.gotos as u64)),
                ])
            }),
        ),
    ];
    // Only made on request: it is larger than the code.
    let lines = options.json.then(|| Json::list(&output.files, |f| {
        let lines = Json::list(&f.links, |l| {
            Json::Object(vec![("line", Json::Number(l.line as u64)), ("addresses", Json::list(&l.addresses, |a| Json::address(*a)))])
        });
        Json::Object(vec![("name", Json::text(&f.name)), ("lines", lines)])
    }));
    let text_of = |f: bgh::decompile::SourceFile| if options.asm { crate::links::with_code(program, &f) } else { f.text };
    let mut files: Vec<(String, String)> = output.files.into_iter().map(|f| (f.name.clone(), text_of(f))).collect();
    let text = if let Some(lines) = lines {
        let mut all = report();
        all.push(("files", lines));
        format!("{}\n", Json::Object(all))
    } else {
        let rest = total - complete;
        let others = if rest > 0 { format!(" {rest} are incomplete; {REPORT} says why.") } else { String::new() };
        let jumps = output.functions.iter().filter(|f| f.gotos > 0).count();
        let jumps = if jumps > 0 { format!(" {jumps} use goto.") } else { String::new() };
        format!("{total} functions written.{jumps}{others}\n")
    };
    files.extend(described);
    files.push((REPORT.to_string(), format!("{}\n", Json::Object(report()))));
    Answer { text, files, warning, ..Answer::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_survive_the_pipe() {
        let a = Answer { text: "é".into(), files: vec![("n".into(), "c".into())], data: vec![0xff, 0], error: Some("e".into()), warning: Some("w".into()) };
        let bytes = a.encode();
        let b = Answer::decode(&bytes).unwrap();
        assert_eq!((a.text, a.files, a.error), (b.text, b.files, b.error));
        for cut in 0..bytes.len() {
            drop(Answer::decode(&bytes[..cut]));
        }
        assert!(Answer::decode(&bytes[..bytes.len() - 1]).is_err());
    }
}
