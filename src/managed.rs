//! The commands for .NET programs. Their functions are methods, known by the
//! address of their first instruction.

use crate::commands::{json, text, unusable, Answer, Request, FORMS, REPORT};
use crate::json::Json;
use crate::links::{list_calls, shorten, show_found, Found};
use crate::view::{ItemKind, ShownItem, ShownCall, ShownData, ShownFunction, ShownGroup, ShownInsn, View};
use bgh::decompile::{Output, SourceFile};
use bgh::dotnet::needs::{needs, Selection};
use bgh::dotnet::whole::{listed, Listed, Whole};
use bgh::dotnet::code::Operand;
use bgh::dotnet::forms::windows;
use bgh::dotnet::given::{local_function, Item};
use bgh::dotnet::signature::{Type, TypeId};
use bgh::dotnet::{Assembly, Member};
use bgh::image::Image;
use bgh::packs;
use bgh::project::Project;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

pub fn analyse(image: &Image, project: &Project, command: &str, options: &Request) -> Result<Answer, String> {
    let mut a = Assembly::load(image)?;
    let refused = a.apply(project);
    let answer = answer(&a, project, command, options)?;
    let about = a.image.origin.hidden.as_ref().map(|h| h.warning()).filter(|_| command != "identify");
    let names = a.scrambled().map(|how| format!("the names of this program were {how}")).filter(|_| command != "identify");
    let warnings: Vec<String> = unusable(&refused).into_iter().chain(about).chain(names).chain(answer.warning).collect();
    Ok(Answer { warning: Some(warnings.join("\n")).filter(|w| !w.is_empty()), ..answer })
}

fn answer(a: &Assembly, project: &Project, command: &str, options: &Request) -> Result<Answer, String> {
    if command == "identify" {
        return Ok(identify(a, options));
    }
    let all = listed(a);
    let chosen = options.function.map(|name| find(&all, name)).transpose()?;
    let shown: Vec<&Listed> = all.iter().filter(|m| chosen.as_ref().is_none_or(|c| c.contains(&m.index))).collect();
    Ok(match command {
        "functions" => functions(a, &shown, options),
        "disasm" => disassemble(a, &shown, options),
        "decompile" => {
            let whole = Whole::new(a, chosen.map(Selection::of).as_ref());
            let windows = if options.function.is_none() { forms_text(a, &whole) } else { None };
            source(a, whole.output, windows, options)
        }
        "forms" => {
            let whole = Whole::new(a, None);
            let names: BTreeMap<u64, &str> = all.iter().map(|m| (m.addr, m.name.as_str())).collect();
            crate::commands::forms(windows(a, &whole).as_ref(), &|at| names.get(&at).map(|n| n.to_string()), options)
        }
        "calls" => {
            // Any method can call the chosen one, so the whole program is needed.
            let output = Whole::new(a, None).output;
            let names: BTreeMap<u64, &str> = all.iter().map(|m| (m.addr, m.name.as_str())).collect();
            let shown: Vec<(u64, &str)> = shown.iter().map(|m| (m.addr, m.name.as_str())).collect();
            list_calls(&output, &shown, &|at| names.get(&at).map_or(String::new(), |n| n.to_string()), options)
        }
        "triggers" => {
            let whole = Whole::new(a, None);
            let found = bgh::dotnet::triggers::triggers(a, &whole);
            let names: BTreeMap<u64, &str> = all.iter().map(|m| (m.addr, m.name.as_str())).collect();
            crate::links::triggers(&found, &|at| names.get(&at).copied().unwrap_or(""), options)
        }
        "features" | "behaviours" => {
            let whole = Whole::new(a, None);
            let subject = whole.subject(a, project);
            if command == "behaviours" {
                return Ok(crate::links::behaviours(&subject, options));
            }
            // A method that others show has no feature of its own.
            let method = chosen.iter().flatten().find_map(|m| a.address(*m)).map(|m| whole.home(m));
            crate::links::features(&subject, method, options)
        }
        "export" if options.for_ai && chosen.is_none() && options.feature.is_none() && options.trigger.is_none() => for_ai(a, project, None, options)?,
        "export" => {
            let methods = wanted(a, project, chosen, options)?;
            let depth = options.depth.map(|d| d.parse().map_err(|_| format!("`{d}` is not a valid number"))).transpose()?;
            let selection = needs(a, &methods, depth);
            if options.for_ai {
                return for_ai(a, project, Some(&selection), options);
            }
            let output = packs::managed(a).0.write(a, Some(&selection));
            let asked: BTreeSet<u64> = methods.iter().filter_map(|m| a.address(*m)).collect();
            let needed = output.functions.iter().filter(|f| !asked.contains(&f.addr)).count();
            let mut answer = source(a, output, None, options);
            if !options.json {
                let _ = writeln!(answer.text, "{needed} of them are there because the others need them.");
                if !selection.stubs.is_empty() {
                    let _ = writeln!(answer.text, "Only declared, with `throw null;` as their code: {}.", selection.stubs.len());
                }
            }
            answer
        }
        "search" => search(a, chosen.as_ref(), options)?,
        "view" => {
            let (view, refused) = view(a, project, options);
            Answer { data: view.encode(), warning: unusable(&refused), ..Answer::default() }
        }
        _ => return Err(format!("`{command}` does not work on .NET programs yet. `identify`, `functions`, `disasm`, `decompile`, `calls`, `search`, `features`, `triggers`, `forms`, `behaviours` and `export` do")),
    })
}

