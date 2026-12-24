//! What the restricted process does, and how it answers.

use crate::json::Json;
use crate::sandbox;
use bgh::decompile::decompile;
use bgh::image::{Arch, Image};
use bgh::model::{Function, Program};
use bgh::packs;
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::io::Write as _;
use std::process::ExitCode;

/// Machine-readable result of `decompile`.
pub const REPORT: &str = "report.json";

/// Every file `decompile` can write.
pub const FILES: &[&str] = &["program.h", "program.c", REPORT];

/// Say where the symbols start in the input, and whether the user chose them.
pub const ASKED: &str = "--symbols-asked";
pub const BESIDE: &str = "--symbols-beside";

#[derive(Default)]
pub struct Answer {
    pub text: String,
    pub files: Vec<(String, String)>,
    pub error: Option<String>,
    /// Said to the user, although the answer is complete.
    pub warning: Option<String>,
}

impl Answer {
    /// A list of (kind, length, bytes). A file is its name, then its content.
    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut put = |kind: u8, text: &str| {
            out.push(kind);
            out.extend((text.len() as u64).to_le_bytes());
            out.extend(text.as_bytes());
        };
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
    let Ok((input, request)) = sandbox::enter(args) else { return ExitCode::FAILURE };
    // Deeply nested code needs a large stack.
    let work = std::thread::Builder::new().stack_size(256 << 20).spawn(move || {
        let answer = answer(&input, &request).unwrap_or_else(|e| Answer { error: Some(e), ..Answer::default() });
        std::io::stdout().lock().write_all(&answer.encode())
    });
    match work.map(|t| t.join()) {
        Ok(Ok(Ok(()))) => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}

struct Request<'a> {
    json: bool,
    all: bool,
    function: Option<&'a str>,
}

fn answer(input: &[u8], request: &[String]) -> Result<Answer, String> {
    let has = |flag: &str| request.iter().any(|a| a == flag);
    let function = request.iter().position(|a| a == "--function").and_then(|i| request.get(i + 1));
    let options = Request { json: has("--json"), all: has("--all"), function: function.map(String::as_str) };
    let command = request.first().map_or("", String::as_str);
    if command == "packs" {
        return Ok(list_packs(&options));
    }
    let attached = [ASKED, BESIDE].iter().find_map(|how| {
        let i = request.iter().position(|a| a == how)?;
        Some((*how, request.get(i + 1)?.parse::<usize>().ok().filter(|n| *n <= input.len())?))
    });
    let (input, symbols) = attached.map_or((input, None), |(how, n)| (&input[..n], Some((how, &input[n..]))));
    let mut image = Image::load(input).map_err(|e| e.to_string())?;
    let mut warning = None;
    if let Some((how, symbols)) = symbols {
        match image.attach_symbols(symbols) {
            Ok(()) => {}
            Err(e) if how == ASKED => return Err(e.to_string()),
            Err(e) => warning = Some(format!("the symbols next to the program are not used: {e}")),
        }
    }
    let answer = analyse(image, command, &options)?;
    Ok(Answer { warning, ..answer })
}

fn analyse(image: Image, command: &str, options: &Request) -> Result<Answer, String> {
    if command == "identify" {
        return Ok(identify(&image, options));
    }
    if !matches!(image.arch, Arch::X64 | Arch::X86 | Arch::Arm64) {
        return Err(format!(
            "this is a {} program. This version only analyses x64, x86 and ARM64; `bgh identify` works on it",
            image.arch.describe()
        ));
    }
    let program = Program::analyse(image);
    let chosen = match options.function {
        Some(name) => Some(program.find(name).ok_or(format!("no function `{name}`. `bgh functions` lists them"))?),
        None => None,
    };
    match command {
        "functions" => Ok(functions(&program, chosen, options)),
        "disasm" => Ok(disassemble(&program, chosen, options)),
        "decompile" => Ok(source(&program, chosen, options)),
        _ => Err("unknown command".to_string()),
    }
}

