//! The `bgh` command.

mod bundle;
mod commands;
mod json;
mod links;
mod managed;
#[cfg(any(test, target_env = "musl"))]
mod memory;
mod sandbox;
// Without the window, nobody reads the answer.
#[cfg_attr(not(feature = "window"), allow(dead_code))]
mod view;
#[cfg(feature = "window")]
mod window;

use sandbox::Limits;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::Ordering;
use std::sync::mpsc::RecvTimeoutError;
use std::sync::Arc;
use std::time::{Duration, Instant};

const HELP: &str = "\
BigGameHunter turns compiled programs into C that people can read, and
.NET programs into their own language.

Usage:
  bgh                               open the window; `bgh FILE` opens it with a program
  bgh window FILE [options]         the same, with a project, symbols or other options
  bgh identify FILE                 format, architecture, sections and language
  bgh functions FILE                every function found, and how it was found
  bgh disasm FILE --function NAME   machine code of one function
  bgh decompile FILE --out DIR      write the source into DIR
  bgh calls FILE                    who calls what, with the address of each call
  bgh features FILE                 what the program does: files, network, cryptography
                                    and others, with the evidence
  bgh triggers FILE                 menus, buttons, shortcuts and exported functions, and the
                                    code that they run
  bgh forms FILE                    windows, dialogs and menus of the program: controls,
                                    properties, and the function that answers each event
  bgh classes FILE                  classes of the program: what each one is based on,
                                    its virtual methods, and what creates and destroys it
  bgh behaviours FILE               what matters when a program may be harmful: starting with
                                    the system, entering other programs, watching the user,
                                    addresses, commands and texts that it hides
  bgh export FILE                   write one feature alone, with all that it needs:
                                    --feature ID, --trigger ID or --function NAME
                                    With --for-ai, a folder that an AI can work from: all
                                    of the program, or one of these, in small parts
  bgh search FILE TEXT              look for a text in names, strings and the source
  bgh packs list                    supported languages
  bgh signatures LIBRARY... --out FILE
                                    learn to recognise static libraries (.a, .lib)
  bgh project new FILE --out PROJECT
                                    start a project, a text file that keeps your names,
                                    types and comments
  bgh project set PROJECT LINE...   add or replace lines of a project, for example
                                    \"function 0x401000 int add(int a, int b)\"

Options:
  --function NAME     only this function, by name or by address (0x401000)
  --feature ID        what `export` writes, as `bgh features` calls it
  --trigger ID        the same for `bgh triggers`
  --depth N           `export` follows N calls, and only declares what is further
  --part-size N       characters in each part of `export --for-ai` (default 40000)
  --symbols FILE      separate symbols of this program (.pdb or .debug); found by
                      themselves when they are next to it under the same name.
                      For Visual Basic 6, a control or a library that it uses
                      (.ocx, .dll, .tlb, .olb), also found next to it
  --signatures FILE   recognise one more library, from a file that `bgh signatures`
                      made; can be repeated
  --project FILE      apply the names, types and comments of a project
  --name NAME         name of the library, for `bgh signatures`
  --inside NAME       which library to open in a .NET program published as one file;
                      without it, the one where the program starts
  --asm               write the machine code of each line under it, in comments
  --all               also show functions of libraries and those added by the compiler
  --out DIR           where `decompile` and `export` write; without it, the
                      source goes to the screen
  --force             replace files that exist
  --json              answer in JSON
  --time-limit N      stop the analysis after N seconds; without it, 300, and
                      more for programs above 10 MB
  --memory-limit N    stop the analysis above N megabytes; without it, 4096,
                      and more for programs above 25 MB
  --no-isolation      do not restrict the analysis process; for trusted files only
  --help, --version

The file is only read, never run.
";

#[derive(Clone)]
struct Options {
    /// What the worker is asked to do.
    request: Vec<String>,
    file: Option<PathBuf>,
    symbols: Option<PathBuf>,
    signatures: Vec<PathBuf>,
    libraries: Vec<PathBuf>,
    project: Option<PathBuf>,
    /// The same, when the window has it in memory.
    project_text: Option<String>,
    /// Lines to add to the project.
    decisions: Vec<String>,
    out: Option<PathBuf>,
    force: bool,
    /// The library to study in a .NET program that is only one file.
    inside: Option<String>,
    /// What was asked for, instead of what the size of the program gives.
    seconds: Option<u64>,
    megabytes: Option<u64>,
    isolated: bool,
    watch: Arc<sandbox::Watch>,
}