/// The windows of a program, as text.
pub fn forms_text(a: &Assembly, whole: &Whole) -> Option<String> {
    let names: BTreeMap<u64, &str> = whole.methods.iter().map(|m| (m.addr, m.name.as_str())).collect();
    Some(bgh::outline::text(&windows(a, whole)?.pages(), &|at| names.get(&at).map_or(format!("0x{at:x}"), |n| n.to_string())))
}

fn for_ai(a: &Assembly, project: &Project, wanted: Option<&Selection>, options: &Request) -> Result<Answer, String> {
    let summary = identify(a, &Request { json: false, ..*options }).text;
    crate::bundle::managed(a, project, packs::managed(a).0.manifest().name, options.program, &summary, wanted, options.part_size)
}

/// The methods to export: those of a feature or of a trigger, or a chosen one.
fn wanted(a: &Assembly, project: &Project, chosen: Option<BTreeSet<usize>>, options: &Request) -> Result<BTreeSet<usize>, String> {
    let named = |addresses: BTreeSet<u64>| listed(a).into_iter().filter(|m| addresses.contains(&m.addr)).map(|m| m.index).collect();
    match (chosen, options.feature, options.trigger) {
        (Some(methods), None, None) => Ok(methods),
        (None, Some(name), None) => {
            let whole = Whole::new(a, None);
            let all = bgh::features::features(&whole.subject(a, project));
            Ok(named(crate::commands::feature(&all, name)?.members.iter().map(|m| m.addr).collect()))
        }
        (None, None, Some(id)) => {
            let all = bgh::dotnet::triggers::triggers(a, &Whole::new(a, None));
            Ok(named(crate::commands::trigger(&all, id)?.answers.iter().map(|a| a.at).collect()))
        }
        _ => Err(crate::commands::NOTHING_CHOSEN.into()),
    }
}

/// The texts of the source, with the place where the code first uses each, and
/// the methods that do.
fn strings(a: &Assembly, whole: &Whole) -> Vec<ShownData> {
    let mut found: BTreeMap<String, ShownData> = BTreeMap::new();
    for m in &whole.methods {
        let Some(body) = a.body(m.index) else { continue };
        for (at, value) in body.code.iter().filter_map(|i| Some((body.addr + u64::from(i.at), a.string_of(i)?))) {
            let text = shorten(&format!("{:?}", String::from_utf16_lossy(&value)));
            let data = found.entry(text.clone()).or_insert(ShownData { addr: at, text, users: Vec::new() });
            let user = whole.home(m.addr);
            if !data.users.contains(&user) {
                data.users.push(user);
            }
        }
    }
    let mut out: Vec<ShownData> = found.into_values().collect();
    out.sort_by_key(|d| d.addr);
    out
}

