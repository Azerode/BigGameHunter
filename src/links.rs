//! Commands that go from the C to the machine code and back: instructions under
//! each line, calls, and search.

use crate::commands::{json, text, Answer, Request};
use crate::json::Json;
use crate::view::{Finding, ShownCall, ShownData, ShownFunction, ShownGroup, ShownInsn, View};
use bgh::decompile::{decompile, Called, Decompiler, Known, Link, Output, SourceFile, Summary};
use bgh::features::subject::Subject;
use bgh::features::triggers::Trigger;
use bgh::features::{texts, traces, users};
use bgh::model::{Function, Program};
use bgh::outline::Line;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// Programs with more instructions are read again after each change: what is known
/// about them takes too much memory to stay there.
const MOST_KEPT: usize = 2_000_000;

/// Everything the window shows. With it, what the project says and nothing can
/// use, and what can serve again after a change.
pub fn view(program: &Program, decompiler: Decompiler, summary: String) -> (View, Vec<String>, Option<Known>) {
    let mut output = decompiler.write();
    let subject = Subject::native(program, &decompiler, &output);
    let features = bgh::features::features(&subject);
    let triggers = bgh::features::triggers::triggers(program, &decompiler, &output);
    let forms = bgh::features::forms::windows(program, &triggers).map(|w| w.pages()).unwrap_or_default();
    let triggers = shown_triggers(triggers);
    let behaviours = findings(&subject);
    drop(subject);
    // It holds most of the memory.
    let instructions: usize = program.functions.values().map(|f| f.code.len()).sum();
    let known = (instructions <= MOST_KEPT).then(|| decompiler.into_known());
    let mut found = Vec::new();
    strings(program, &output, "", &mut found);
    let shown = |found: Vec<Found>| found.into_iter().map(|f| ShownData { addr: f.address.unwrap_or(0), text: f.text, users: f.users }).collect();
    let strings = shown(found);
    let mut found = Vec::new();
    names(program, &output, "", &mut found);
    found.retain(|f| f.kind == "variable");
    let variables = shown(found);
    let own: BTreeSet<u64> = program.own_functions().map(|f| f.addr).collect();
    let mut file = |name: &str| output.files.iter().position(|f| f.name == name).map(|i| output.files.swap_remove(i));
    let (source, header) = (file("program.c"), file("program.h"));
    let (source, links) = source.map(|f| (f.text, f.links)).unwrap_or_default();
    let places = places(&source, &links, &output.functions);
    let functions = program.functions.values().map(|f| ShownFunction {
        addr: f.addr,
        name: f.name.clone(),
        found: f.found.describe().to_string(),
        own: own.contains(&f.addr),
        lines: places.get(&f.addr).copied().unwrap_or_default(),
        code: f.code.iter().map(|(a, i)| insn(program, f, *a, i)).collect(),
    });
    let groups = bgh::classes::groups::groups(program).into_iter();
    let view = View {
        program: program.project.program,
        managed: false,
        summary,
        functions: functions.collect(),
        source,
        header: header.map(|f| f.text).unwrap_or_default(),
        links: links.into_iter().map(|l| (l.line - 1, l.addresses)).collect(),
        strings,
        variables,
        calls: output.calls.into_iter().map(|c| ShownCall { from: c.from, site: c.site, name: c.name, to: c.to }).collect(),
        items: Vec::new(),
        locals: Vec::new(),
        features,
        triggers,
        behaviours,
        forms,
        classes: bgh::classes::text::pages(program),
        groups: groups.map(|g| ShownGroup { about: g.about.unwrap_or_else(|| g.name.clone()), name: g.name, short: g.short, lines: (0, 0), members: g.members }).collect(),
    };
    (view, output.refused, known)
}

/// Triggers as the window shows them.
pub fn shown_triggers(all: Vec<Trigger>) -> Vec<Finding> {
    let shown = all.into_iter().map(|t| Finding {
        id: t.id,
        group: t.group,
        title: t.title,
        note: String::new(),
        places: t.answers.iter().map(|a| (a.function, a.at)).collect(),
    });
    shown.collect()
}

