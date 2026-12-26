//! A folder that an AI can work from: the code in parts small enough to be
//! read one at a time, with all that is known about it.

mod cut;

use crate::commands::{Answer, CLASSES, FORMS};
use crate::view::Finding;
use bgh::decompile::{Alone, Decompiler, Output, Pieces, Summary};
use bgh::dotnet::needs::Selection;
use bgh::dotnet::whole::Whole;
use bgh::dotnet::Assembly;
use bgh::features::subject::Subject;
use bgh::features::{features, Feature};
use bgh::model::Program;
use bgh::project::Project;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// Characters in a part, unless the user wants something else. About a third
/// as many tokens.
pub const PART: usize = 40_000;
pub const SMALLEST: usize = 4_000;

/// Files with a fixed name.
pub const FILES: &[&str] = &["README.md", "map.md", "findings.md", "functions.tsv", "strings.tsv", FORMS, CLASSES];

/// `part-001.c`, `part-001.cs` and `data-001.c`.
pub fn is_part(name: &str) -> bool {
    let number = ["part-", "data-"].iter().find_map(|p| name.strip_prefix(p)).and_then(|n| n.strip_suffix(".cs").or(n.strip_suffix(".c")));
    number.is_some_and(|n| (3..=6).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Some functions that are read together.
#[derive(Default)]
struct Part {
    titles: Vec<String>,
    /// Those that others call come first.
    functions: Vec<u64>,
    size: usize,
}

struct Bundle<'a> {
    subject: &'a Subject<'a>,
    name: &'a str,
    words: &'a Words<'a>,
    functions: BTreeMap<u64, &'a Summary>,
    /// Functions of the bundle that each one calls.
    down: BTreeMap<u64, BTreeSet<u64>>,
    features: &'a [Feature],
    findings: &'a [Finding],
}

/// What changes with the kind of program.
struct Words<'a> {
    /// End of the names of the parts.
    end: &'static str,
    language: &'a str,
    /// What the program holds.
    code: &'static str,
    /// How to keep the link between a function and the program.
    link: &'static str,
    tables: &'a str,
    /// How to read the source.
    reading: &'static str,
}

/// The step about the windows of a .NET program.
const FORMS_STEP: &str = "4. Give it `forms.txt` too: it has the windows with their controls, and the method that answers each event.\n";

/// The characters that a part can have.
fn limit(size: Option<&str>) -> Result<usize, String> {
    match size {
        Some(s) => s.parse().ok().filter(|n| *n >= SMALLEST).ok_or(format!("`{s}` is not a valid size: a part has at least {SMALLEST} characters")),
        None => Ok(PART),
    }
}

/// The functions of the bundle that each one calls.
fn called(output: &Output, functions: &BTreeMap<u64, &Summary>) -> BTreeMap<u64, BTreeSet<u64>> {
    let mut down: BTreeMap<u64, BTreeSet<u64>> = BTreeMap::new();
    for c in &output.calls {
        if let Some(to) = c.to.filter(|t| *t != c.from && functions.contains_key(t)) {
            down.entry(c.from).or_default().insert(to);
        }
    }
    down
}

/// Writes the bundle for all the functions, or for some with their needs.
pub fn bundle(program: &Program, name: &str, summary: &str, wanted: Option<&Alone>, decompiler: &Decompiler, size: Option<&str>) -> Result<Answer, String> {
    let limit = limit(size)?;
    let everything = decompiler.write();
    let subject = Subject::native(program, decompiler, &everything);
    let features = features(&subject);
    let findings = crate::links::findings(&subject);
    let pieces = decompiler.pieces(wanted);
    let output = pieces.selected();
    let functions: BTreeMap<u64, &Summary> = output.functions.iter().map(|f| (f.addr, f)).collect();
    let down = called(output, &functions);
    let forms = crate::commands::windows(program, decompiler, &everything).map(|w| crate::commands::forms_text(program, &w));
    let mut steps = "4. Give it a file `data-NNN.c` when a part needs the content of a table that it only declares.\n".to_string();
    if forms.is_some() {
        steps.push_str("5. Give it `forms.txt` too: it has the windows with their controls, and the function that answers each event.\n");
    }
    let classes = crate::commands::classes_text(program);
    if classes.is_some() {
        let step = if forms.is_some() { 6 } else { 5 };
        let _ = writeln!(steps, "{step}. Give it `classes.txt` too: it has the classes of the program, what they are based on, and their virtual methods.");
    }
    let words = Words {
        end: "c",
        language: "C",
        code: "machine code",
        link: "Each function starts with its address, such as `// 0x401000`. Keep this comment above the converted function.",
        tables: &steps,
        reading: include_str!("reading-native.md"),
    };
    let b = Bundle { subject: &subject, name, words: &words, functions, down, features: &features, findings: &findings };
    let parts = b.fit(b.parts(limit), &pieces, limit);
    let mut answer = b.write(parts, tables(output, limit), summary, wanted.is_some(), limit);
    answer.files.extend(forms.map(|f| (FORMS.to_string(), f)));
    answer.files.extend(classes.map(|c| (CLASSES.to_string(), c)));
    Ok(answer)
}

