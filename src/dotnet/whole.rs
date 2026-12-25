//! A .NET program written whole: its methods, those that the source shows, and
//! what the search for features needs to know.

use super::code::{Insn, Op, Operand};
use super::{tables, Assembly, Member, Type, TypeId};
use crate::decompile::{Called, Output};
use crate::features::subject::{Subject, Text};
use crate::packs;
use crate::project::Project;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

/// A method with code.
#[derive(Debug, Clone, PartialEq)]
pub struct Listed {
    pub index: usize,
    pub addr: u64,
    pub name: String,
}

/// The methods with code, in the order of their addresses.
pub fn listed(a: &Assembly) -> Vec<Listed> {
    let mut out: Vec<Listed> = (0..a.methods.len()).filter_map(|index| Some(Listed { index, addr: a.address(index)?, name: a.title(index) })).collect();
    out.sort_by_key(|m| m.addr);
    out
}

/// Compilers cut some methods into several. The source shows the pieces inside
/// one of them: its address, for each of the others.
fn homes(all: &[Listed], output: &Output) -> BTreeMap<u64, u64> {
    let shown: BTreeMap<usize, (usize, u64)> = output.places.iter().map(|(at, (first, count))| (*first, (first + count, *at))).collect();
    let mut out = BTreeMap::new();
    for l in output.files.iter().flat_map(|f| &f.links) {
        let Some((_, &(end, home))) = shown.range(..l.line).next_back() else { continue };
        for address in l.addresses.iter().filter(|_| l.line <= end) {
            let method = all.partition_point(|m| m.addr <= *address).checked_sub(1).map(|i| all[i].addr);
            if let Some(m) = method.filter(|m| !output.places.contains_key(m)) {
                out.entry(m).or_insert(home);
            }
        }
    }
    out
}

/// The source, with its methods.
pub struct Whole {
    pub methods: Vec<Listed>,
    pub output: Output,
    homes: BTreeMap<u64, u64>,
}

impl Whole {
    /// Writes the source, where every call is made by a method that it shows.
    pub fn new(a: &Assembly, chosen: Option<&BTreeSet<usize>>) -> Whole {
        let methods = listed(a);
        let mut output = packs::managed(a).0.write(a, chosen);
        let homes = homes(&methods, &output);
        for c in &mut output.calls {
            c.from = homes.get(&c.from).copied().unwrap_or(c.from);
        }
        // The source can say twice what the code does once.
        let mut seen = BTreeSet::new();
        output.calls.retain(|c| seen.insert(c.clone()));
        Whole { methods, output, homes }
    }

    /// The method whose source has the code of this one.
    pub fn home(&self, addr: u64) -> u64 {
        self.homes.get(&addr).copied().unwrap_or(addr)
    }

    /// What the search for features needs to know.
    pub fn subject<'a>(&'a self, a: &'a Assembly, project: &'a Project) -> Subject<'a> {
        let own: BTreeSet<u64> = self.methods.iter().map(|m| m.addr).filter(|m| self.output.places.contains_key(m)).collect();
        let mut found = Found::default();
        let code: Vec<Part> = self.methods.iter().filter_map(|m| Some(Part { index: m.index, home: self.home(m.addr), body: a.body(m.index)? })).collect();
        code.iter().for_each(|p| found.read(a, p));
        code.iter().for_each(|p| found.follow(a, p));
        found.constants(a);
        found.uses.retain(|u| own.contains(&u.1));
        for t in found.texts.values_mut() {
            t.places.retain(|p| own.contains(&p.0));
        }
        let (calls, libraries) = self.calls(a);
        Subject {
            names: self.methods.iter().map(|m| (m.addr, m.name.clone())).collect(),
            project,
            calls: Cow::Owned(calls),
            libraries,
            needed: &a.libraries,
            texts: found.texts.into_values().collect(),
            data: tables_of(a),
            uses: Cow::Owned(found.uses.into_iter().collect()),
            numbers: found.numbers,
            hidden: Cow::Borrowed(&[]),
            contacts: Cow::Borrowed(&[]),
            own,
        }
    }

    /// The calls, where those of native functions have the name that the
    /// system gives them, and the library of each function.
    fn calls(&self, a: &Assembly) -> (Vec<Called>, BTreeMap<String, String>) {
        let mut native: BTreeMap<String, (&str, String)> = BTreeMap::new();
        for (i, m) in a.methods.iter().enumerate() {
            if let Some((library, name, _)) = &m.native {
                let library = library.to_lowercase();
                let end = if library.contains('.') { "" } else { ".dll" };
                native.insert(a.title(i), (name, format!("{library}{end}")));
            }
        }
        let mut libraries: BTreeMap<String, String> = BTreeMap::new();
        let rename = |c: &Called| match native.get(&c.name).filter(|_| c.to.is_none()) {
            Some((name, library)) => {
                libraries.insert(name.to_string(), library.clone());
                Called { name: name.to_string(), ..c.clone() }
            }
            None => c.clone(),
        };
        let calls = self.output.calls.iter().map(rename).collect();
        (calls, libraries)
    }
}