/// Behaviours, traces and hidden texts, one after the other.
pub fn findings(subject: &Subject) -> Vec<Finding> {
    let mut out = Vec::new();
    for b in bgh::features::behaviours::behaviours(subject) {
        let mut evidence: BTreeMap<String, BTreeSet<(u64, u64)>> = BTreeMap::new();
        for e in b.places.into_iter().flat_map(|p| p.evidence) {
            evidence.entry(e.text).or_default().insert((e.function, e.at));
        }
        for (title, places) in evidence {
            out.push(Finding { id: b.id.clone(), group: b.title.clone(), title, note: b.why.clone(), places: places.into_iter().collect() });
        }
    }
    for t in traces::traces(subject) {
        let group = traces::KINDS.iter().find(|k| k.0 == t.kind).map_or("", |k| k.1);
        let note = if t.made { "This text is not visible in the file" } else { "" };
        out.push(Finding { id: t.kind.into(), group: group.into(), title: one_line(&t.value), note: note.into(), places: t.places.into_iter().collect() });
    }
    for h in subject.own_hidden() {
        out.push(Finding {
            id: "text".into(),
            group: "Texts made by the code".into(),
            title: one_line(&h.text),
            note: "This text is not visible in the file: the code decrypts it or puts it together".into(),
            places: vec![(h.function, h.at)],
        });
    }
    out
}

fn insn(program: &Program, f: &Function, addr: u64, i: &bgh::x64::Insn) -> ShownInsn {
    let target = i.target().filter(|t| *t != f.addr && !f.code.contains_key(t));
    let known = target.and_then(|t| program.functions.get(&t));
    let note = known.map(|f| format!("  ; {}", f.name)).unwrap_or_default();
    ShownInsn { addr, text: format!("{}{note}", f.written(addr, i)), target: known.map(|f| f.addr) }
}

/// First line and number of lines of each function, with its comments.
fn places(source: &str, links: &[Link], functions: &[Summary]) -> BTreeMap<u64, (usize, usize)> {
    let lines: Vec<&str> = source.lines().collect();
    let starts: BTreeSet<u64> = functions.iter().map(|f| f.addr).collect();
    let mut out = BTreeMap::new();
    let mut add = |addr: u64, at: usize| {
        let first = lines[..at].iter().rposition(|l| l.is_empty()).map_or(0, |i| i + 1);
        // The declarations of a function end with an empty line too.
        let end = (at..lines.len()).find(|&i| lines[i] == "}" || lines[i].starts_with("//") && lines.get(i + 1).is_none_or(|l| l.is_empty()));
        out.insert(addr, (first, end.unwrap_or(lines.len() - 1) + 1 - first));
    };
    for l in links {
        if let ([a], line) = (&l.addresses[..], l.line - 1) {
            if starts.contains(a) && !lines[line].starts_with(' ') {
                add(*a, line);
            }
        }
    }
    // The others only have a comment that says why.
    let missing: BTreeMap<String, u64> = functions.iter().filter(|f| f.level == "L0").map(|f| (format!("// {}, at 0x{:x}", f.name, f.addr), f.addr)).collect();
    for (i, line) in lines.iter().enumerate().filter(|_| !missing.is_empty()) {
        if let Some(&a) = missing.get(*line) {
            add(a, i);
        }
    }
    out
}

/// Longest part of a string or line that is shown.
const LONGEST: usize = 160;

/// The function that contains an instruction.
fn owner(program: &Program, addr: u64) -> Option<&Function> {
    let before = program.functions.range(..=addr).rev().take(8).map(|f| f.1);
    before.into_iter().find(|f| f.code.contains_key(&addr)).or_else(|| program.functions.values().find(|f| f.code.contains_key(&addr)))
}

/// The C with the machine code of each line under it.
pub fn with_code(program: &Program, file: &SourceFile) -> String {
    let links: BTreeMap<usize, &Link> = file.links.iter().map(|l| (l.line, l)).collect();
    let mut out = String::with_capacity(file.text.len() * 2);
    for (i, line) in file.text.lines().enumerate() {
        let _ = writeln!(out, "{line}");
        let Some(link) = links.get(&(i + 1)) else { continue };
        // The start of a function says nothing more than its address.
        if !line.starts_with(' ') {
            continue;
        }
        let pad: String = line.chars().take_while(|c| *c == ' ').collect();
        for a in &link.addresses {
            if let Some(insn) = owner(program, *a).and_then(|f| f.code.get(a)) {
                let _ = writeln!(out, "{pad}//   0x{a:x}  {insn}");
            }
        }
    }
    out
}