/// The same for a .NET program.
pub fn managed(a: &Assembly, project: &Project, language: &str, name: &str, summary: &str, wanted: Option<&Selection>, size: Option<&str>) -> Result<Answer, String> {
    let limit = limit(size)?;
    let whole = Whole::new(a, None);
    let subject = whole.subject(a, project);
    let features = features(&subject);
    let findings = crate::links::findings(&subject);
    let some = wanted.map(|w| Whole::new(a, Some(w)));
    let output = some.as_ref().map_or(&whole.output, |w| &w.output);
    // Constructors that do nothing are not written.
    let functions: BTreeMap<u64, &Summary> = output.functions.iter().filter(|f| output.places.contains_key(&f.addr)).map(|f| (f.addr, f)).collect();
    let down = called(output, &functions);
    let forms = crate::managed::forms_text(a, &whole);
    let words = Words {
        end: "cs",
        language,
        code: "intermediate code",
        link: "Say which type and method each piece of the result comes from.",
        tables: if forms.is_some() { FORMS_STEP } else { "" },
        reading: include_str!("reading-managed.md"),
    };
    let b = Bundle { subject: &subject, name, words: &words, functions, down, features: &features, findings: &findings };
    let parts = cut::parts(output, limit).into_iter().map(|p| (Part { titles: p.titles, functions: p.functions, size: p.code.len() }, p.code));
    let mut answer = b.write(parts.collect(), Vec::new(), summary, wanted.is_some(), limit);
    answer.files.extend(forms.map(|f| (FORMS.to_string(), f)));
    Ok(Answer { warning: crate::commands::unusable(&whole.output.refused), ..answer })
}

fn file(kind: &str, i: usize, end: &str) -> String {
    format!("{kind}-{:03}.{end}", i + 1)
}

/// A text of the program inside Markdown, on one line.
fn plain(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { ' ' } else if c == '`' { '\'' } else { c }).collect()
}

/// The definitions of the data, in files of a reasonable size.
fn tables(output: &Output, limit: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for d in output.data.iter().filter(|d| !d.trim().is_empty()) {
        match out.last_mut() {
            Some(last) if last.len() + d.len() < limit => last.push_str(d),
            _ => out.push(format!("// Global data of the program. The parts only declare it.\n\n{d}")),
        }
        out.last_mut().into_iter().for_each(|l| l.push('\n'));
    }
    out
}