fn search(a: &Assembly, chosen: Option<&BTreeSet<usize>>, options: &Request) -> Result<Answer, String> {
    let wanted = options.text.to_lowercase();
    if wanted.is_empty() {
        return Err("which text?".into());
    }
    let matches = |t: &str| t.to_lowercase().contains(&wanted);
    let whole = Whole::new(a, chosen.cloned().map(Selection::of).as_ref());
    let Whole { methods: all, output, .. } = &whole;
    let names: BTreeMap<u64, &str> = all.iter().map(|m| (m.addr, m.name.as_str())).collect();
    let mut found = Vec::new();
    if chosen.is_none() {
        let mut callers: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
        let mut callers_of_own: BTreeMap<u64, BTreeSet<String>> = BTreeMap::new();
        for c in output.calls.iter().filter(|c| matches(&c.name)) {
            let place = match c.to.filter(|to| names.contains_key(to)) {
                Some(to) => callers_of_own.entry(to).or_default(),
                None => callers.entry(&c.name).or_default(),
            };
            place.extend(names.get(&c.from).map(|n| n.to_string()));
        }
        for m in all.iter().filter(|m| matches(&m.name)) {
            let functions = callers_of_own.remove(&m.addr).unwrap_or_default().into_iter().collect();
            found.push(Found { kind: "function", address: Some(m.addr), text: m.name.clone(), functions, ..Found::default() });
        }
        for (name, functions) in callers {
            found.push(Found { kind: "library", text: name.into(), functions: functions.into_iter().collect(), ..Found::default() });
        }
        for item in a.items().into_iter().filter(|i| a.part_of(*i) == *i && matches(a.item_name(*i))) {
            let kind = match item {
                Item::Type(_) => "type",
                Item::Field(_) => "field",
                Item::Property(..) => "property",
                Item::Event(..) => "event",
                // Those with code are already there.
                Item::Method(m) if a.address(m).is_none() => "method",
                Item::Method(_) => continue,
            };
            found.push(Found { kind, address: Some(a.item_address(item)), text: a.item_title(item), line: output.items.get(&a.item_address(item)).map(|l| l + 1), ..Found::default() });
        }
        let pages = windows(a, &whole).map(|w| w.pages()).unwrap_or_default();
        crate::links::forms("form", &pages, &wanted, &|at| names.get(&at).map(|n| n.to_string()), &mut found);
        for s in strings(a, &whole).into_iter().filter(|s| matches(&s.text)) {
            let functions = s.users.iter().filter_map(|u| names.get(u)).map(|n| n.to_string()).collect();
            found.push(Found { kind: "string", address: Some(s.addr), text: s.text, functions, ..Found::default() });
        }
    }
    let places: BTreeMap<usize, (usize, u64)> = output.places.iter().map(|(at, (first, count))| (*first, (first + count, *at))).collect();
    for file in &output.files {
        let links: BTreeMap<usize, &Vec<u64>> = file.links.iter().map(|l| (l.line - 1, &l.addresses)).collect();
        for (i, line) in file.text.lines().enumerate().filter(|(_, l)| matches(l)) {
            let owner = places.range(..=i).next_back().filter(|p| i < p.1 .0).and_then(|p| names.get(&p.1 .1));
            found.push(Found {
                kind: "line",
                address: links.get(&i).and_then(|l| l.first().copied()),
                text: shorten(line.trim()),
                functions: owner.map(|n| n.to_string()).into_iter().collect(),
                line: Some(i + 1),
                ..Found::default()
            });
        }
    }
    Ok(show_found(found, options))
}