fn list<'a>(calls: &BTreeMap<u64, Vec<&'a Called>>, function: u64) -> Vec<&'a Called> {
    calls.get(&function).cloned().unwrap_or_default()
}

pub fn calls(program: &Program, chosen: Option<&Function>, options: &Request) -> Answer {
    // Any function can call the chosen one, so the whole program is needed.
    let output = decompile(program, None);
    let shown: Vec<&Function> = match chosen {
        Some(f) => vec![f],
        None => program.own_functions().collect(),
    };
    let shown: Vec<(u64, &str)> = shown.into_iter().map(|f| (f.addr, f.name.as_str())).collect();
    let name = |a: u64| program.functions.get(&a).map_or(String::new(), |f| f.name.clone());
    list_calls(&output, &shown, &name, options)
}

/// The calls of some functions, given by address and name.
pub fn list_calls(output: &Output, shown: &[(u64, &str)], name: &dyn Fn(u64) -> String, options: &Request) -> Answer {
    let mut from: BTreeMap<u64, Vec<&Called>> = BTreeMap::new();
    let mut to: BTreeMap<u64, Vec<&Called>> = BTreeMap::new();
    for c in &output.calls {
        from.entry(c.from).or_default().push(c);
        if let Some(t) = c.to {
            to.entry(t).or_default().push(c);
        }
    }
    if options.json {
        return json(Json::list(shown, |(addr, own)| {
            let calls = Json::list(list(&from, *addr), |c| {
                let mut fields = vec![("name", Json::text(&c.name)), ("site", Json::address(c.site))];
                fields.extend(c.to.map(|t| ("address", Json::address(t))));
                Json::Object(fields)
            });
            let callers = Json::list(list(&to, *addr), |c| {
                Json::Object(vec![("name", Json::text(name(c.from))), ("site", Json::address(c.site)), ("address", Json::address(c.from))])
            });
            Json::Object(vec![("name", Json::text(*own)), ("address", Json::address(*addr)), ("calls", calls), ("called_by", callers)])
        }));
    }
    let mut out = String::new();
    for (addr, own) in shown {
        let _ = writeln!(out, "{own}, at 0x{addr:x}");
        // One line for each name, with every place.
        let mut write = |title: &str, items: Vec<(String, u64)>| {
            let mut sites: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for (name, site) in items {
                sites.entry(name).or_default().push(format!("0x{site:x}"));
            }
            for (name, sites) in sites {
                let _ = writeln!(out, "  {title:<10} {name} at {}", sites.join(", "));
            }
        };
        write("calls", list(&from, *addr).into_iter().map(|c| (c.name.clone(), c.site)).collect());
        write("called by", list(&to, *addr).into_iter().map(|c| (name(c.from), c.site)).collect());
        out.push('\n');
    }
    text(out)
}

/// Something that contains the text.
#[derive(Default)]
pub struct Found {
    pub kind: &'static str,
    pub address: Option<u64>,
    pub text: String,
    /// Functions that use it, or the one that contains it.
    pub functions: Vec<String>,
    /// The same, by address, for data.
    pub users: Vec<u64>,
    pub line: Option<usize>,
}

pub fn search(program: &Program, chosen: Option<&Function>, options: &Request) -> Answer {
    let wanted = options.text.to_lowercase();
    if wanted.is_empty() {
        return Answer { error: Some("which text?".into()), ..Answer::default() };
    }
    let only = chosen.map(|f| BTreeSet::from([f.addr]));
    let decompiler = Decompiler::new(program, only.as_ref());
    let output = decompiler.write();
    let mut found = Vec::new();
    if chosen.is_none() {
        let windows = crate::commands::windows(program, &decompiler, &output);
        names(program, &output, &wanted, &mut found);
        strings(program, &output, &wanted, &mut found);
        forms("class", &bgh::classes::text::pages(program), &wanted, &|a| program.functions.get(&a).map(|f| f.name.clone()), &mut found);
        forms("form", &windows.map(|w| w.pages()).unwrap_or_default(), &wanted, &|a| program.functions.get(&a).map(|f| f.name.clone()), &mut found);
    }
    lines(program, chosen, &output, &wanted, &mut found);
    show_found(found, options)
}