impl Options {
    /// What the analysis of files of this size may take. A program of 30 MB
    /// can need 3 GB, and some minutes with four processors.
    fn limits(&self, size: usize) -> Limits {
        let size = size as u64 >> 20;
        Limits {
            seconds: self.seconds.unwrap_or((size * 30).clamp(300, 3600)),
            megabytes: self.megabytes.unwrap_or((size * 160).clamp(4096, 12288)),
            isolated: self.isolated,
            watch: self.watch.clone(),
        }
    }
}

#[cfg(target_env = "musl")]
#[global_allocator]
static MEMORY: memory::Memory = memory::Memory::new();

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1).peekable();
    if args.peek().map(String::as_str) == Some(sandbox::WORKER) {
        return commands::worker(args.skip(1));
    }
    let args: Vec<String> = args.collect();
    #[cfg(feature = "window")]
    if args.is_empty() || matches!(&args[..], [file] if Path::new(file).is_file()) {
        return open_window(parse(["window".to_string()].into_iter().chain(args).collect()));
    }
    if args.is_empty() || args.iter().any(|a| a == "--help" || a == "-h" || a == "help") {
        // The first two lines are about a window that this version may not have.
        let window = |l: &&str| l.starts_with("  bgh window") || l.starts_with("  bgh   ");
        print(&HELP.split_inclusive('\n').filter(|l| cfg!(feature = "window") || !window(l)).collect::<String>());
        return ExitCode::SUCCESS;
    }
    if args.iter().any(|a| a == "--version") {
        print(concat!("bgh ", env!("CARGO_PKG_VERSION"), "\n"));
        return ExitCode::SUCCESS;
    }
    let options = parse(args);
    #[cfg(feature = "window")]
    if options.as_ref().is_ok_and(|o| o.request[0] == "window") {
        return open_window(options);
    }
    match options.and_then(run) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("bgh: {}", printable(&e));
            ExitCode::FAILURE
        }
    }
}