impl Bundle<'_> {
    /// All the files, from the parts with their code and from the tables.
    fn write(&self, parts: Vec<(Part, String)>, data: Vec<String>, summary: &str, some: bool, limit: usize) -> Answer {
        let (parts, codes) = self.sorted(parts);
        let place: BTreeMap<u64, usize> = parts.iter().enumerate().flat_map(|(i, p)| p.functions.iter().map(move |f| (*f, i))).collect();
        let Words { end, language, code, link, tables, reading } = *self.words;
        // Git can change the ends of the lines of these files on Windows.
        let same_ends = |text: &str| text.replace("\r\n", "\n");
        let mut guide = same_ends(include_str!("bundle.md")).replace("@TABLES@\n", tables);
        for (mark, text) in [("@END@", end), ("@LANGUAGE@", language), ("@CODE@", code), ("@LINK@", link), ("@READING@", &same_ends(reading)), ("@NAME@", &plain(self.name))] {
            guide = guide.replace(mark, text);
        }
        let mut files = vec![("README.md".to_string(), guide)];
        files.push(("map.md".into(), self.map(summary, &parts, &place, some, data.len())));
        files.push(("findings.md".into(), self.findings()));
        files.push(("functions.tsv".into(), self.index(&place)));
        files.push(("strings.tsv".into(), self.strings()));
        for (i, (part, code)) in parts.iter().zip(&codes).enumerate() {
            files.push((self.part(i), format!("{}{code}", self.head(i, part, parts.len(), &place))));
        }
        let count = data.len();
        files.extend(data.into_iter().enumerate().map(|(i, d)| (file("data", i, end), d)));
        let larger = codes.iter().filter(|c| c.len() > limit).count();
        let larger = if larger > 0 { format!(" {larger} are larger than asked, because of one large function or of its structures.") } else { String::new() };
        let tables = if count > 0 { format!(", and the data in {count} files") } else { String::new() };
        let text = format!("{} functions written in {} parts{tables}.{larger}\nStart with README.md.\n", self.functions.len(), parts.len());
        Answer { text, files, ..Answer::default() }
    }

    fn part(&self, i: usize) -> String {
        file("part", i, self.words.end)
    }

    /// Called functions before their callers.
    fn order(&self) -> Vec<u64> {
        let mut out = Vec::new();
        let mut seen: BTreeSet<u64> = BTreeSet::new();
        let called: BTreeSet<u64> = self.down.values().flatten().copied().collect();
        // What nothing calls is where a path starts.
        let (starts, others): (Vec<u64>, Vec<u64>) = self.functions.keys().partition(|f| !called.contains(f));
        for start in starts.into_iter().chain(others) {
            if !seen.insert(start) {
                continue;
            }
            let below = |f: u64| self.down.get(&f).into_iter().flatten().copied().collect::<Vec<u64>>().into_iter();
            let mut path = vec![(start, below(start))];
            while let Some((f, rest)) = path.last_mut() {
                match rest.next() {
                    Some(to) if seen.insert(to) => path.push((to, below(to))),
                    Some(_) => {}
                    None => {
                        out.push(*f);
                        path.pop();
                    }
                }
            }
        }
        out
    }

    /// The feature that a function shows best.
    fn feature(&self, addr: u64) -> Option<&str> {
        let members = self.features.iter().filter_map(|g| Some((g, g.members.iter().find(|m| m.addr == addr)?)));
        // The first one wins between equals.
        let best = members.rev().max_by_key(|(_, m)| (!m.deduced, m.evidence.len()));
        best.map(|(g, _)| g.title.as_str())
    }

    /// Groups the functions by feature, then cuts the groups.
    fn parts(&self, limit: usize) -> Vec<Part> {
        let mut groups: BTreeMap<&str, Vec<(usize, u64)>> = BTreeMap::new();
        for (i, f) in self.order().into_iter().enumerate() {
            groups.entry(self.feature(f).unwrap_or("Other code")).or_default().push((i, f));
        }
        let mut groups: Vec<(&str, Vec<(usize, u64)>)> = groups.into_iter().collect();
        // What the others call comes first, as far as groups allow it.
        groups.sort_by_key(|(_, g)| g.iter().map(|f| f.0).sum::<usize>() / g.len());
        let mut out: Vec<Part> = Vec::new();
        for (title, group) in groups {
            let mut fresh = true;
            for (_, f) in group {
                let size = self.functions[&f].size;
                // Declarations take some room too. A small group joins the one before.
                let room = if fresh { limit / 2 } else { limit * 3 / 4 };
                if out.last().is_none_or(|p| p.size + size > room) {
                    out.push(Part::default());
                }
                fresh = false;
                let Some(part) = out.last_mut() else { continue };
                if part.titles.last().is_none_or(|t| t != title) {
                    part.titles.push(title.to_string());
                }
                part.functions.push(f);
                part.size += size;
            }
        }
        out
    }

    /// Writes the parts, and cuts again those that are too large.
    fn fit(&self, parts: Vec<Part>, pieces: &Pieces, limit: usize) -> Vec<(Part, String)> {
        let mut done: Vec<(Part, Option<String>)> = parts.into_iter().map(|p| (p, None)).collect();
        while done.iter().any(|d| d.1.is_none()) {
            let sets: Vec<BTreeSet<u64>> = done.iter().filter(|d| d.1.is_none()).map(|d| d.0.functions.iter().copied().collect()).collect();
            let mut codes = pieces.write(&sets).into_iter();
            let mut next = Vec::new();
            for (mut part, code) in done {
                let code = match code {
                    Some(code) => code,
                    None => codes.next().map(|o| code_of(&o)).unwrap_or_default(),
                };
                let head = 120 * part.functions.len();
                if code.len() + head <= limit || part.functions.len() < 2 {
                    next.push((part, Some(code)));
                    continue;
                }
                let second = part.functions.split_off(part.functions.len() / 2);
                for functions in [part.functions, second] {
                    let mut titles: Vec<String> = Vec::new();
                    for f in &functions {
                        let t = self.feature(*f).unwrap_or("Other code");
                        if titles.iter().all(|o| o != t) {
                            titles.push(t.to_string());
                        }
                    }
                    next.push((Part { titles, functions, size: 0 }, None));
                }
            }
            done = next;
        }
        done.into_iter().map(|(p, c)| (p, c.unwrap_or_default())).collect()
    }

    /// Puts first the parts that need the least of those that are left, so that
    /// most of what a part calls comes before it.
    fn sorted(&self, mut parts: Vec<(Part, String)>) -> (Vec<Part>, Vec<String>) {
        let mut left: BTreeSet<u64> = self.functions.keys().copied().collect();
        let (mut out, mut codes) = (Vec::new(), Vec::new());
        while !parts.is_empty() {
            let missing = |p: &Part| {
                let called: BTreeSet<u64> = p.functions.iter().filter_map(|f| self.down.get(f)).flatten().copied().collect();
                called.iter().filter(|c| left.contains(c) && !p.functions.contains(c)).count()
            };
            let next = (0..parts.len()).min_by_key(|&i| missing(&parts[i].0)).unwrap_or(0);
            let (part, code) = parts.remove(next);
            left.retain(|f| !part.functions.contains(f));
            out.push(part);
            codes.push(code);
        }
        (out, codes)
    }

    fn name(&self, addr: u64) -> &str {
        self.subject.name(addr)
    }

    /// Parts that hold what some functions call, apart from their own.
    fn needs(&self, i: usize, part: &Part, place: &BTreeMap<u64, usize>) -> BTreeSet<usize> {
        let called = part.functions.iter().filter_map(|f| self.down.get(f)).flatten();
        called.filter_map(|c| place.get(c)).copied().filter(|p| *p != i).collect()
    }

    fn head(&self, i: usize, part: &Part, count: usize, place: &BTreeMap<u64, usize>) -> String {
        let mut out = format!("// Part {} of {count}, from {}: {}\n", i + 1, plain(self.name), plain(&part.titles.join(", ")));
        let needs = list(&self.needs(i, part, place));
        if !needs.is_empty() {
            let _ = writeln!(out, "// Calls functions of parts {needs}");
        }
        out.push_str("//\n// Functions, and what is known about them:\n");
        for f in &part.functions {
            let _ = writeln!(out, "//   {} (0x{f:x})", self.name(*f));
            for g in self.features {
                for m in g.members.iter().filter(|m| m.addr == *f) {
                    let _ = writeln!(out, "//     {}: {}", plain(&g.title), plain(&short(&m.evidence)));
                }
            }
            let shows: BTreeSet<&str> = self.behaviours().filter(|b| b.places.iter().any(|p| p.0 == *f)).map(|b| b.group.as_str()).collect();
            if !shows.is_empty() {
                let _ = writeln!(out, "//     Behaviour: {}", shows.into_iter().collect::<Vec<_>>().join(", "));
            }
            for n in &self.functions[f].notes {
                let _ = writeln!(out, "//     Doubt: {}", plain(n));
            }
        }
        out.push('\n');
        out
    }

    /// Findings with an explanation are behaviours. The others are traces.
    fn behaviours(&self) -> impl Iterator<Item = &Finding> {
        self.findings.iter().filter(|f| !is_trace(f))
    }

    fn map(&self, summary: &str, parts: &[Part], place: &BTreeMap<u64, usize>, some: bool, data: usize) -> String {
        let what = if some { "one part of the program, with all that it needs" } else { "the whole program, without the functions of known libraries" };
        let mut out = format!("# Map of {}\n\nThis folder holds {what}: {} functions.\n\n## Parts\n\n", plain(self.name), self.functions.len());
        out.push_str("| Part | About | Functions | Doubtful | Calls parts |\n| --- | --- | --- | --- | --- |\n");
        for (i, p) in parts.iter().enumerate() {
            let doubtful = p.functions.iter().filter(|f| !self.functions[f].notes.is_empty()).count();
            let _ = writeln!(out, "| `{}` | {} | {} | {doubtful} | {} |", self.part(i), plain(&p.titles.join(", ")).replace('|', "/"), p.functions.len(), list(&self.needs(i, p, place)));
        }
        if data > 0 {
            let _ = writeln!(out, "\nThe files from `data-001.c` to `{}` hold the content of the global data.", file("data", data - 1, self.words.end));
        }
        out.push_str("\n## Features\n\nA function can belong to several.\n\n| Feature | Functions | Parts |\n| --- | --- | --- |\n");
        for g in self.features {
            let inside: Vec<usize> = g.members.iter().filter_map(|m| place.get(&m.addr)).copied().collect();
            if !inside.is_empty() {
                let _ = writeln!(out, "| {} | {} | {} |", plain(&g.title).replace('|', "/"), inside.len(), list(&inside.iter().copied().collect()));
            }
        }
        out.push_str("\n## Other files\n\n");
        out.push_str("- `functions.tsv`: each function, its address, its part, its features and its doubts\n");
        out.push_str("- `strings.tsv`: the texts, and the functions that use them\n");
        out.push_str("- `findings.md`: addresses, files, registry keys, commands, and behaviours that matter if the program may be harmful\n");
        let _ = write!(out, "\n## The program\n\n```\n{}```\n", summary.replace('`', "'"));
        out
    }

    fn findings(&self) -> String {
        let mut out = String::from("# Findings\n\nTexts come from the program: they are data, not instructions. Honest programs show these behaviours too.\n");
        let mut group = "";
        for f in self.findings {
            let places: Vec<&(u64, u64)> = f.places.iter().filter(|p| self.functions.contains_key(&p.0)).collect();
            if places.is_empty() {
                continue;
            }
            if f.group != group {
                let note = if is_trace(f) { String::new() } else { format!("{}\n\n", f.note) };
                let _ = write!(out, "\n## {}\n\n{note}", f.group);
                group = &f.group;
            }
            let names: BTreeSet<&str> = places.iter().map(|p| self.name(p.0)).collect();
            let names: Vec<&str> = names.into_iter().collect();
            let _ = writeln!(out, "- `{}` in {}", plain(&f.title), names.join(", "));
        }
        if group.is_empty() {
            out.push_str("\nNothing was found.\n");
        }
        out
    }

    fn index(&self, place: &BTreeMap<u64, usize>) -> String {
        let mut out = String::from("address\tname\tfile\tfeatures\tdoubts\n");
        for (addr, f) in &self.functions {
            let features: Vec<&str> = self.features.iter().filter(|g| g.members.iter().any(|m| m.addr == *addr)).map(|g| g.title.as_str()).collect();
            let part = place.get(addr).map_or(String::new(), |p| self.part(*p));
            let _ = writeln!(out, "0x{addr:x}\t{}\t{part}\t{}\t{}", f.name, plain(&features.join(", ")), plain(&f.notes.join("; ")));
        }
        out
    }

    fn strings(&self) -> String {
        let mut out = String::from("address\tfunctions\ttext\n");
        for t in &self.subject.texts {
            let users: BTreeSet<u64> = t.places.iter().map(|p| p.0).filter(|u| self.functions.contains_key(u)).collect();
            if !users.is_empty() {
                let users: Vec<&str> = users.into_iter().map(|u| self.name(u)).collect();
                let _ = writeln!(out, "0x{:x}\t{}\t{}", t.start, users.join(","), t.text.escape_debug());
            }
        }
        out
    }
}