pub fn show_found(found: Vec<Found>, options: &Request) -> Answer {
    if options.json {
        return json(Json::list(found, |f| {
            let mut fields = vec![("kind", Json::text(f.kind)), ("text", Json::text(f.text))];
            fields.extend(f.address.map(|a| ("address", Json::address(a))));
            fields.extend(f.line.map(|l| ("line", Json::Number(l as u64))));
            fields.push(("functions", Json::list(f.functions, Json::text)));
            Json::Object(fields)
        }));
    }
    let mut out = String::new();
    for f in &found {
        let address = f.address.map_or(String::new(), |a| format!("0x{a:x}"));
        let place = match (f.line, &f.functions[..]) {
            (Some(l), [name, ..]) => format!("  (line {l}, in {name})"),
            (_, []) => String::new(),
            (_, names) => format!("  (used by {})", names.join(", ")),
        };
        let _ = writeln!(out, "{:<9} {address:<14} {}{place}", f.kind, f.text);
    }
    if found.is_empty() {
        let _ = writeln!(out, "nothing contains `{}`", options.text);
    }
    text(out)
}

/// Lines of the windows or of the classes that the program describes.
pub fn forms(kind: &'static str, pages: &[(String, Vec<Line>)], wanted: &str, name: &dyn Fn(u64) -> Option<String>, found: &mut Vec<Found>) {
    for (title, lines) in pages {
        for l in lines.iter().filter(|l| l.text.to_lowercase().contains(wanted)) {
            let functions = l.function.and_then(name).into_iter().collect();
            found.push(Found { kind, address: None, text: format!("{title}: {}", l.text.trim()), functions, users: Vec::new(), line: None });
        }
    }
}

fn named(program: &Program, functions: &[u64]) -> Vec<String> {
    functions.iter().filter_map(|a| Some(program.functions.get(a)?.name.clone())).collect()
}

fn names(program: &Program, output: &Output, wanted: &str, found: &mut Vec<Found>) {
    let matches = |name: &str| name.to_lowercase().contains(wanted);
    let mut callers: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for c in output.calls.iter().filter(|c| matches(&c.name)) {
        let from = program.functions.get(&c.from).map(|f| f.name.clone());
        callers.entry(&c.name).or_default().extend(from);
    }
    let own: BTreeSet<u64> = program.own_functions().map(|f| f.addr).collect();
    for f in program.functions.values().filter(|f| own.contains(&f.addr) && matches(&f.name)) {
        let functions = callers.remove(f.name.as_str()).unwrap_or_default().into_iter().collect();
        found.push(Found { kind: "function", address: Some(f.addr), text: f.name.clone(), functions, users: Vec::new(), line: None });
    }
    for (name, functions) in callers {
        found.push(Found { kind: "library", address: None, text: name.to_string(), functions: functions.into_iter().collect(), users: Vec::new(), line: None });
    }
    let placed = |a: &u64| program.image.section_at(*a).is_some_and(|s| !s.exec);
    for (addr, (name, size)) in program.objects.iter().filter(|o| placed(o.0) && matches(&o.1 .0)) {
        let users = users(&output.uses, *addr, addr.saturating_add(*size.max(&1)));
        found.push(Found { kind: "variable", address: Some(*addr), text: name.clone(), functions: named(program, &users), users, line: None });
    }
}

/// Printable texts of the data that contain another one.
fn strings(program: &Program, output: &Output, wanted: &str, found: &mut Vec<Found>) {
    for (from, to, text) in texts(&program.image).into_iter().filter(|t| t.2.to_lowercase().contains(wanted)) {
        let users = users(&output.uses, from, to);
        found.push(Found { kind: "string", address: Some(from), text: shorten(&format!("{text:?}")), functions: named(program, &users), users, line: None });
    }
}