fn parse(args: Vec<String>) -> Result<Options, String> {
    let mut positional = Vec::new();
    let mut flags = Vec::new();
    let mut options = Options {
        request: Vec::new(),
        file: None,
        symbols: None,
        signatures: Vec::new(),
        libraries: Vec::new(),
        project: None,
        project_text: None,
        decisions: Vec::new(),
        out: None,
        force: false,
        inside: None,
        seconds: None,
        megabytes: None,
        isolated: true,
        watch: Default::default(),
    };
    let mut args = args.into_iter();
    while let Some(a) = args.next() {
        let mut value = || args.next().ok_or(format!("{a} needs a value"));
        let number = |v: String| match v.parse::<u32>() {
            Ok(n) if n > 0 => Ok(u64::from(n)),
            _ => Err(format!("`{v}` is not a valid number")),
        };
        match a.as_str() {
            "--json" | "--all" | "--asm" | "--for-ai" => flags.push(a),
            "--function" | "--name" | "--feature" | "--trigger" | "--depth" | "--part-size" => {
                let name = value()?;
                flags.extend([a, name]);
            }
            "--signatures" => options.signatures.push(value()?.into()),
            "--project" => options.project = Some(value()?.into()),
            "--inside" => options.inside = Some(value()?),
            "--symbols" => options.symbols = Some(value()?.into()),
            "--out" => options.out = Some(value()?.into()),
            "--force" => options.force = true,
            "--time-limit" => options.seconds = Some(number(value()?)?),
            "--memory-limit" => options.megabytes = Some(number(value()?)?),
            "--no-isolation" => options.isolated = false,
            _ if a.starts_with("--") => return Err(format!("unknown option {a}. See `bgh --help`")),
            _ => positional.push(a),
        }
    }
    let words: Vec<&str> = positional.iter().map(String::as_str).collect();
    let command = match words[..] {
        ["packs", "list"] => "packs",
        ["signatures", ref libraries @ ..] if !libraries.is_empty() => {
            options.libraries = libraries.iter().map(PathBuf::from).collect();
            if options.out.is_none() {
                return Err("`signatures` needs --out FILE".into());
            }
            if !flags.iter().any(|f| f == "--name") {
                // libfoo.a is the library foo.
                let file = options.libraries[0].file_stem().unwrap_or_default().to_string_lossy();
                flags.extend(["--name".to_string(), file.strip_prefix("lib").unwrap_or(&file).to_string()]);
            }
            "signatures"
        }
        ["project", "new", file] => {
            if options.out.is_none() {
                return Err("`project new` needs --out PROJECT".into());
            }
            options.file = Some(file.into());
            "project-new"
        }
        ["project", "set", project, ref lines @ ..] if !lines.is_empty() => {
            options.project = Some(project.into());
            options.decisions = lines.iter().map(|l| l.to_string()).collect();
            "project-set"
        }
        ["signatures"] => return Err("which library? See `bgh --help`".into()),
        ["window"] if cfg!(feature = "window") => "window",
        ["window", file] if cfg!(feature = "window") => {
            options.file = Some(file.into());
            "window"
        }
        ["window", ..] => return Err("this version of bgh has no window".into()),
        ["search", file, text] => {
            options.file = Some(file.into());
            flags.extend([commands::TEXT.to_string(), text.to_string()]);
            "search"
        }
        ["search", ..] => return Err("`search` needs a file and a text. See `bgh --help`".into()),
        [c @ ("identify" | "functions" | "disasm" | "decompile" | "calls" | "features" | "triggers" | "forms" | "classes" | "behaviours" | "export"), file] => {
            options.file = Some(file.into());
            c
        }
        ["identify" | "functions" | "disasm" | "decompile" | "calls" | "features" | "triggers" | "forms" | "classes" | "behaviours" | "export"] => return Err("which file? See `bgh --help`".into()),
        _ => return Err("command not understood. See `bgh --help`".into()),
    };
    if options.out.is_some() && !matches!(command, "decompile" | "export" | "signatures" | "project-new") {
        return Err("--out only applies to `decompile`, `export`, `signatures` and `project new`".into());
    }
    if flags.iter().any(|f| f == "--asm") && !matches!(command, "decompile" | "export") {
        return Err("--asm only applies to `decompile` and `export`".into());
    }
    if flags.iter().any(|f| ["--feature", "--trigger", "--depth", "--for-ai", "--part-size"].contains(&f.as_str())) && command != "export" {
        return Err("--feature, --trigger, --depth, --for-ai and --part-size only apply to `export`".into());
    }
    let given = |name: &str| flags.iter().any(|f| f == name);
    if given("--part-size") && !given("--for-ai") {
        return Err("--part-size only applies with --for-ai".into());
    }
    if given("--for-ai") && (options.out.is_none() || given("--json") || given("--asm")) {
        return Err("--for-ai writes several files: it needs --out DIR, without --json or --asm".into());
    }
    options.request.push(command.to_string());
    options.request.extend(flags);
    Ok(options)
}

/// Symbols that compilers and Linux systems leave next to a program.
fn symbols_beside(file: &Path, limits: &Limits) -> Option<PathBuf> {
    let mut longer = file.as_os_str().to_owned();
    longer.push(".debug");
    let places = [file.with_extension("pdb"), longer.into(), file.with_extension("debug")];
    // Very large ones would leave no memory for the analysis.
    let fits = |p: &PathBuf| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() >> 20 < limits.megabytes / 8);
    places.into_iter().find(|p| p != file && fits(p))
}