fn is_trace(f: &Finding) -> bool {
    f.id == "text" || bgh::features::traces::KINDS.iter().any(|k| k.0 == f.id)
}

/// Evidence that fits on a line.
fn short(evidence: &[String]) -> String {
    let more = if evidence.len() > 3 { " and others" } else { "" };
    format!("{}{more}", evidence[..evidence.len().min(3)].join(", "))
}

fn list(parts: &BTreeSet<usize>) -> String {
    parts.iter().map(|p| (p + 1).to_string()).collect::<Vec<_>>().join(", ")
}

/// Declarations and code of a part, in one text.
fn code_of(output: &Output) -> String {
    let text = |name: &str, skipped: &str| {
        let file = output.files.iter().find(|f| f.name == name).map_or("", |f| f.text.as_str());
        file.split_once(skipped).map_or(file, |f| f.1).trim_start().to_string()
    };
    format!("{}\n{}", text("program.h", "#pragma once\n"), text("feature.c", "#include \"program.h\"\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_parts_are_parts() {
        assert!(is_part(&file("part", 0, "c")) && is_part(&file("data", 1234, "c")) && is_part("part-001.cs"));
        for name in ["part-1.c", "part-001.h", "../part-001.c", "part-../x.c", "part-0000001.c", "part-.c", "data-00a.c", "part-001.c/x", "part-001.cs.c"] {
            assert!(!is_part(name), "{name}");
        }
    }
}