/// `bgh features`: groups of functions and why they are there.
pub fn features(subject: &Subject, chosen: Option<u64>, options: &Request) -> Answer {
    let mut groups = bgh::features::features(subject);
    if let Some(f) = chosen {
        groups.iter_mut().for_each(|g| g.members.retain(|m| m.addr == f));
        groups.retain(|g| !g.members.is_empty());
    }
    let name = |a: u64| subject.name(a);
    if options.json {
        return json(Json::list(&groups, |g| {
            let members = Json::list(&g.members, |m| {
                let evidence = Json::list(&m.evidence, Json::text);
                Json::Object(vec![("name", Json::text(name(m.addr))), ("address", Json::address(m.addr)), ("deduced", Json::Bool(m.deduced)), ("evidence", evidence)])
            });
            Json::Object(vec![("id", Json::text(&g.id)), ("title", Json::text(&g.title)), ("functions", members)])
        }));
    }
    let mut out = String::new();
    for g in &groups {
        let _ = writeln!(out, "{} ({}), {} functions", g.title, g.id, g.members.len());
        for m in &g.members {
            let _ = writeln!(out, "  0x{:<12x} {}", m.addr, name(m.addr));
            for e in &m.evidence {
                let _ = writeln!(out, "  {:14} {e}", "");
            }
        }
        out.push('\n');
    }
    if groups.is_empty() {
        out.push_str("no known feature was found\n");
    }
    text(out)
}

/// `bgh triggers`: menus, buttons and others, and the code that they run.
pub fn triggers<'a>(found: &[Trigger], name: &dyn Fn(u64) -> &'a str, options: &Request) -> Answer {
    if options.json {
        return json(Json::list(found, |t| {
            let answers = Json::list(&t.answers, |a| {
                let calls = Json::list(&a.calls, |c| Json::Object(vec![("name", Json::text(name(*c))), ("address", Json::address(*c))]));
                Json::Object(vec![("function", Json::text(name(a.function))), ("address", Json::address(a.at)), ("calls", calls)])
            });
            Json::Object(vec![("id", Json::text(&t.id)), ("group", Json::text(&t.group)), ("title", Json::text(&t.title)), ("answers", answers)])
        }));
    }
    let mut out = String::new();
    let mut group = "";
    for t in found {
        if t.group != group {
            let _ = writeln!(out, "{}{}", if out.is_empty() { "" } else { "\n" }, t.group);
            group = &t.group;
        }
        let _ = writeln!(out, "  {:24} {}", t.id, t.title);
        for a in &t.answers {
            let calls: Vec<&str> = a.calls.iter().filter(|c| **c != a.function).map(|c| name(*c)).collect();
            let calls = if calls.is_empty() { String::new() } else { format!(", calls {}", calls.join(", ")) };
            let _ = writeln!(out, "  {:24}   0x{:x} in {}{calls}", "", a.at, name(a.function));
        }
        if t.answers.is_empty() {
            let _ = writeln!(out, "  {:24}   no code was found for it", "");
        }
    }
    if found.is_empty() {
        out.push_str("no menu, button or exported function was found\n");
    }
    text(out)
}