/// The files next to a program that have a type library, for programs that take
/// names from them. The analysis keeps the ones that the program uses.
fn types_beside(file: &Path, program: &[u8]) -> Vec<Vec<u8>> {
    /// Bytes to read at most, in a folder that can have thousands of files.
    const MOST: u64 = 128 << 20;
    const ENDS: [&str; 4] = ["ocx", "tlb", "olb", "dll"];
    if !bgh::packs::uses_type_libraries(program) {
        return Vec::new();
    }
    let folder = file.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mentioned = bgh::typelib::mentioned(program);
    let name = |p: &Path| p.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    let mut found: Vec<PathBuf> = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).collect();
    found.retain(|p| p != file && p.extension().is_some_and(|e| ENDS.iter().any(|end| e.eq_ignore_ascii_case(end))));
    found.sort_by_key(|p| (!mentioned.contains(&name(p)), name(p)));
    let mut left = MOST;
    let sizes = found.into_iter().filter_map(|p| Some((std::fs::metadata(&p).ok().filter(|m| m.is_file())?.len(), p)));
    let fits = sizes.take_while(|(size, _)| left.checked_sub(*size).map(|l| left = l).is_some());
    fits.filter_map(|(_, p)| std::fs::read(p).ok()).filter(|f| bgh::typelib::is_inside(f)).collect()
}

/// Puts the files one after the other, and completes the request with what they
/// are. Also returns a warning.
fn gather(options: &mut Options) -> Result<(Vec<u8>, Option<String>), String> {
    let read = |file: &Path| std::fs::read(file).map_err(|e| format!("cannot read {}: {e}", file.display()));
    let mut input = match &options.file {
        Some(file) => read(file)?,
        None => Vec::new(),
    };
    let mut warning = None;
    if let Some(library) = options.file.as_ref().map(|f| f.with_extension("dll")).filter(|_| options.inside.is_none() && bgh::dotnet::packed::only_starts(&input)) {
        if let Ok(bytes) = std::fs::read(&library) {
            input = bytes;
            warning = Some(format!("this program only starts {}, which is opened instead", library.file_name().unwrap_or_default().to_string_lossy()));
        }
    }
    if let Some(file) = &options.file {
        let beside = if options.symbols.is_none() { symbols_beside(file, &options.limits(input.len())) } else { None };
        let symbols = match (&options.symbols, &beside) {
            (Some(asked), _) => Some((commands::ASKED, read(asked)?)),
            (None, Some(found)) => read(found).ok().map(|s| (commands::BESIDE, s)),
            _ => None,
        };
        let types = types_beside(file, &input);
        // The worker receives all files, one after the other.
        if let Some((how, symbols)) = symbols {
            options.request.extend([how.to_string(), symbols.len().to_string()]);
            input.extend(symbols);
        }
        for library in types {
            options.request.extend([commands::TYPES.to_string(), library.len().to_string()]);
            input.extend(library);
        }
    }
    if let Some(name) = options.file.as_ref().and_then(|f| f.file_name()).filter(|_| options.request.iter().any(|r| r == "--for-ai")) {
        options.request.extend([commands::PROGRAM.to_string(), name.to_string_lossy().into_owned()]);
    }
    if let Some(name) = &options.inside {
        options.request.extend([commands::INSIDE.to_string(), name.clone()]);
    }
    let others = [(commands::SIGNATURES, &options.signatures), (commands::LIBRARY, &options.libraries)];
    for (how, file) in others.iter().flat_map(|(how, files)| files.iter().map(move |f| (how, f))) {
        let bytes = read(file)?;
        options.request.extend([how.to_string(), bytes.len().to_string()]);
        input.extend(bytes);
    }
    let project = match (&options.project_text, &options.project) {
        (Some(text), _) => Some(text.clone().into_bytes()),
        (None, Some(file)) => Some(read(file)?),
        (None, None) => None,
    };
    if let Some(bytes) = project {
        options.request.extend([commands::PROJECT.to_string(), bytes.len().to_string()]);
        input.extend(bytes);
    }
    for line in &options.decisions {
        options.request.extend([commands::DECISION.to_string(), line.len().to_string()]);
        input.extend(line.as_bytes());
    }
    Ok((input, warning))
}

/// Sends the files and the request to the restricted process.
fn ask(options: &mut Options) -> Result<commands::Answer, String> {
    let (input, warning) = gather(options)?;
    let limits = options.limits(input.len());
    read_answer(&sandbox::run(&options.request, input, &limits)?, warning)
}