/// The code of a method, and the method that shows it.
struct Part {
    index: usize,
    home: u64,
    body: super::code::Body,
}

/// What the code of the methods uses.
#[derive(Default)]
struct Found {
    texts: BTreeMap<u64, Text>,
    /// Address of data and method.
    uses: BTreeSet<(u64, u64)>,
    numbers: BTreeMap<u64, BTreeSet<u32>>,
    /// Fields that only constructors fill, with the addresses of their text or
    /// data.
    kept: BTreeMap<usize, BTreeSet<u64>>,
}

/// A field of the program that an instruction uses.
fn field(a: &Assembly, i: &Insn) -> Option<usize> {
    let Operand::Token(token) = i.operand else { return None };
    match a.member(token)? {
        Member::Field(f) => f.own,
        _ => None,
    }
}

impl Found {
    fn read(&mut self, a: &Assembly, part: &Part) {
        let looked = crate::features::numbers();
        let constructor = [".ctor", ".cctor"].contains(&a.methods[part.index].name.as_str());
        for (n, i) in part.body.code.iter().enumerate() {
            let at = part.body.addr + u64::from(i.at);
            // The field that the next instructions fill with it, after a call
            // for tables.
            let mut steps = 0;
            if let Some(text) = a.string_of(i) {
                let text = String::from_utf16_lossy(&text);
                if text.chars().count() < crate::features::SHORTEST {
                    continue;
                }
                let entry = self.texts.entry(at).or_insert(Text { start: at, end: at, text, places: Vec::new() });
                entry.places.push((part.home, at));
                steps = 1;
            } else if let Operand::Int(v) = i.operand {
                if looked.contains(&(v as u32)) {
                    self.numbers.entry(part.home).or_default().insert(v as u32);
                }
            }
            let data = field(a, i).filter(|_| matches!(i.op, Op::Ldtoken | Op::Ldsfld | Op::Ldsflda)).and_then(|f| a.fields[f].data);
            if let Some(data) = data {
                self.uses.insert((data, part.home));
                steps = 2;
            }
            let filled = part.body.code.iter().skip(n + 1).take(steps).find(|i| matches!(i.op, Op::Stfld | Op::Stsfld));
            if let Some(f) = filled.filter(|_| constructor).and_then(|i| field(a, i)) {
                self.kept.entry(f).or_default().insert(data.unwrap_or(at));
            }
        }
    }

    /// Who uses a field uses what the constructors put there.
    fn follow(&mut self, a: &Assembly, part: &Part) {
        for i in part.body.code.iter().filter(|i| matches!(i.op, Op::Ldfld | Op::Ldsfld)) {
            for start in field(a, i).and_then(|f| self.kept.get(&f)).into_iter().flatten() {
                match self.texts.get_mut(start) {
                    Some(t) => t.places.push((part.home, part.body.addr + u64::from(i.at))),
                    None => _ = self.uses.insert((*start, part.home)),
                }
            }
        }
    }

    /// Texts with a name. Compilers copy them where the code uses them.
    fn constants(&mut self, a: &Assembly) {
        for i in 0..a.fields.len() {
            if let Some(super::attributes::Value::Text(text)) = a.constant_value(tables::FIELD, i as u32 + 1) {
                if text.chars().count() >= crate::features::SHORTEST {
                    let start = a.row_address(tables::FIELD, i);
                    self.texts.entry(start).or_insert(Text { start, end: start, text, places: Vec::new() });
                }
            }
        }
    }
}

/// The data that the file has for fields.
fn tables_of<'a>(a: &'a Assembly) -> Vec<(u64, Cow<'a, [u8]>)> {
    let size = |ty: &Type| match ty {
        Type::Named(TypeId::Own(t), _) => a.types[*t].layout.map_or(0, |l| l.1 as usize),
        _ => 8,
    };
    let all = a.fields.iter().filter_map(|f| {
        let bytes = a.image.bytes_at(f.data?);
        Some((f.data?, Cow::Borrowed(&bytes[..bytes.len().min(size(&f.ty))])))
    });
    all.collect()
}