/// `bgh behaviours`: what matters when a program may be harmful.
pub fn behaviours(subject: &Subject, options: &Request) -> Answer {
    let found = bgh::features::behaviours::behaviours(subject);
    let traces = traces::traces(subject);
    let hidden: Vec<_> = subject.own_hidden().collect();
    let name = |a: u64| subject.name(a);
    if options.json {
        let place = |function: u64, at: u64| vec![("function", Json::text(name(function))), ("address", Json::address(at))];
        let found = Json::list(&found, |b| {
            let places = Json::list(&b.places, |p| {
                let evidence = Json::list(&p.evidence, |e| {
                    let mut fields = place(e.function, e.at);
                    fields.push(("text", Json::text(&e.text)));
                    Json::Object(fields)
                });
                Json::Object(place(p.function, p.function).into_iter().chain([("evidence", evidence)]).collect())
            });
            Json::Object(vec![("id", Json::text(&b.id)), ("title", Json::text(&b.title)), ("why", Json::text(&b.why)), ("places", places)])
        });
        let traces = Json::list(&traces, |t| {
            let places = Json::list(&t.places, |p| Json::Object(place(p.0, p.1)));
            Json::Object(vec![("kind", Json::text(t.kind)), ("value", Json::text(&t.value)), ("in_file", Json::Bool(!t.made)), ("places", places)])
        });
        let texts = Json::list(&hidden, |h| {
            let mut fields = vec![("text", Json::text(&h.text))];
            fields.extend(place(h.function, h.at));
            fields.extend(h.by.map(|b| ("made_by", Json::text(name(b)))));
            Json::Object(fields)
        });
        return json(Json::Object(vec![("behaviours", found), ("traces", traces), ("texts", texts)]));
    }
    let mut out = String::new();
    for b in &found {
        let _ = writeln!(out, "{} ({})\n  {}", b.title, b.id, b.why);
        for p in &b.places {
            let _ = writeln!(out, "  0x{:<12x} {}", p.function, name(p.function));
            for e in &p.evidence {
                let other = if e.function == p.function { String::new() } else { format!(", in {}", name(e.function)) };
                let _ = writeln!(out, "    0x{:<12x} {}{other}", e.at, e.text);
            }
        }
        out.push('\n');
    }
    if found.is_empty() {
        out.push_str("No behaviour of the list was found. That does not mean that the program is safe.\n\n");
    } else {
        out.push_str("Honest programs do these things too. This is a list of places to read, not a verdict.\n\n");
    }
    for (kind, title) in traces::KINDS {
        let mut first = true;
        for t in traces.iter().filter(|t| t.kind == *kind) {
            if std::mem::take(&mut first) {
                let _ = writeln!(out, "{title}");
            }
            let _ = writeln!(out, "  {}{}", one_line(&t.value), who(t, &name));
        }
        if !first {
            out.push('\n');
        }
    }
    if !hidden.is_empty() {
        out.push_str("Texts that the code decrypts or puts together\n");
    }
    for h in hidden {
        let by = h.by.map(|b| format!(", made by {}", name(b))).unwrap_or_default();
        let _ = writeln!(out, "  {}\n    0x{:x} in {}{by}", one_line(&h.text), h.at, name(h.function));
    }
    text(out)
}

/// The functions that use a trace, in a few words.
fn who<'a>(t: &traces::Trace, name: &dyn Fn(u64) -> &'a str) -> String {
    let functions: BTreeSet<&str> = t.places.iter().map(|p| name(p.0)).collect();
    let shown: Vec<&str> = functions.iter().take(3).copied().collect();
    let more = if functions.len() > 3 { " and others" } else { "" };
    let made = if t.made { ", not visible in the file" } else { "" };
    match shown.is_empty() {
        true => format!("   (no code was found that uses it{made})"),
        false => format!("   ({}{more}{made})", shown.join(", ")),
    }
}

/// A text of the program, safe to show on one line.
fn one_line(text: &str) -> String {
    let quoted = format!("{:?}", shorten(text));
    quoted[1..quoted.len() - 1].replace("\\\\", "\\").replace("\\\"", "\"")
}

fn lines(program: &Program, chosen: Option<&Function>, output: &Output, wanted: &str, found: &mut Vec<Found>) {
    for file in &output.files {
        let links: BTreeMap<usize, &Link> = file.links.iter().map(|l| (l.line, l)).collect();
        for (i, line) in file.text.lines().enumerate() {
            let Some(link) = links.get(&(i + 1)).filter(|_| line.starts_with(' ') && line.to_lowercase().contains(wanted)) else { continue };
            let function = owner(program, link.addresses[0]);
            if chosen.is_some_and(|c| function.is_some_and(|f| f.addr != c.addr)) {
                continue;
            }
            found.push(Found {
                kind: "line",
                address: link.addresses.first().copied(),
                text: shorten(line.trim()),
                functions: function.map(|f| f.name.clone()).into_iter().collect(),
                users: Vec::new(),
                line: Some(i + 1),
            });
        }
    }
}

pub fn shorten(text: &str) -> String {
    match text.char_indices().nth(LONGEST) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text.to_string(),
    }
}

#[cfg(test)]
pub mod tests;