fn text(text: String) -> Answer {
    Answer { text, ..Answer::default() }
}

fn json(value: Json) -> Answer {
    text(format!("{value}\n"))
}

fn list_packs(options: &Request) -> Answer {
    let strings = |s: &[&'static str]| Json::list(s, |s| Json::text(*s));
    if options.json {
        return json(Json::list(packs::all(), |p| {
            let m = p.manifest();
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
    for m in packs::all().iter().map(|p| p.manifest()) {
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

fn identify(image: &Image, options: &Request) -> Answer {
    let (pack, found) = packs::select(image);
    let language = pack.manifest().name;
    if options.json {
        let mut fields = vec![
            ("format", Json::text(image.format.describe())),
            ("architecture", Json::text(image.arch.describe())),
            ("library", Json::Bool(image.library)),
            ("dotnet", Json::Bool(image.dotnet)),
            ("base", Json::address(image.base)),
        ];
        if let Some(e) = image.entry {
            fields.push(("entry", Json::address(e)));
        }
        fields.extend([
            ("language", Json::text(language)),
            ("confidence", Json::Number(found.score.into())),
            ("evidence", Json::list(found.evidence, Json::text)),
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
                "imports",
                Json::list(image.imports.values(), |i| {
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
    let _ = writeln!(out, "Symbols       {}", symbols(image));
    if image.dotnet {
        out.push_str("              This is a .NET program; this version cannot read its code\n");
    }
    let _ = writeln!(out, "Libraries     {}", if image.libraries.is_empty() { "none".into() } else { image.libraries.join(", ") });
    let _ = writeln!(out, "Imports       {}", image.imports.len());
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
            ])
        }));
    }
    let mut out = String::new();
    for f in &shown {
        let _ = writeln!(out, "0x{:<12x} {:>6} instructions  {:<18} {}", f.addr, f.code.len(), f.found.describe(), f.name);
    }
    let hidden = program.functions.len() - shown.len();
    if hidden > 0 && chosen.is_none() {
        let _ = writeln!(out, "{hidden} functions added by the compiler are hidden; --all shows them");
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
                let mut fields = vec![("address", Json::address(*a)), ("text", Json::text(i.to_string()))];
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
            let _ = writeln!(out, "  0x{a:x}  {i}{note}");
        }
        out.push('\n');
    }
    text(out)
}

fn source(program: &Program, chosen: Option<&Function>, options: &Request) -> Answer {
    let only = chosen.map(|f| BTreeSet::from([f.addr]));
    let output = decompile(program, only.as_ref());
    let complete = output.functions.iter().filter(|f| f.notes.is_empty()).count();
    let total = output.functions.len();
    let report = Json::Object(vec![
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
    ])
    .to_string();
    let mut files: Vec<(String, String)> = output.files.into_iter().map(|f| (f.name, f.text)).collect();
    let text = if options.json {
        format!("{report}\n")
    } else {
        let rest = total - complete;
        let others = if rest > 0 { format!(" {rest} are incomplete; {REPORT} says why.") } else { String::new() };
        let jumps = output.functions.iter().filter(|f| f.gotos > 0).count();
        let jumps = if jumps > 0 { format!(" {jumps} use goto.") } else { String::new() };
        format!("{total} functions written.{jumps}{others}\n")
    };
    files.push((REPORT.to_string(), report + "\n"));
    Answer { text, files, ..Answer::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_survive_the_pipe() {
        let a = Answer { text: "é".into(), files: vec![("n".into(), "c".into())], error: Some("e".into()), warning: Some("w".into()) };
        let bytes = a.encode();
        let b = Answer::decode(&bytes).unwrap();
        assert_eq!((a.text, a.files, a.error), (b.text, b.files, b.error));
        for cut in 0..bytes.len() {
            drop(Answer::decode(&bytes[..cut]));
        }
        assert!(Answer::decode(&bytes[..bytes.len() - 1]).is_err());
    }
}