fn read_answer(bytes: &[u8], warning: Option<String>) -> Result<commands::Answer, String> {
    let mut answer = commands::Answer::decode(bytes)?;
    match answer.error.take() {
        Some(e) => Err(e),
        None => {
            answer.warning = warning.into_iter().chain(answer.warning).reduce(|a, b| format!("{a}\n{b}"));
            Ok(answer)
        }
    }
}

/// The program that the window shows, in a restricted process that stays there:
/// after a change, it does not read everything again.
#[cfg(feature = "window")]
struct Kept {
    /// The files, with the time of their last change.
    files: Vec<(PathBuf, Option<std::time::SystemTime>)>,
    /// Size of all that it received.
    size: usize,
    warning: Option<String>,
    worker: sandbox::Worker,
}

#[cfg(feature = "window")]
impl Kept {
    fn files(options: &Options) -> Vec<(PathBuf, Option<std::time::SystemTime>)> {
        let time = |f: &PathBuf| std::fs::metadata(f).and_then(|m| m.modified()).ok();
        options.file.iter().chain(&options.symbols).chain(&options.signatures).map(|f| (f.clone(), time(f))).collect()
    }

    /// Reads a program, or only what a new project changes in the same one.
    fn ask(kept: &mut Option<Kept>, options: &mut Options) -> Result<commands::Answer, String> {
        let files = Kept::files(options);
        if let (Some(mut k), Some(text)) = (kept.take().filter(|k| k.files == files), &options.project_text) {
            let answer = k.worker.ask(text.clone().into_bytes(), &options.limits(k.size));
            if options.watch.stop.load(Ordering::Relaxed) {
                // The next change can still use it.
                *kept = Some(k).filter(|k| k.worker.is_late());
                return Err("stopped".into());
            }
            if let Ok(answer) = answer {
                let answer = read_answer(&answer, k.warning.clone());
                *kept = Some(k);
                return answer;
            }
            // It lacked memory, maybe because of what it kept: starts afresh.
        }
        let (input, warning) = gather(options)?;
        let (size, limits) = (input.len(), options.limits(input.len()));
        let mut worker = sandbox::Worker::start(&options.request, &limits)?;
        let answer = read_answer(&worker.ask(input, &limits)?, warning.clone())?;
        *kept = Some(Kept { files, size, warning, worker });
        Ok(answer)
    }
}

/// Shows the window. Errors go to the console when there is one.
#[cfg(feature = "window")]
fn open_window(options: Result<Options, String>) -> ExitCode {
    let shown = options.and_then(|options| {
        let first = options.file.clone();
        let start = first.clone().map(|program| (program, options.project.clone()));
        let with = move |asked: &window::Asked, request: Vec<String>, watch| {
            let mut options = options.clone();
            // These only belong to the first program.
            options.symbols = asked.symbols.clone().or(options.symbols.filter(|_| first.as_ref() == Some(&asked.program)));
            options.signatures.extend(asked.signatures.iter().cloned());
            options.inside = options.inside.filter(|_| first.as_ref() == Some(&asked.program));
            options.project = None;
            options.project_text = asked.project.as_ref().map(|p| p.write());
            options.request = request;
            options.file = Some(asked.program.clone());
            options.watch = watch;
            options
        };
        let kept = std::sync::Mutex::new(None);
        let asker = window::Asker {
            open: Box::new({
                let with = with.clone();
                move |asked, watch| {
                    let mut kept = kept.lock().unwrap_or_else(|e| e.into_inner());
                    let answer = Kept::ask(&mut kept, &mut with(asked, vec!["view".to_string()], watch))?;
                    drop(kept);
                    let warnings = answer.warning.unwrap_or_default().lines().map(printable).collect();
                    Ok((view::View::decode(&answer.data)?, warnings))
                }
            }),
            export: Box::new(move |asked, command, folder, watch| {
                let answer = ask(&mut with(asked, command, watch))?;
                save(folder, &answer.files, true)?;
                Ok(printable(answer.text.trim()))
            }),
        };
        window::run(start, asker)
    });
    match shown {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("bgh: {}", printable(&e));
            ExitCode::FAILURE
        }
    }
}