/// Everything the window shows.
/// With it, what the project says and nothing can use.
fn view(a: &Assembly, project: &Project, options: &Request) -> (View, Vec<String>) {
    let summary = identify(a, options).text;
    let mut whole = Whole::new(a, None);
    let strings = strings(a, &whole);
    let subject = whole.subject(a, project);
    let features = bgh::features::features(&subject);
    let behaviours = crate::links::findings(&subject);
    let triggers = crate::links::shown_triggers(bgh::dotnet::triggers::triggers(a, &whole));
    drop(subject);
    let forms = windows(a, &whole).map(|w| w.pages()).unwrap_or_default();
    let items = items(a, &whole);
    let entry = a.entry.and_then(|e| a.address(e));
    let mut pieces: BTreeMap<u64, Vec<usize>> = BTreeMap::new();
    for m in &whole.methods {
        pieces.entry(whole.home(m.addr)).or_default().push(m.index);
    }
    let instructions = |addr: u64| {
        let all = pieces.get(&addr).into_iter().flatten().flat_map(|i| code(a, *i));
        // Damaged programs can have methods inside others.
        let all: BTreeMap<u64, ShownInsn> = all.map(|(addr, text, target)| (addr, ShownInsn { addr, text, target })).collect();
        all.into_values().collect()
    };
    let functions = whole.methods.iter().map(|m| ShownFunction {
        addr: m.addr,
        name: m.name.clone(),
        found: if entry == Some(m.addr) { "entry point" } else { FOUND }.into(),
        // The source has nothing for those that only the compiler wrote.
        own: whole.output.places.contains_key(&m.addr),
        lines: whole.output.places.get(&m.addr).copied().unwrap_or_default(),
        code: instructions(m.addr),
    });
    let mut functions: Vec<ShownFunction> = functions.collect();
    functions.dedup_by_key(|f| f.addr);
    let groups = groups(a, &whole);
    let source = whole.output.files.pop();
    let (source, links) = source.map(|f| (f.text, f.links)).unwrap_or_default();
    let view = View {
        program: project.program,
        managed: true,
        summary,
        functions,
        source,
        links: links.into_iter().map(|l| (l.line - 1, l.addresses)).collect(),
        strings,
        calls: whole.output.calls.into_iter().map(|c| ShownCall { from: c.from, site: c.site, name: c.name, to: c.to }).collect(),
        items,
        locals: whole.output.locals.into_iter().map(|(at, names)| (at, names.into_iter().collect())).collect(),
        features,
        triggers,
        behaviours,
        forms,
        groups,
        ..View::default()
    };
    (view, whole.output.refused)
}

/// Lines of a type in the source, from the line that declares it: those above
/// it say more about it, and it ends at the bracket with the same margin.
fn extent(lines: &[&str], declared: usize) -> (usize, usize) {
    let margin = |line: &str| line.len() - line.trim_start_matches(' ').len();
    let Some(deep) = lines.get(declared).map(|l| margin(l)) else { return (0, 0) };
    let above = |l: &&&str| margin(l) == deep && l[deep..].starts_with(['[', '/']);
    let first = declared - lines[..declared].iter().rev().take_while(above).count();
    // Without a bracket under it, all of the type is on its line.
    let under = lines[declared + 1..].iter().find(|l| margin(l) <= deep);
    let open = under.is_some_and(|l| margin(l) == deep && &l[deep..] == "{");
    let end = lines[declared..].iter().position(|l| open && margin(l) == deep && l[deep..].starts_with('}'));
    (first, declared + end.unwrap_or(0) + 1 - first)
}