/// Shows in the console how far the analysis is, when it takes long.
fn show_progress(watch: &sandbox::Watch, end: std::sync::mpsc::Receiver<()>) {
    /// Shorter ones need nothing.
    const PATIENCE: Duration = Duration::from_secs(3);
    let start = Instant::now();
    let mut shown = false;
    while end.recv_timeout(Duration::from_millis(500)) == Err(RecvTimeoutError::Timeout) {
        if start.elapsed() >= PATIENCE {
            shown = true;
            eprint!("\rReading, {} %, {} s ", watch.percent.load(Ordering::Relaxed), start.elapsed().as_secs());
        }
    }
    if shown {
        // Old consoles of Windows do not know how to clear a line.
        eprint!("\r{:40}\r", "");
    }
}

fn run(mut options: Options) -> Result<(), String> {
    let (over, end) = std::sync::mpsc::channel();
    let watch = options.watch.clone();
    let shows = std::io::stderr().is_terminal().then(|| std::thread::spawn(move || show_progress(&watch, end)));
    let answer = ask(&mut options);
    drop(over);
    drop(shows.map(|s| s.join()));
    let answer = answer?;
    if let Some(w) = answer.warning {
        for line in w.lines() {
            eprintln!("bgh: {}", printable(line));
        }
    }
    if let (Some(file), false) = (&options.project, options.decisions.is_empty()) {
        return replace(file, &answer.data);
    }
    match &options.out {
        Some(file) if !answer.data.is_empty() => {
            if file.exists() && !options.force {
                return Err(format!("{} already exists. Use --force to replace it", file.display()));
            }
            std::fs::write(file, &answer.data).map_err(|e| format!("cannot write {}: {e}", file.display()))?;
            print(&printable(&answer.text));
        }
        Some(dir) => {
            save(dir, &answer.files, options.force)?;
            print(&printable(&answer.text));
        }
        None if answer.files.is_empty() || options.request.iter().any(|a| a == "--json") => print(&printable(&answer.text)),
        None => {
            for (_, text) in answer.files.iter().filter(|f| ![commands::REPORT, commands::FORMS].contains(&f.0.as_str())) {
                print(&printable(text));
            }
        }
    }
    Ok(())
}

/// Writes a file whole, or leaves the old one as it is.
fn replace(file: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut other = file.as_os_str().to_owned();
    other.push(".new");
    let failed = |e| format!("cannot write {}: {e}", file.display());
    std::fs::write(&other, bytes).map_err(failed)?;
    std::fs::rename(&other, file).map_err(failed)
}

/// Whether a file has a name that an export can have.
fn is_ours(name: &str) -> bool {
    commands::FILES.contains(&name) || bundle::FILES.contains(&name) || bundle::is_part(name)
}

fn save(dir: &Path, files: &[(String, String)], force: bool) -> Result<(), String> {
    // The answer comes from the restricted process, so its names are not trusted.
    if let Some((name, _)) = files.iter().find(|(n, _)| !is_ours(n)) {
        return Err(format!("the analysis process answered with an unexpected file name: {name}"));
    }
    // Parts of an older bundle would be taken for parts of this one.
    let old = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|f| f.file_name().to_string_lossy().into_owned());
    if let Some(name) = old.into_iter().find(|o| bundle::is_part(o) && files.iter().all(|f| f.0 != *o)) {
        return Err(format!("{} belongs to another export. Remove it, or choose another folder", dir.join(name).display()));
    }
    if !force {
        if let Some((name, _)) = files.iter().find(|(n, _)| dir.join(n).exists()) {
            return Err(format!("{} already exists. Use --force to replace it", dir.join(name).display()));
        }
    }
    let failed = |e| format!("cannot write into {}: {e}", dir.display());
    std::fs::create_dir_all(dir).map_err(failed)?;
    for (name, text) in files {
        std::fs::write(dir.join(name), text).map_err(failed)?;
    }
    Ok(())
}

/// Names come from the file under study, so they must not control the terminal.
fn printable(text: &str) -> String {
    text.chars().map(|c| if c.is_control() && c != '\n' && c != '\t' { '?' } else { c }).collect()
}

/// Ignores a reader that closed early, as in `bgh functions FILE | head`.
fn print(text: &str) {
    drop(std::io::stdout().lock().write_all(text.as_bytes()));
}