/// The types that the source has, by name.
fn groups(a: &Assembly, whole: &Whole) -> Vec<ShownGroup> {
    let Some(source) = whole.output.files.first() else { return Vec::new() };
    let lines: Vec<&str> = source.text.lines().collect();
    let mut members: BTreeMap<usize, Vec<u64>> = BTreeMap::new();
    for m in &whole.methods {
        members.entry(a.methods[m.index].owner).or_default().push(m.addr);
    }
    let types = (0..a.types.len()).filter_map(|t| {
        let declared = *whole.output.items.get(&a.item_address(Item::Type(t)))?;
        let name = a.type_title(TypeId::Own(t));
        let mut members = members.remove(&t).unwrap_or_default();
        members.sort_by_key(|m| whole.output.places.get(m).map_or((usize::MAX, *m), |p| (p.0, *m)));
        members.dedup();
        Some(ShownGroup { short: name.clone(), name, about: String::new(), lines: extent(&lines, declared), members })
    });
    let mut out: Vec<ShownGroup> = types.collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// What has a name, where it is declared, and the instructions that use it.
fn items(a: &Assembly, whole: &Whole) -> Vec<ShownItem> {
    let mut uses: BTreeMap<Item, BTreeSet<u64>> = BTreeMap::new();
    for body in whole.methods.iter().filter_map(|m| a.body(m.index)) {
        for i in &body.code {
            let Operand::Token(token) = i.operand else { continue };
            let mut used = Vec::new();
            match a.member(token) {
                Some(Member::Type(t)) => types_of(&t, &mut used),
                Some(Member::Field(f)) => {
                    used.extend(f.own.map(|f| a.part_of(Item::Field(f))));
                    types_of(&f.owner, &mut used);
                }
                Some(Member::Method(m)) => {
                    used.extend(m.own.map(|m| a.part_of(Item::Method(m))));
                    types_of(&m.owner, &mut used);
                    m.args.iter().for_each(|t| types_of(t, &mut used));
                }
                None => {}
            }
            used.into_iter().for_each(|u| _ = uses.entry(u).or_default().insert(body.addr + u64::from(i.at)));
        }
    }
    // The first line of a method leads to its address.
    let lines = whole.output.files.iter().flat_map(|f| &f.links).flat_map(|l| l.addresses.iter().map(|at| (*at, l.line - 1)));
    let mut first: BTreeMap<u64, usize> = BTreeMap::new();
    lines.for_each(|(at, line)| _ = first.entry(at).or_insert(line));
    let shown = a.items().into_iter().filter(|i| a.part_of(*i) == *i).map(|item| {
        let addr = a.item_address(item);
        ShownItem {
            addr,
            kind: match item {
                Item::Type(_) => ItemKind::Type,
                Item::Method(_) => ItemKind::Function,
                _ => ItemKind::Variable,
            },
            name: item_name(a, item),
            line: whole.output.items.get(&addr).or_else(|| first.get(&addr).filter(|_| matches!(item, Item::Method(_)))).map(|l| *l as u64),
            uses: uses.remove(&item).into_iter().flatten().collect(),
        }
    });
    shown.collect()
}

/// The short name of something, without the interface that it answers for.
fn item_name(a: &Assembly, item: Item) -> String {
    let name = a.item_name(item);
    if let (Item::Method(_), Some(local)) = (item, local_function(name)) {
        return local.into();
    }
    match name.rsplit_once('.') {
        Some((_, last)) if !last.is_empty() && !name.starts_with('.') => last.into(),
        _ => name.into(),
    }
}

/// The types of the program that a type is made of.
fn types_of(t: &Type, out: &mut Vec<Item>) {
    match t {
        Type::Named(id, args) => {
            if let TypeId::Own(i) = id {
                out.push(Item::Type(*i));
            }
            args.iter().for_each(|t| types_of(t, out));
        }
        Type::Array(t, _) | Type::Ref(t) | Type::Pointer(t) => types_of(t, out),
        _ => {}
    }
}

/// The methods that a name or an address means. Several can share a name.
fn find(all: &[Listed], name: &str) -> Result<BTreeSet<usize>, String> {
    let number = name.strip_prefix("0x").and_then(|n| u64::from_str_radix(n, 16).ok());
    let matches = |m: &&Listed| match number {
        Some(n) => m.addr == n,
        None => m.name == name || m.name.strip_suffix(name).is_some_and(|before| before.ends_with('.')),
    };
    let found: BTreeSet<usize> = all.iter().filter(matches).map(|m| m.index).collect();
    if found.is_empty() { Err(format!("no function `{name}`. `bgh functions` lists them")) } else { Ok(found) }
}

fn identify(a: &Assembly, options: &Request) -> Answer {
    let (pack, found) = packs::managed(a);
    let language = pack.manifest().name;
    let processor = a.processor().map_or("any".into(), |p| p.describe());
    let methods = a.methods.iter().filter(|m| m.body.is_some()).count();
    let types = a.types.len();
    if options.json {
        return json(Json::Object(vec![
            ("format", Json::text(a.image.format.describe())),
            ("architecture", Json::text(&processor)),
            ("library", Json::Bool(a.entry.is_none())),
            ("dotnet", Json::Bool(true)),
            ("name", Json::text(&a.name)),
            ("runtime", Json::text(&a.tables.version)),
            ("language", Json::text(language)),
            ("confidence", Json::Number(found.score.into())),
            ("evidence", Json::list(found.evidence, Json::text)),
            ("made_with", Json::list(&a.image.origin.tools, Json::text)),
            ("packed", Json::Bool(a.image.origin.hidden.is_some())),
            ("scrambled", Json::Bool(a.scrambled().is_some())),
            ("types", Json::Number(types as u64)),
            ("methods", Json::Number(methods as u64)),
            ("symbols", Json::Bool(bgh::dotnet::names::known(a.image))),
            ("libraries", Json::list(&a.libraries, Json::text)),
            ("inside", Json::list(options.packed, Json::text)),
        ]));
    }
    let mut out = String::new();
    let _ = writeln!(out, "Format        {} {}", a.image.format.describe(), if a.entry.is_none() { "library" } else { "program" });
    let _ = writeln!(out, "Name          {}", a.name);
    let _ = writeln!(out, "Architecture  {processor}");
    if let Some(e) = a.entry {
        let _ = writeln!(out, "Entry point   {}", a.title(e));
    }
    let _ = writeln!(out, "Language      {language} ({}% sure)", found.score);
    for e in &found.evidence {
        let _ = writeln!(out, "              {e}");
    }
    for (i, tool) in a.image.origin.tools.iter().enumerate() {
        let _ = writeln!(out, "{:<13} {tool}", if i == 0 { "Made with" } else { "" });
    }
    if let Some(h) = &a.image.origin.hidden {
        let _ = writeln!(out, "Packed        {}: {}", h.tool.unwrap_or("by an unknown tool"), h.evidence);
    }
    if let Some(how) = a.scrambled() {
        let _ = writeln!(out, "Names         {how}");
    }
    let _ = writeln!(out, "Contents      {types} types, {methods} methods with code");
    let _ = writeln!(out, "Symbols       {}", if bgh::dotnet::names::known(a.image) { "names of the local variables" } else { "none" });
    let _ = writeln!(out, "Libraries     {}", if a.libraries.is_empty() { "none".into() } else { a.libraries.join(", ") });
    if !options.packed.is_empty() {
        let _ = writeln!(out, "Inside        this file contains {}: {}", count_of(options.packed.len(), "library", "libraries"), options.packed.join(", "));
        let _ = writeln!(out, "              --inside NAME opens another one");
    }
    text(out)
}

fn count_of(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn functions(a: &Assembly, shown: &[&Listed], options: &Request) -> Answer {
    let count = |m: &Listed| a.body(m.index).map_or(0, |b| b.code.len());
    if options.json {
        return json(Json::list(shown, |m| {
            Json::Object(vec![
                ("name", Json::text(&m.name)),
                ("address", Json::address(m.addr)),
                ("instructions", Json::Number(count(m) as u64)),
                ("found_by", Json::text(FOUND)),
                ("runtime", Json::Bool(false)),
                ("library", Json::Bool(false)),
            ])
        }));
    }
    let mut out = String::new();
    for m in shown {
        let _ = writeln!(out, "0x{:<12x} {:>6} instructions  {}", m.addr, count(m), m.name);
    }
    text(out)
}

/// How methods are found: the program lists them.
const FOUND: &str = "metadata";

/// The instructions of a method: address, text, and the method that it calls.
fn code(a: &Assembly, method: usize) -> Vec<(u64, String, Option<u64>)> {
    let Some(body) = a.body(method) else { return Vec::new() };
    let target = |o: &Operand| match o {
        Operand::Token(t) => match a.member(*t) {
            Some(Member::Method(m)) => m.own.and_then(|m| a.address(m)),
            _ => None,
        },
        _ => None,
    };
    body.code.iter().map(|i| (body.addr + u64::from(i.at), a.show(body.addr, i), target(&i.operand))).collect()
}

fn disassemble(a: &Assembly, shown: &[&Listed], options: &Request) -> Answer {
    if options.json {
        return json(Json::list(shown, |m| {
            let code = Json::list(code(a, m.index), |(at, text, _)| Json::Object(vec![("address", Json::address(at)), ("text", Json::text(text))]));
            Json::Object(vec![("name", Json::text(&m.name)), ("address", Json::address(m.addr)), ("code", code)])
        }));
    }
    let mut out = String::new();
    for m in shown {
        let _ = writeln!(out, "{}:", m.name);
        for (at, text, _) in code(a, m.index) {
            let _ = writeln!(out, "  0x{at:x}  {text}");
        }
        out.push('\n');
    }
    text(out)
}

fn source(a: &Assembly, mut output: Output, windows: Option<String>, options: &Request) -> Answer {
    let refused = std::mem::take(&mut output.refused);
    let total = output.functions.len();
    let complete = output.functions.iter().filter(|f| f.notes.is_empty()).count();
    let report = vec![
        ("tool", Json::text(concat!("bgh ", env!("CARGO_PKG_VERSION")))),
        ("language", Json::text(packs::managed(a).0.manifest().name)),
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
    let report = format!("{}\n", Json::Object(report));
    let text = if options.json {
        report.clone()
    } else {
        let rest = total - complete;
        let others = if rest > 0 { format!(" {rest} are incomplete; {REPORT} says why.") } else { String::new() };
        let jumps = output.functions.iter().filter(|f| f.gotos > 0).count();
        let jumps = if jumps > 0 { format!(" {jumps} use goto.") } else { String::new() };
        format!("{total} functions written.{jumps}{others}\n")
    };
    let shown = |f: SourceFile| if options.asm { with_code(a, &f) } else { f.text };
    let mut files: Vec<(String, String)> = output.files.into_iter().map(|f| (f.name.clone(), shown(f))).collect();
    files.extend(windows.map(|w| (FORMS.to_string(), w)));
    files.push((REPORT.to_string(), report));
    Answer { text, files, warning: unusable(&refused), ..Answer::default() }
}

/// The source with the intermediate code of each line under it.
fn with_code(a: &Assembly, file: &SourceFile) -> String {
    let known: BTreeMap<u64, String> = listed(a).iter().flat_map(|m| code(a, m.index)).map(|(at, text, _)| (at, text)).collect();
    let starts: BTreeSet<u64> = listed(a).iter().map(|m| m.addr).collect();
    let links: BTreeMap<usize, &Vec<u64>> = file.links.iter().map(|l| (l.line, &l.addresses)).collect();
    let mut out = String::with_capacity(file.text.len() * 2);
    for (i, line) in file.text.lines().enumerate() {
        let _ = writeln!(out, "{line}");
        let Some(addresses) = links.get(&(i + 1)) else { continue };
        // The first line of a method says nothing more than its address.
        if addresses.iter().all(|a| starts.contains(a)) && !line.ends_with(';') {
            continue;
        }
        let pad: String = line.chars().take_while(|c| *c == ' ').collect();
        for at in *addresses {
            if let Some(insn) = known.get(at) {
                let _ = writeln!(out, "{pad}//   0x{at:x}  {insn}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_type_goes_from_its_attributes_to_its_bracket() {
        let source = "namespace Zoo\n{\n    enum Size { Small }\n\n    [Serializable]\n    class Dog\n    {\n        void Cry()\n        {\n        }\n    }\n\n    delegate void Cry();\n}";
        let lines: Vec<&str> = source.lines().collect();
        assert_eq!([2, 5, 12, 99].map(|l| extent(&lines, l)), [(2, 1), (4, 7), (12, 1), (0, 0)]);
    }
    use crate::links::tests::common;

    /// What the window receives about a program of the tests.
    fn shown(name: &str) -> Option<View> {
        let compiler = common::DotNet::all().into_iter().next()?;
        let program = common::scratch(&format!("managed-{name}")).join("program.exe");
        compiler.compile(&common::dotnet_source(name), &program, true).unwrap();
        let answer = crate::commands::answer(&std::fs::read(program).unwrap(), &["view".to_string()], None, &mut None).unwrap();
        Some(View::decode(&answer.data).unwrap())
    }

    #[test]
    fn the_window_shows_all_of_a_method() {
        // Several methods of this program have the same code.
        let Some(view) = shown("Machines") else { return };
        let sum = view.functions.iter().find(|f| f.name == "Program.Sum").unwrap();
        let (first, count) = sum.lines;
        let linked: Vec<u64> = view.links.iter().filter(|l| (first..first + count).contains(&l.0)).flat_map(|l| l.1.clone()).collect();
        assert!(linked.len() > 5 && linked.iter().all(|at| sum.code.iter().any(|i| i.addr == *at)));
        let machine = |f: &ShownFunction| f.name.contains("MoveNext");
        assert!(view.functions.iter().any(machine) && !view.functions.iter().any(|f| f.own && machine(f)));
        let view = shown("Features").unwrap();
        assert!(view.features.iter().any(|f| f.id == "network") && !view.behaviours.is_empty());
        for name in ["Objects", "Lambdas", "Sugar"] {
            assert!(shown(name).unwrap().functions.iter().any(|f| f.lines.1 > 0));
        }
    }
}
