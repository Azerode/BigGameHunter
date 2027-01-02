//! The program model: functions, control flow and names, independent of the
//! source language.

use crate::arm64;
use crate::decompile::switch::{self, Jump};
use crate::guard::{self, Guarded};
use crate::exceptions::{Exceptions, Start, Way};
use crate::image::{Abi, Arch, Format, Image, SymbolKind};
use crate::classes::library::{self, Library};
use crate::classes::structs::{self, Structs};
use crate::classes::flow::Lead;
use crate::classes::{self, flow, Classes, Shapes};
use crate::ctype::{CType, Prototype};
use crate::project::{self, Declaration, Project, System};
use crate::outline::Outline;
use crate::packs::{self, Detection, LanguagePack};
use crate::progress;
use crate::signatures;
use crate::symbols::{Field, FunctionSymbols, Symbols, Variable};
use crate::x64::{Insn, Operand, RAX, RBP, RBX, RSP};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Limits that keep damaged or hostile files from exhausting memory.
const MAX_FUNCTION_INSTRUCTIONS: usize = 100_000;
const MAX_INSTRUCTIONS: usize = 4_000_000;

/// Set in made-up addresses that stand for imported variables and functions.
/// The other bits are the address of the import table entry.
pub const IMPORTED: u64 = 1 << 63;

/// Marks the address of a table of distances from the table itself, shown as
/// the table of addresses it stands for.
pub const RELATIVE: u64 = 1 << 62;

/// The position of a table marked with `RELATIVE`.
pub fn relative_table(addr: u64) -> Option<u64> {
    (addr >> 62 == 1).then_some(addr & !RELATIVE)
}

/// Address that one entry of a relative table stands for.
pub fn relative_entry(image: &Image, table: u64, index: u64) -> Option<u64> {
    let distance = image.read_uint(table + index * 4, 4)? as u32 as i32;
    let target = table.wrapping_add_signed(i64::from(distance));
    image.section_at(target).map(|_| target)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Found {
    User,
    Entry,
    Symbol,
    Export,
    Described,
    Table,
    Startup,
    Unwind,
    Called,
    Referenced,
}

impl Found {
    pub fn describe(self) -> &'static str {
        match self {
            Found::Entry => "entry point",
            Found::Symbol => "symbol",
            Found::Export => "export",
            Found::Described => "project tables",
            Found::Table => "table of a class",
            Found::Startup => "start-up code",
            Found::Unwind => "unwind table",
            Found::Called => "call",
            Found::Referenced => "reference",
            Found::User => "project",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SwitchTable {
    pub targets: Vec<u64>,
    /// When many values have the same code, their numbers in the table.
    pub map: Option<CaseMap>,
}

/// A table of bytes: for each value of a switch, which case it is.
#[derive(Debug, Clone)]
pub struct CaseMap {
    /// The table of addresses that follows.
    pub table: u64,
    pub addr: u64,
    pub cases: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct Function {
    pub addr: u64,
    pub name: String,
    pub found: Found,
    /// Instructions by address, limited to what control flow reaches.
    pub code: BTreeMap<u64, Insn>,
    /// Addresses where a block starts.
    pub leaders: BTreeSet<u64>,
    /// Switch tables, by address of the indirect jump.
    pub switches: BTreeMap<u64, SwitchTable>,
    /// Library function that this one is, or only forwards to.
    pub forwards: Option<String>,
    /// Part of a library.
    pub library: bool,
    pub returns: bool,
    /// Returns that only go to another place of the function, and where.
    pub detours: BTreeMap<u64, u64>,
    /// Calls after which errors go to another place of the function, and where.
    pub handlers: BTreeMap<u64, u64>,
    /// Calls inside a `try`, and where each type that is caught goes.
    pub ways: BTreeMap<u64, Vec<Way>>,
    /// Calls that go through a check of Windows. The code has what they do
    /// without it.
    pub guarded: BTreeMap<u64, Guarded>,
    /// Bytes that could not be decoded were reached.
    pub damaged: bool,
}

impl Function {
    /// An instruction as it is in the file, with a note when the code goes on as
    /// if it was another one.
    pub fn written(&self, addr: u64, insn: &Insn) -> String {
        match self.guarded.get(&addr) {
            Some(g) if !g.goes_there => format!("{}  ; only checks the next call", g.written),
            Some(g) => format!("{}  ; checks, then {insn}", g.written),
            None => insn.to_string(),
        }
    }

    pub fn instructions(&self) -> impl Iterator<Item = &Insn> {
        self.code.values()
    }

    /// Register that receives the return address, when that is all the function
    /// does. x86 code calls such helpers to learn its own position.
    pub fn position_register(&self) -> Option<u8> {
        let mut code = self.instructions().filter(|i| i.name != "endbr32");
        let (Some(load), Some(end), None) = (code.next(), code.next(), code.next()) else { return None };
        match (load.name, &load.operands[..]) {
            ("mov", [Operand::Reg(r), Operand::Mem(m)])
                if m.word == 4 && m.base == Some(RSP) && m.index.is_none() && m.disp == 0 && r.size == 4 && end.name == "ret" =>
            {
                Some(r.num)
            }
            _ => None,
        }
    }

    pub fn calls(&self) -> BTreeSet<u64> {
        self.instructions().filter(|i| i.name == "call").filter_map(Insn::target).collect()
    }
}

pub struct Program {
    pub image: Image,
    pub pack: &'static dyn LanguagePack,
    pub detection: Detection,
    /// What the program says about its own source.
    pub outline: Option<Outline>,
    /// What is known about its classes.
    pub classes: Classes,
    /// Where it keeps the objects of its libraries.
    pub library: Library,
    /// The structures that nothing describes.
    pub structs: Structs,
    /// Whole names of functions, as their author wrote them.
    pub titles: HashMap<u64, String>,
    pub symbols: Symbols,
    pub functions: BTreeMap<u64, Function>,
    /// Names of global variables, with their size when known.
    pub objects: BTreeMap<u64, (String, u64)>,
    /// Estimated size of variables whose symbol gives none.
    extents: HashMap<u64, u64>,
    symbol_names: HashMap<u64, String>,
    /// Functions that have names of several classes: the linker keeps only one
    /// of the functions with the same code.
    folded: HashSet<u64>,
    unwind_ends: BTreeMap<u64, u64>,
    /// Pieces of functions that the compiler moved away: start and end.
    parts: BTreeMap<u64, u64>,
    /// What the hidden cleaning calls: destructors that nothing else can reach.
    cleaning: BTreeSet<u64>,
    pub exceptions: Exceptions,
    /// Libraries included in the program, with the number of functions recognised.
    pub libraries: BTreeMap<String, usize>,
    /// Functions that come from them.
    recognised: HashMap<u64, String>,
    /// Whether the program came with symbols of its own.
    pub has_symbols: bool,
    /// What the user decided.
    pub project: Project,
    /// Functions and variables that have a name from the user.
    chosen: BTreeMap<u64, String>,
    /// Functions whose declaration comes from the user.
    declared: HashSet<u64>,
    /// Decisions that cannot be applied, and why.
    pub refused: Vec<String>,
    /// The program's own versions of functions that these libraries call.
    replaced: HashSet<u64>,
}

/// A variable with more of them is a table.
const MOST_FIELDS: u64 = 256;

impl Program {
    pub fn analyse(image: Image) -> Program {
        Program::with_signatures(image, Vec::new())
    }

    /// Also recognises other libraries than the usual ones.
    pub fn with_signatures(image: Image, signatures: Vec<signatures::Set>) -> Program {
        Program::with_project(image, signatures, Project::default())
    }

    /// Also applies what the user decided.
    pub fn with_project(mut image: Image, mut signatures: Vec<signatures::Set>, project: Project) -> Program {
        signatures.extend(signatures::included(&image));
        let (pack, detection) = packs::select(&image);
        pack.prepare(&mut image);
        for import in image.imports.values_mut() {
            if let Some(name) = pack.import_name(&import.name) {
                import.name = name.to_string();
            }
        }
        let mut symbol_names: HashMap<u64, String> = image.symbols.iter().map(|s| (s.addr, s.name.clone())).collect();
        let mut unwind_ends: BTreeMap<u64, u64> = image.unwind.iter().copied().collect();
        let exceptions = pack.exceptions(&image);
        let parts = image.pieces.iter().copied().collect();
        let mut symbols = Symbols::load(&image);
        // What the program describes completes the symbols.
        let types = &image.told.types;
        for (name, r) in &types.records {
            symbols.records.entry(name.clone()).or_insert_with(|| r.clone());
        }
        for (addr, f) in &types.functions {
            let known = symbols.functions.entry(*addr).or_insert_with(|| f.clone());
            if known.changed {
                *known = FunctionSymbols { name: known.name.clone(), size: known.size, ..f.clone() };
            }
        }
        for (addr, v) in &types.variables {
            symbols.variables.entry(*addr).or_insert_with(|| v.clone());
        }
        if !image.told.received.is_empty() {
            symbols.split(&image.told.received);
        }
        let public = symbols.publics.iter().filter(|p| p.2).map(|p| (p.0, &p.1));
        let mut folded = HashSet::new();
        for (addr, name) in public.chain(image.exports.iter().map(|e| (e.addr, &e.name))) {
            let first = symbol_names.entry(addr).or_insert_with(|| name.clone());
            let types = |n: &str| (pack.declared_types(n), pack.library_types(n, &image));
            if first != name && !folded.contains(&addr) && types(first) != types(name) {
                folded.insert(addr);
            }
        }
        for (&addr, f) in symbols.functions.iter().filter(|f| f.1.size > 0) {
            unwind_ends.entry(addr).or_insert(addr.saturating_add(f.size));
        }
        symbols.rename(&|name| pack.library_type(name, &image));
        let outline = pack.outline(&image);
        let classes = Classes::described(pack, &image);
        let mut program = Program {
            image,
            outline,
            classes,
            titles: HashMap::new(),
            symbols,
            pack,
            detection,
            functions: BTreeMap::new(),
            objects: BTreeMap::new(),
            extents: HashMap::new(),
            symbol_names,
            folded,
            unwind_ends,
            parts,
            cleaning: BTreeSet::new(),
            exceptions,
            libraries: BTreeMap::new(),
            recognised: HashMap::new(),
            replaced: HashSet::new(),
            library: Library::default(),
            structs: Structs::default(),
            has_symbols: false,
            project,
            chosen: BTreeMap::new(),
            declared: HashSet::new(),
            refused: Vec::new(),
        };
        program.has_symbols = !program.symbols.is_empty();
        program.read_project();
        for (&slot, import) in &program.image.imports {
            program.objects.insert(slot | IMPORTED, (shown(pack, &import.name), 8));
        }
        program.find_parts_for_exceptions();
        program.discover(&signatures);
        program.find_texts();
        program.check_project();
        program
    }

    /// Finds the code that only exceptions lead to, when it has its own frame: it
    /// is a part of the function whose exceptions it receives.
    fn find_parts_for_exceptions(&mut self) {
        /// Instructions to look at after each place.
        const MOST: usize = 400;
        let around = |a: u64| self.unwind_ends.range(..=a).next_back().map(|(s, e)| (*s, *e)).filter(|p| a < p.1);
        let mut parts: BTreeMap<u64, u64> = self.exceptions.cleaners.iter().filter_map(|a| around(*a)).collect();
        let mut called = BTreeSet::new();
        for (&start, &end) in &parts {
            let mut at = start;
            while let Some(i) = (at < end).then(|| self.decode(at)).flatten() {
                // These functions can end with the call.
                called.extend(i.target().filter(|t| matches!(i.name, "call" | "jmp") && !(start..end).contains(t)));
                at = i.end();
            }
        }
        let mut seen: HashSet<u64> = HashSet::new();
        for r in &self.exceptions.regions {
            let own = around(r.start);
            let caught = r.catches.iter().filter_map(|c| if let Start::Apart { address, .. } = c.place { Some(address) } else { None });
            let mut queue: Vec<u64> = r.cleaning.into_iter().chain(caught).collect();
            let mut left = MOST;
            while let Some(mut at) = queue.pop() {
                let Some(part) = around(at) else { continue };
                if Some(part) != own {
                    parts.insert(part.0, part.1);
                }
                // The jumps of this code stay in the function, or go to where the
                // compiler moved the rest.
                while left > 0 && at < part.1 && seen.insert(at) {
                    left -= 1;
                    let Some(i) = self.decode(at) else { break };
                    match i.name {
                        "call" => called.extend(i.target()),
                        "j" | "jmp" => queue.extend(i.target()),
                        _ => {}
                    }
                    if i.stops() {
                        break;
                    }
                    at = i.end();
                }
            }
        }
        // Two parts can lead to each other: what the program calls is a function.
        let first = |a: &u64| self.image.entry == Some(*a) || self.image.exports.iter().any(|e| e.addr == *a);
        parts.retain(|a, _| !first(a));
        self.parts.extend(parts);
        self.cleaning = called.into_iter().filter(|a| self.image.is_code(*a) && self.part_at(*a).is_none()).collect();
    }

    /// The part of a function around an address, when it has a frame of its own.
    pub fn part_at(&self, address: u64) -> Option<(u64, u64)> {
        self.parts.range(..=address).next_back().map(|p| (*p.0, *p.1)).filter(|p| address < p.1)
    }

    /// Declarations take the way of the symbols, and win over them.
    fn read_project(&mut self) {
        let system = System { abi: self.image.abi, format: self.image.format };
        let mut refused = Vec::new();
        for (tag, text) in &self.project.structures {
            let known = |n: &str| self.pack.library_type(n, &self.image).is_some();
            match project::structure(text, system, &self.symbols, &known) {
                Ok((name, record)) => drop(self.symbols.records.insert(name, record)),
                Err(e) => refused.push(format!("{tag}: {e}")),
            }
        }
        let sources = [("function", &self.project.functions), ("variable", &self.project.variables)];
        let all = sources.iter().flat_map(|(kind, list)| list.iter().map(move |(a, text)| (*kind, *a, text)));
        for (kind, addr, text) in all {
            let known = |n: &str| self.pack.library_type(n, &self.image).is_some();
            let read = match is_identifier(text) {
                true => Ok(None),
                false => project::declaration(text, system, &self.symbols, &known).map(Some),
            };
            let inside = if kind == "function" { self.image.is_code(addr) } else { self.image.section_at(addr).is_some() };
            let name = match read {
                _ if !inside => Err(format!("the program has no {kind} there")),
                Ok(None) => Ok(text.clone()),
                Ok(Some(Declaration::Function { name, result, params, variadic })) if kind == "function" => {
                    let f = self.symbols.functions.entry(addr).or_default();
                    f.name = name.clone();
                    f.result = Some(result);
                    f.params = params;
                    f.variadic = variadic;
                    f.changed = false;
                    self.declared.insert(addr);
                    Ok(name)
                }
                Ok(Some(Declaration::Variable(v))) if kind == "variable" => {
                    let name = v.name.clone();
                    if self.symbols.size(&v.t) == 0 {
                        Err(format!("the size of {} is not known", v.t.name()))
                    } else {
                        self.symbols.variables.insert(addr, v);
                        Ok(name)
                    }
                }
                Ok(Some(_)) => Err(format!("this is not the declaration of a {kind}")),
                Err(e) => Err(e),
            };
            match name {
                Ok(n) if self.chosen.values().any(|o| *o == n) => refused.push(format!("0x{addr:x}: the name `{n}` is used twice")),
                Ok(n) => {
                    if let Some(f) = self.symbols.functions.get_mut(&addr) {
                        f.name.clone_from(&n);
                    }
                    if let Some(v) = self.symbols.variables.get_mut(&addr) {
                        v.name.clone_from(&n);
                    }
                    self.chosen.insert(addr, n);
                }
                Err(e) => refused.push(format!("0x{addr:x}: {e}")),
            }
        }
        self.refused = refused;
    }

    /// Tells which decisions concern nothing that the program has.
    fn check_project(&mut self) {
        let mut refused = Vec::new();
        for addr in self.project.functions.keys().filter(|a| self.chosen.contains_key(a)) {
            match self.functions.get_mut(addr) {
                Some(Function { forwards: Some(name), .. }) => {
                    refused.push(format!("0x{addr:x}: this function only leads to `{name}`, of a library"));
                }
                Some(f) => f.library = false,
                None => refused.push(format!("0x{addr:x}: no function starts there")),
            }
        }
        for addr in self.project.locals.keys().filter(|a| !self.functions.contains_key(a)) {
            refused.push(format!("0x{addr:x}: no function starts there"));
        }
        self.refused.extend(refused);
    }

    /// Whether the user declared a function.
    pub fn is_declared(&self, addr: u64) -> bool {
        self.declared.contains(&addr)
    }

    pub fn decode(&self, at: u64) -> Option<Insn> {
        self.image.instruction(at)
    }

    /// Name of the import reached by a stub that only jumps to it.
    fn forwarded_import(&self, addr: u64) -> Option<String> {
        if self.image.arch == Arch::Arm64 {
            let mut known = arm64::Addresses::default();
            let slot = std::cell::Cell::new(None);
            for i in 0..5 {
                let at = addr.checked_add(i * 4)?;
                match arm64::decode(self.decode(at)?.word, at) {
                    arm64::Op::JumpRegister(_) => return self.image.imports.get(&slot.get()?).map(|i| i.name.clone()),
                    // Only the few instructions that compute the address.
                    op @ (arm64::Op::Address { .. } | arm64::Op::AddSub { .. } | arm64::Op::Access(_)) => {
                        known.step(&op, &|a| {
                            slot.set(Some(a));
                            None
                        });
                    }
                    arm64::Op::Hint(_) => {}
                    _ => return None,
                }
            }
            return None;
        }
        if let Some(name) = self.pack.found_later(&self.image, addr) {
            return Some(name);
        }
        let mut at = addr;
        for _ in 0..2 {
            let insn = self.decode(at)?;
            match (insn.name, insn.operands.first()) {
                ("endbr64" | "endbr32", _) => at = insn.end(),
                ("jmp", Some(Operand::Mem(m))) if m.rip => {
                    return self.image.imports.get(&(m.disp as u64)).map(|i| i.name.clone());
                }
                ("jmp", Some(Operand::Mem(m))) if m.base == Some(RBX) && m.index.is_none() => {
                    let slot = self.image.got?.wrapping_add(m.disp as u64) & 0xffff_ffff;
                    return self.image.imports.get(&slot).map(|i| i.name.clone());
                }
                _ => return None,
            }
        }
        None
    }

    fn discover(&mut self, signatures: &[signatures::Set]) {
        // The names of the user come first.
        let mut names: BTreeMap<u64, String> = self.chosen.clone();
        let mut starts: BTreeMap<u64, Found> = BTreeMap::new();
        for addr in self.project.functions.keys().filter(|a| names.contains_key(a)) {
            starts.insert(*addr, Found::User);
        }
        for (addr, name) in names.iter().filter(|n| self.project.variables.contains_key(n.0)) {
            let symbol = self.image.symbols.iter().find(|s| s.addr == *addr && matches!(s.kind, SymbolKind::Object));
            self.objects.insert(*addr, (name.clone(), symbol.map_or(0, |s| s.size)));
        }
        let mut add = |addr: u64, how: Found| {
            let entry = starts.entry(addr).or_insert(how);
            *entry = (*entry).min(how);
        };
        for (list, how) in [(&self.image.symbols, Found::Symbol), (&self.image.exports, Found::Export)] {
            for s in list.iter() {
                match s.kind {
                    SymbolKind::Function if self.image.is_code(s.addr) => {
                        add(s.addr, how);
                        names.entry(s.addr).or_insert_with(|| s.name.clone());
                    }
                    SymbolKind::Object => {
                        self.objects.entry(s.addr).or_insert_with(|| (shown(self.pack, &s.name), s.size));
                    }
                    _ => {}
                }
            }
        }
        for (&addr, f) in &self.symbols.functions {
            if self.image.is_code(addr) {
                add(addr, Found::Symbol);
                // The encoded name says more than the plain one.
                let encoded = self.symbol_names.get(&addr).filter(|n| self.pack.readable(n).is_some());
                names.entry(addr).or_insert_with(|| encoded.unwrap_or(&f.name).clone());
            }
        }
        // Compilers only list some of the data here, so what follows can be anything.
        let mut lone: HashSet<u64> = HashSet::new();
        for k in self.outline.iter().flat_map(|o| &o.functions) {
            add(k.addr, Found::Described);
            names.entry(k.addr).or_insert_with(|| k.name.clone());
        }
        for (addr, name, function) in &self.symbols.publics {
            if *function && self.image.is_code(*addr) {
                add(*addr, Found::Symbol);
                names.entry(*addr).or_insert_with(|| name.clone());
            } else if !function && self.image.section_at(*addr).is_some_and(|s| !s.exec) {
                self.objects.entry(*addr).or_insert_with(|| {
                    lone.insert(*addr);
                    (shown(self.pack, name), 0)
                });
            }
        }
        for (&addr, v) in &self.symbols.variables {
            self.objects.insert(addr, (v.name.clone(), self.symbols.size(&v.t)));
        }
        let starts_of_objects: Vec<u64> = self.objects.keys().copied().collect();
        for (i, &start) in starts_of_objects.iter().enumerate() {
            if let Some(section) = self.image.section_at(start).filter(|_| !lone.contains(&start)) {
                let limit = section.addr + section.size;
                let next = starts_of_objects.get(i + 1).copied().unwrap_or(limit);
                let size = next.min(limit) - start;
                self.extents.insert(start, table_size(&self.image, start, size).unwrap_or(size));
            }
        }
        if let Some(entry) = self.image.entry {
            add(entry, Found::Entry);
        }
        for addr in self.classes.functions().filter(|a| self.image.is_code(*a)) {
            add(addr, Found::Table);
        }
        self.name_tables();
        for &(start, _) in &self.image.unwind {
            // Linker stubs have unwind entries that cover many stubs at once.
            if self.image.section_at(start).is_some_and(|s| s.exec && !s.name.starts_with(".plt")) {
                add(start, Found::Unwind);
            }
        }

        starts.retain(|a, _| !self.parts.contains_key(a));

        // Functions that never return change the control flow of their callers,
        // so exploration repeats until that set is stable.
        let mut no_return: HashSet<u64> = HashSet::new();
        for round in 0..4 {
            for &addr in &self.cleaning {
                starts.entry(addr).or_insert(Found::Called);
            }
            self.explore_all(&mut starts, &no_return);
            progress::READ.reached(round + 1, 8);
            if round == 0 {
                self.recognise(signatures, &mut names);
                for (addr, name) in self.pack.find_functions(self) {
                    names.entry(addr).or_insert(name);
                    let how = starts.entry(addr).or_insert(Found::Startup);
                    *how = (*how).min(Found::Startup);
                }
                if self.pack.has_classes() {
                    self.classes.list = classes::complete(self);
                }
                self.name_tables();
                for addr in self.classes.functions().filter(|a| self.image.is_code(*a)) {
                    let how = starts.entry(addr).or_insert(Found::Table);
                    *how = (*how).min(Found::Table);
                }
                self.find_parts(&starts);
                // Starts that were only guessed may lie inside a function that is now whole.
                starts.retain(|a, how| !self.parts.contains_key(a) && *how != Found::Called);
            }
            let found: HashSet<u64> = self.functions.values().filter(|f| !f.returns).map(|f| f.addr).collect();
            if found == no_return && round > 0 {
                break;
            }
            no_return = found;
        }
        if self.pack.has_classes() {
            let known = std::mem::take(&mut self.classes);
            self.classes = classes::find_methods(self, known);
        }
        self.assign_names(&names);
        for (addr, library) in &self.image.told.included {
            if self.functions.contains_key(addr) {
                *self.libraries.entry(library.to_string()).or_default() += 1;
            }
        }
        self.mark_library();
        self.find_objects();
    }

    /// Follows the objects of the classes, and describes them like symbols do.
    fn find_objects(&mut self) {
        self.classes.add_missing_tables();
        self.classes.shapes = Shapes::new(&self.classes);
        self.add_library_structures();
        let traces = flow::traces(self);
        self.library = library::find(self, &traces);
        let mut flow = flow::find(self, &traces);
        // Symbols know the names of the fields. Those of the runtime alone do
        // not count.
        flow.shown = self.classes.methods.keys().all(|a| self.described(*a).is_none());
        if flow.shown {
            let word = self.image.abi.word();
            for (name, record) in self.classes.records(&flow, &self.symbols, word) {
                self.symbols.records.entry(name).or_insert(record);
            }
            for (&addr, lead) in &flow.globals {
                // The elements of an array can be of several classes.
                let end = self.objects.get(&addr).map_or(addr, |o| addr.saturating_add(o.1)).max(addr + 1);
                let mut others = flow.globals.range(addr + 1..end).map(|o| *o.1);
                let common = others.try_fold(*lead, |a, b| {
                    let class = self.classes.common(a.class, b.class).filter(|_| a.depth == b.depth)?;
                    Some(Lead { class, ..a })
                });
                if let Some(lead) = common {
                    self.describe_variable(addr, self.classes.lead_type(&lead));
                }
            }
        }
        self.classes.flow = flow;
        if structs::wanted(self) {
            let mut found = structs::find(self, &traces);
            self.add_stored_addresses(&mut found);
            self.symbols.records.extend(found.records.iter().map(|(n, r)| (n.clone(), r.clone())));
            for (&addr, t) in found.objects.iter().chain(&found.globals) {
                self.describe_variable(addr, t.clone());
            }
            self.structs = found;
        }
    }

    /// A variable can hold an address in a part of its structure that no function
    /// uses. It is a field as well, or the value of the variable would lack it.
    fn add_stored_addresses(&self, found: &mut Structs) {
        let word = u64::from(self.image.abi.word());
        for (addr, t) in &found.objects {
            let CType::Record(name) = t else { continue };
            let Some(record) = found.records.get_mut(name).filter(|r| !r.union) else { continue };
            let size = |f: &Field| self.symbols.size(&f.t).max(1);
            for at in (0..record.size.min(MOST_FIELDS * word)).step_by(word as usize) {
                let free = at + word <= record.size && record.fields.iter().all(|f| f.offset >= at + word || f.offset + size(f) <= at);
                let holds = |place: u64| self.image.read_uint(place, word).is_some_and(|v| v != 0 && self.image.is_address(place, v));
                if free && holds(addr + at) {
                    let i = record.fields.partition_point(|f| f.offset < at);
                    record.fields.insert(i, Field { name: format!("field_{at}"), offset: at, t: CType::Void.pointer(), bits: None });
                }
            }
        }
    }

    /// Makes one variable of those that are the fields of a structure of a
    /// library: its size is sure.
    fn join_objects(&mut self, addr: u64, t: &CType) {
        let Some(end) = addr.checked_add(self.symbols.size(t)).filter(|end| *end > addr + 1) else { return };
        let mut inside = self.objects.range(addr + 1..end).map(|o| *o.0).peekable();
        let named = |a: u64| self.symbol_names.contains_key(&a) || self.symbols.variables.contains_key(&a);
        let apart = self.objects.range(..addr).next_back().is_none_or(|(a, o)| a.saturating_add(o.1) <= addr);
        let fits = self.image.section_at(addr).is_some_and(|s| end <= s.addr.saturating_add(s.size));
        if inside.peek().is_none() || !apart || !fits || self.symbols.variables.contains_key(&addr) || self.objects.range(addr + 1..end).any(|(a, o)| named(*a) || a.saturating_add(o.1) > end) {
            return;
        }
        let inside: Vec<u64> = inside.collect();
        inside.iter().for_each(|a| drop(self.objects.remove(a)));
        if let Some(o) = self.objects.get_mut(&addr) {
            o.1 = end - addr;
        }
    }

    /// Gives a type to a variable that has none.
    fn describe_variable(&mut self, addr: u64, t: CType) {
        let own = self.image.section_at(addr).is_some_and(|s| !s.exec) && !self.image.imports.contains_key(&addr);
        let sure = own && matches!(&t, CType::Record(n) if self.pack.library_type(n, &self.image).is_some());
        if sure {
            self.join_objects(addr, &t);
        }
        let start = self.object_containing(addr).unwrap_or(addr);
        let size = self.symbols.size(&t);
        // Another variable can have a part of what looks like a structure.
        let next = self.objects.range(addr + 1..).next().map(|o| *o.0);
        let known = self.objects.get(&addr).map_or(0, |o| o.1);
        if !own || start != addr || self.symbols.variables.contains_key(&addr) || !t.is_pointer() && (known > 0 && known < size || next.is_some_and(|n| n - addr < size)) {
            return;
        }
        if !sure && !t.is_pointer() && known == 0 && next.is_none_or(|n| n - addr > 2 * size) {
            // It can be longer, or an array.
            return;
        }
        // Several of them, one after the other.
        let count = if t.is_pointer() && size > 0 && known % size == 0 { known / size } else { 1 };
        let t = if count > 1 { CType::Array(Box::new(t), count) } else { t };
        let object = self.objects.entry(addr).or_insert_with(|| (format!("g_{addr:x}"), size));
        object.1 = object.1.max(if t.is_pointer() || count > 1 { 0 } else { size });
        let name = object.0.clone();
        self.symbols.variables.insert(addr, Variable { name, t });
    }

    /// The structures and the variables of the libraries, from the symbols of the
    /// program. Symbols that describe its functions already have them.
    fn add_library_structures(&mut self) {
        let (pack, image) = (self.pack, &self.image);
        // The start-up code can be the only part that symbols describe.
        let named = self.symbol_names.keys().filter(|a| self.functions.contains_key(a)).count();
        let described = self.symbols.functions.len() * 2 > named;
        let own = self.symbol_names.values().filter(|_| !described);
        let mut found = Vec::new();
        for symbol in image.imports.values().map(|i| &i.name).chain(own) {
            found.extend(pack.structures(symbol, image));
        }
        for s in found {
            if self.classes.of_structure(&s.name).is_none() {
                self.symbols.records.entry(s.name.clone()).or_insert(s.record);
            }
            if !s.short.is_empty() && !described {
                self.library.names.insert(s.name, s.short);
            }
        }
        // The included library can have symbols that the rest does not.
        let told = &image.told;
        let all = self.functions.keys().filter(|a| !told.included.contains_key(a));
        let (with, without): (Vec<u64>, Vec<u64>) = all.partition(|a| self.symbols.functions.contains_key(a) && !told.types.functions.contains_key(a));
        if with.len() <= without.len() {
            self.library.names.extend(told.types.short.clone());
        }
        let imported = image.imports.iter().map(|(a, i)| (*a | IMPORTED, &i.name));
        let variables: Vec<(u64, CType)> = imported.chain(self.symbol_names.iter().map(|(a, n)| (*a, n))).filter_map(|(a, n)| Some((a, pack.library_variable(n, image)?))).collect();
        for (addr, t) in variables {
            let Some((name, _)) = self.objects.get(&addr) else { continue };
            self.symbols.variables.entry(addr).or_insert(Variable { name: name.clone(), t });
            self.library.variables.insert(addr);
        }
    }

    /// Names the tables of classes, for those without a symbol.
    fn name_tables(&mut self) {
        let word = u64::from(self.image.abi.word());
        for c in &self.classes.list {
            if let Some(address) = c.described {
                self.objects.entry(address).or_insert_with(|| (format!("{}_type", c.short), 2 * word));
            }
            for t in &c.tables {
                let around = self.objects.range(..=t.address).next_back().map(|(a, o)| (*a, o.1));
                match around {
                    Some((start, _)) if start == t.address => continue,
                    // Symbols put all the tables of a class together, with what
                    // comes before each one.
                    Some((start, size)) if t.address - start < size => drop(self.objects.remove(&start)),
                    _ => {}
                }
                let part = if t.offset == 0 { String::new() } else { format!("_{}", t.offset) };
                self.objects.insert(t.address, (format!("{}_methods{part}", c.short), t.slots.len() as u64 * word));
            }
        }
    }

    /// The name of a function in the symbols, before it is made readable.
    pub fn raw_name(&self, addr: u64) -> Option<&str> {
        self.symbol_names.get(&addr).map(String::as_str)
    }

    /// The same, when what it says about the types is sure.
    pub fn typed_name(&self, addr: u64) -> Option<&str> {
        self.raw_name(addr).filter(|_| !self.folded.contains(&addr))
    }

    /// Whether a function seems to start at an address.
    pub fn can_start(&self, addr: u64) -> bool {
        self.may_start(addr)
    }

    /// Names the functions and variables of known libraries.
    fn recognise(&mut self, signatures: &[signatures::Set], names: &mut BTreeMap<u64, String>) {
        let starts: Vec<u64> = self.functions.keys().copied().collect();
        let found = signatures::search(&self.image, signatures, &starts);
        for (addr, (name, set)) in found.names.into_iter().filter(|n| !self.chosen.contains_key(&n.0)) {
            let name = names.entry(addr).or_insert(name).clone();
            self.symbol_names.entry(addr).or_insert_with(|| name.clone());
            if set.is_none() {
                self.replaced.insert(addr);
            }
            // Start-up code calls the functions that the program must have.
            let Some(set) = set.filter(|_| self.pack.role(&name, &self.image).is_none()) else { continue };
            *self.libraries.entry(signatures[set].library.clone()).or_default() += 1;
            self.recognised.insert(addr, name);
        }
        for (addr, name) in found.data {
            if self.pack.library_object(&name).is_some() && self.object_containing(addr).is_none() {
                self.objects.insert(addr, (name, self.image.abi.word().into()));
            }
        }
    }

    /// Functions without a name that some functions of a library call, directly or
    /// not.
    fn reached_by_library(&self, mut queue: Vec<u64>) -> HashSet<u64> {
        let mut out = HashSet::new();
        while let Some(addr) = queue.pop() {
            for t in self.functions.get(&addr).map(Function::calls).unwrap_or_default() {
                let unnamed = !self.symbol_names.contains_key(&t) && self.functions.get(&t).is_some_and(|f| f.name.starts_with("sub_"));
                if unnamed && out.insert(t) {
                    queue.push(t);
                }
            }
        }
        out
    }

    /// Library code can only call library code, and a linker puts it together.
    /// This finds the functions without a signature of their own.
    fn mark_library(&mut self) {
        /// Functions looked at on each side, and those that must be known.
        const AROUND: usize = 100;
        const KNOWN: usize = 10;
        /// Functions of the code that starts a program, at most.
        const START: usize = 16;
        if self.recognised.len() < 2 * KNOWN {
            return;
        }
        let reached = self.reached_by_library(self.recognised.keys().copied().collect());
        let starts: Vec<u64> = self.functions.keys().copied().collect();
        let known: Vec<bool> = starts.iter().map(|a| self.recognised.contains_key(a) || reached.contains(a)).collect();
        let count = |part: &[bool]| part.iter().filter(|k| **k).count();
        let mut found: Vec<u64> = Vec::new();
        for (i, &addr) in starts.iter().enumerate() {
            let (before, after) = (&known[i.saturating_sub(AROUND)..i], &known[i + 1..(i + 1 + AROUND).min(known.len())]);
            if !known[i] && count(before) >= KNOWN && count(after) >= KNOWN.min(after.len().div_ceil(2)) {
                found.push(addr);
            }
        }
        let more = self.reached_by_library(found.clone());
        let found: BTreeSet<u64> = found.into_iter().chain(reached.iter().copied()).chain(more).collect();
        for a in &found {
            let named = self.functions.get(a).is_some_and(|f| self.pack.role(&f.name, &self.image).is_some());
            if let Some(f) = self.functions.get_mut(a).filter(|_| !named) {
                f.library = f.forwards.is_none();
            }
        }
        // A linker keeps the parts of a program together. Small programs are so
        // close to the library that the count above takes them too.
        let known = |p: &Program, a: u64| p.recognised.contains_key(&a) || reached.contains(&a);
        let mut queue: Vec<u64> = self.image.exports.iter().map(|s| s.addr).filter(|a| self.functions.contains_key(a) && !known(self, *a)).collect();
        queue.extend(self.functions.values().filter(|f| self.pack.role(&f.name, &self.image).is_some()).map(|f| f.addr));
        // The program itself follows the code that starts it.
        let start = self.image.entry.into_iter().flat_map(|e| self.functions.range(e + 1..).take(START));
        queue.extend(start.map(|f| *f.0).filter(|a| !known(self, *a)));
        while let Some(addr) = queue.pop() {
            let next = self.functions.range(addr + 1..).next().map(|f| *f.0);
            let previous = self.functions.range(..addr).next_back().map(|f| *f.0);
            for t in next.into_iter().chain(previous).chain([addr]).filter(|t| !known(self, *t)).collect::<Vec<_>>() {
                if let Some(f) = self.functions.get_mut(&t).filter(|f| f.library && !self.image.told.included.contains_key(&t)) {
                    f.library = false;
                    queue.push(t);
                }
            }
        }
        // What the program itself calls is worth reading, whoever wrote it.
        let called: BTreeSet<u64> = self.own_functions().flat_map(|f| f.instructions().filter_map(Insn::target)).collect();
        for t in called {
            if let Some(f) = self.functions.get_mut(&t).filter(|_| !self.recognised.contains_key(&t) && !self.image.told.included.contains_key(&t)) {
                f.library = false;
            }
        }
    }

    /// Compilers move rarely used code out of its function. Such a piece has its
    /// own unwind entry, but it is only reached by jumps from one function.
    fn find_parts(&mut self, starts: &BTreeMap<u64, Found>) {
        let mut called: HashSet<u64> = HashSet::new();
        // Functions that jump to each start, and whether a condition decides it.
        let mut jumps: HashMap<u64, (BTreeSet<u64>, bool)> = HashMap::new();
        for f in self.functions.values() {
            for i in f.instructions() {
                let Some(t) = i.target() else { continue };
                if i.name == "call" {
                    called.insert(t);
                } else if t != f.addr && starts.contains_key(&t) {
                    let entry = jumps.entry(t).or_default();
                    entry.0.insert(f.addr);
                    entry.1 |= i.name == "j";
                }
            }
        }
        for (&start, &how) in starts {
            let Some((from, conditional)) = jumps.get(&start) else { continue };
            let Some(&end) = self.unwind_ends.get(&start) else { continue };
            let Some(&parent) = from.iter().next().filter(|_| from.len() == 1) else { continue };
            let cold = self.symbol_names.get(&start).is_some_and(|n| n.contains(".cold"));
            // Code that jumps back into the middle of its function is a piece of it.
            let returns = self.functions.get(&start).is_some_and(|f| {
                let inside = |t: u64| self.functions[&parent].code.contains_key(&t) && t != parent;
                f.instructions().filter_map(Insn::target).any(inside)
            });
            let unnamed = how == Found::Unwind && (*conditional || returns);
            if (cold || unnamed) && !called.contains(&start) {
                self.parts.insert(start, end);
            }
        }
    }

    fn explore_all(&mut self, starts: &mut BTreeMap<u64, Found>, no_return: &HashSet<u64>) {
        self.functions.clear();
        let mut total = 0;
        let mut queue: Vec<u64> = starts.keys().rev().copied().collect();
        // Functions that only appear in the data, such as those of a table of
        // commands. Code explored before shows which places are inside others.
        let mut listed = self.listed_in_data().into_iter();
        loop {
            let Some(addr) = queue.pop() else {
                let inside = |t: u64| self.functions.range(..=t).rev().take(8).any(|(_, f)| f.code.contains_key(&t));
                let Some(t) = listed.find(|&t| !starts.contains_key(&t) && !inside(t) && !self.parts.contains_key(&t)) else { break };
                starts.insert(t, Found::Referenced);
                queue.push(t);
                continue;
            };
            if self.functions.contains_key(&addr) || total > MAX_INSTRUCTIONS {
                continue;
            }
            let how = starts[&addr];
            let function = self.explore(addr, how, starts, no_return);
            total += function.code.len();
            let mut references = Vec::new();
            if self.image.arch == Arch::Arm64 {
                references.extend(self.addresses_taken(&function).into_iter().map(|a| (a, Found::Referenced)));
            }
            for insn in function.instructions() {
                if let (true, Some(t)) = (matches!(insn.name, "call" | "jmp"), insn.target()) {
                    if !function.code.contains_key(&t) && !self.image.told.blocks.contains_key(&t) {
                        references.push((t, Found::Called));
                    }
                }
                // The address of a function used as a value, such as a callback.
                let address = match (insn.name, &insn.operands[..]) {
                    _ if insn.word != 0 => continue,
                    ("lea", [_, Operand::Mem(m)]) if m.rip => m.disp as u64,
                    ("lea", [_, Operand::Mem(m)]) if m.index.is_none() => match self.image.got {
                        Some(base) if m.base.is_some() => base.wrapping_add(m.disp as u64) & 0xffff_ffff,
                        _ => continue,
                    },
                    ("mov", [_, Operand::Imm(v)]) | ("push", [Operand::Imm(v)]) if *v > 0xffff => *v as u64,
                    _ => continue,
                };
                if function.code.contains_key(&address) || !self.image.is_code(address) {
                    continue;
                }
                let bytes = self.image.bytes_at(address);
                let prologue: &[&[u8]] = match self.image.abi {
                    Abi::X86 => &[&[0x55], &[0xf3, 0x0f, 0x1e, 0xfb], &[0x83, 0xec], &[0x53], &[0x56], &[0x57], &[0x8b, 0xff]],
                    _ => &[&[0x55], &[0xf3, 0x0f, 0x1e, 0xfa], &[0x48, 0x83, 0xec], &[0x53]],
                };
                // A step that jumps to a function of the symbols.
                let step = bytes.first() == Some(&0xe9)
                    && self.decode(address).and_then(|i| i.target()).is_some_and(|t| self.symbols.functions.contains_key(&t));
                // The tables for exceptions say where the functions they know end.
                let inside = self.unwind_ends.range(..address).next_back().is_some_and(|(_, end)| address < *end);
                if inside {
                    continue;
                }
                if step || prologue.iter().any(|p| bytes.starts_with(p)) || self.may_start(address) {
                    references.push((address, Found::Referenced));
                }
            }
            for (t, how) in references {
                let listed = how == Found::Referenced && !self.image.told.included.is_empty();
                let table = listed || how == Found::Referenced && self.parts.contains_key(&t) || how == Found::Referenced && self.outline.as_ref().is_some_and(|o| !o.has_code(t));
                if self.image.is_code(t) && !table && !starts.contains_key(&t) && !self.inside_described(t) {
                    starts.insert(t, how);
                    queue.push(t);
                }
            }
            self.functions.insert(addr, function);
        }
    }

    /// Places in the code whose address is in the data, and where a function
    /// seems to start.
    fn listed_in_data(&self) -> BTreeSet<u64> {
        let image = &self.image;
        if image.told.complete {
            return BTreeSet::new();
        }
        let word = image.abi.word() as usize;
        let tables = self.switch_tables();
        let mut out = BTreeSet::new();
        for s in image.sections.iter().filter(|s| !s.exec && s.data.len() >= word) {
            let mut in_table = false;
            for at in (0..=s.data.len() - word).step_by(word) {
                let value = s.data[at..at + word].iter().rev().fold(0, |v, &b| v << 8 | u64::from(b));
                let code = image.is_code(value);
                in_table = code && (in_table || tables.contains(&(s.addr + at as u64)));
                let table = self.outline.as_ref().is_some_and(|o| !o.has_code(value));
                if code && !in_table && !table && self.may_start(value) && !self.inside_described(value) {
                    out.insert(value);
                }
            }
        }
        // The tables for exceptions give the limits of the functions they know.
        out.retain(|t| !self.unwind_ends.range(..t).next_back().is_some_and(|(_, end)| t < end));
        out
    }

    /// Tables of addresses that x86 and x64 code jumps through. They lead inside
    /// functions.
    fn switch_tables(&self) -> HashSet<u64> {
        let mut out = HashSet::new();
        if self.image.arch == Arch::Arm64 {
            return out;
        }
        for s in self.image.sections.iter().filter(|s| s.exec) {
            for (i, w) in s.data.windows(7).enumerate() {
                // jmp or mov, with an address made of a fixed part and an index
                if !matches!(w[0], 0xff | 0x8b) || w[1] & 0xc7 != 4 || w[2] & 7 != 5 {
                    continue;
                }
                let register = |w: &[u8]| w[0] == 0xff && w[1] & 0xf8 == 0xe0;
                let after = &s.data[i + 7..(i + 20).min(s.data.len())];
                if if w[0] == 0xff { w[1] >> 3 == 4 } else { after.windows(2).any(register) } {
                    out.insert(u64::from(u32::from_le_bytes([w[3], w[4], w[5], w[6]])));
                }
            }
        }
        out
    }

    /// Whether the bytes around an address look like the start of a function.
    fn may_start(&self, addr: u64) -> bool {
        let Some(s) = self.image.section_at(addr) else { return false };
        let at = (addr - s.addr) as usize;
        let (Some(before), Some(code)) = (s.data.get(..at), s.data.get(at..)) else { return false };
        if self.image.arch == Arch::Arm64 {
            let word = |b: &[u8]| b.first_chunk::<4>().map(|b| u32::from_le_bytes(*b));
            // ret, b, br, nop, nothing, and bl to a function that never returns
            let ends = |w: u32| matches!(w, 0xd65f_03c0 | 0xd503_201f | 0) || w >> 26 & 0x1f == 5 || w & 0xffff_fc1f == 0xd61f_0000;
            return addr % 4 == 0 && word(code).is_some_and(|w| w != 0) && before.last_chunk::<4>().is_none_or(|b| word(b).is_some_and(ends));
        }
        // Filling between two functions, which only leads to the next one.
        const FILLING: &[&[u8]] = &[&[0, 0], &[0xcc], &[0x66, 0x90], &[0x0f, 0x1f], &[0x66, 0x0f, 0x1f], &[0x2e, 0x8d], &[0x66, 0x66], &[0x66, 0x2e], &[0x2e, 0x0f, 0x1f]];
        if addr % 16 != 0 && FILLING.iter().any(|p| code.starts_with(p)) {
            return false;
        }
        const PADDING: &[&[u8]] = &[
            &[0xc3],
            &[0xcc],
            &[0x90],
            &[0x66, 0x90],
            &[0x0f, 0x1f, 0x00],
            &[0x0f, 0x1f, 0x40, 0x00],
            &[0x0f, 0x1f, 0x44, 0x00, 0x00],
            &[0x0f, 0x1f, 0x80, 0x00, 0x00, 0x00, 0x00],
            &[0x0f, 0x1f, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00],
            &[0x8d, 0x76, 0x00],
            &[0x8d, 0xb6, 0x00, 0x00, 0x00, 0x00],
            &[0x8d, 0xb4, 0x26, 0x00, 0x00, 0x00, 0x00],
            &[0x8d, 0x74, 0x26, 0x00],
        ];
        // The function before can also end with a jump, or with a call that never returns.
        let left = before.len() >= 5 && matches!(before[at - 5], 0xe8 | 0xe9) && {
            let distance = i32::from_le_bytes([before[at - 4], before[at - 3], before[at - 2], before[at - 1]]);
            self.image.is_code(addr.wrapping_add(i64::from(distance) as u64))
        };
        let cleans = before.len() >= 3 && before[at - 3] == 0xc2 && before[at - 1] == 0;
        let short = before.len() >= 2 && before[at - 2] == 0xeb;
        before.is_empty() || left || cleans || short || PADDING.iter().any(|p| before.ends_with(p))
    }

    /// Whether a function is a copy that the compiler specialised: a dot in its
    /// name says so. It can receive something else than what the symbols tell.
    pub fn is_specialised(&self, addr: u64) -> bool {
        self.symbol_names.get(&addr).is_none_or(|n| n.contains('.'))
    }

    /// Whether the symbols put an address in the middle of a function.
    fn inside_described(&self, addr: u64) -> bool {
        self.symbols.functions.range(..addr).next_back().is_some_and(|(start, f)| addr - start < f.size)
    }

    /// Function behind another one that only jumps to it, under the same name.
    /// Linkers add such steps to replace functions more easily.
    pub fn behind(&self, addr: u64) -> Option<u64> {
        let f = self.functions.get(&addr).filter(|f| f.code.len() == 1 && f.forwards.is_none())?;
        let t = f.instructions().next().filter(|i| i.name == "jmp")?.target().filter(|t| *t != addr)?;
        let target = self.symbols.functions.get(&t).filter(|_| self.functions.contains_key(&t))?;
        let own = self.symbol_names.get(&addr).or_else(|| Some(&self.image.exports.iter().find(|e| e.addr == addr)?.name));
        own.is_none_or(|n| shown(self.pack, n) == shown(self.pack, &target.name)).then_some(t)
    }

    /// Functions whose address ARM64 code computes.
    fn addresses_taken(&self, function: &Function) -> Vec<u64> {
        let mut known = arm64::Addresses::default();
        let computed = function.instructions().filter_map(|i| {
            let op = arm64::decode(i.word, i.addr);
            known.step(&op, &|_| None).filter(|_| !matches!(op, arm64::Op::Address { page: true, .. }))
        });
        let mut out: Vec<u64> = computed.map(|c| c.1).collect();
        out.retain(|a| {
            // bti c; paciasp; stp x29, x30, [sp, #-n]!; sub sp, sp, #n
            let starts = |w: u32| {
                matches!(w, 0xd503_245f | 0xd503_233f) || w & 0xffc0_7fff == 0xa980_7bfd || w & 0xff00_03ff == 0xd100_03ff
            };
            let word = self.image.read_uint(*a, 4).filter(|_| self.image.is_code(*a) && a % 4 == 0);
            !function.code.contains_key(a) && word.is_some_and(|w| starts(w as u32) || self.may_start(*a))
        });
        out
    }

    fn explore(
        &self,
        addr: u64,
        found: Found,
        starts: &BTreeMap<u64, Found>,
        no_return: &HashSet<u64>,
    ) -> Function {
        // Without a header, the code itself tells how to call the function.
        let known = self.recognised.get(&addr).filter(|n| self.pack.header(n).is_some() || self.pack.never_returns(n));
        let mut f = Function {
            addr,
            name: String::new(),
            found,
            code: BTreeMap::new(),
            leaders: BTreeSet::from([addr]),
            switches: BTreeMap::new(),
            forwards: known.cloned().or_else(|| self.forwarded_import(addr)),
            library: known.is_none() && self.recognised.contains_key(&addr) || self.image.told.included.contains_key(&addr),
            returns: false,
            detours: BTreeMap::new(),
            guarded: BTreeMap::new(),
            handlers: BTreeMap::new(),
            ways: BTreeMap::new(),
            damaged: false,
        };
        let limit = self.unwind_ends.get(&addr).copied();
        // A jump that leaves the function is a call in tail position.
        let in_part = |t: u64| self.part_at(t).is_some();
        let leaves = |t: u64| {
            if in_part(t) {
                return false;
            }
            (t != addr && starts.contains_key(&t)) || limit.is_some_and(|end| t < addr || t >= end)
        };
        let mut queue = vec![addr];
        while let Some(start) = queue.pop() {
            let mut at = start;
            while !f.code.contains_key(&at) {
                if at != addr && starts.contains_key(&at) {
                    // A call as the last instruction never returns.
                    let last = f.code.range(..at).rev().map(|c| c.1.name).find(|n| *n != "nop");
                    f.damaged |= last != Some("call");
                    break;
                }
                if f.code.len() >= MAX_FUNCTION_INSTRUCTIONS {
                    f.damaged = true;
                    break;
                }
                let Some(mut insn) = self.image.is_code(at).then(|| self.decode(at)).flatten()
                else {
                    f.damaged = true;
                    break;
                };
                // A jump that several places of the function share is no check.
                let shared = insn.name == "jmp" && limit.is_some() && insn.target().is_some_and(|t| !leaves(t));
                if let Some((without, guarded)) = guard::without_check(&self.image, &f.code, &insn).filter(|_| !shared) {
                    insn = without;
                    f.guarded.insert(at, guarded);
                }
                let next = insn.end();
                let mut follow = !insn.stops();
                match insn.name {
                    "ret" => match f.detours.get(&at).copied() {
                        Some(t) => {
                            f.leaders.insert(t);
                            queue.push(t);
                        }
                        None => f.returns = true,
                    },
                    "push" if self.pack.leaves_through_stack() => {
                        if let Some((ret, t)) = self.way_out(&insn) {
                            f.detours.insert(ret, t);
                        }
                    }
                    "jmp" => match insn.target() {
                        Some(t) if leaves(t) => f.returns |= !no_return.contains(&t),
                        Some(t) => {
                            f.leaders.insert(t);
                            queue.push(t);
                        }
                        None => {
                            f.code.insert(at, insn.clone());
                            match switch::read(&self.image, &f, at, &|t| limit.is_some() && !leaves(t)) {
                                Jump::Table(table) => {
                                    // Values that the index never has lead to the filling
                                    // after the function.
                                    let filling = |t: u64| self.image.format == Format::Pe && self.image.bytes_at(t).first() == Some(&0xcc);
                                    for &t in table.targets.iter().filter(|t| !filling(**t)) {
                                        f.leaders.insert(t);
                                        queue.push(t);
                                    }
                                    f.switches.insert(at, table);
                                }
                                Jump::Lost => f.damaged = true,
                                Jump::Other => f.returns = true,
                            }
                            break;
                        }
                    },
                    "call" => {
                        let mut called = None;
                        if let Some(t) = insn.target() {
                            let name = self.forwarded_import(t).or_else(|| self.symbol_names.get(&t).cloned());
                            let stops = name.as_ref().is_some_and(|n| self.pack.never_returns(n));
                            follow = !stops && !no_return.contains(&t);
                            called = name;
                        } else if let Some(Operand::Mem(m)) = insn.operands.first() {
                            let import = self.image.imports.get(&(m.disp as u64)).filter(|_| m.rip);
                            follow = !import.is_some_and(|i| self.pack.never_returns(&i.name));
                            called = import.map(|i| i.name.clone());
                        }
                        let handler = called.and_then(|n| self.error_handler(&f, &insn, &n)).filter(|t| !leaves(*t));
                        if let Some(t) = handler {
                            f.handlers.insert(at, t);
                            f.leaders.extend([t, next]);
                            queue.push(t);
                        }
                        let ways = self.ways(next, &mut f.detours);
                        if !ways.is_empty() {
                            f.leaders.insert(next);
                            f.leaders.extend(ways.iter().map(|w| w.start));
                            queue.extend(ways.iter().map(|w| w.start));
                            f.ways.insert(at, ways);
                        }
                    }
                    _ => {
                        let decided = self.image.told.decided.get(&at);
                        if decided == Some(&false) {
                            f.leaders.insert(next);
                        } else if let Some(t) = insn.target() {
                            follow &= decided.is_none();
                            if leaves(t) {
                                f.damaged |= !starts.contains_key(&t);
                                f.returns |= !no_return.contains(&t);
                            } else {
                                f.leaders.insert(t);
                                queue.push(t);
                            }
                            f.leaders.insert(next);
                        }
                    }
                }
                f.code.insert(at, insn);
                if !follow {
                    break;
                }
                at = next;
            }
        }
        // A map made at once from what is sorted takes half the memory.
        f.code = std::mem::take(&mut f.code).into_iter().collect();
        f
    }

    /// Finds the constant texts that only the language can recognise.
    fn find_texts(&mut self) {
        let mut found = BTreeMap::new();
        for o in self.functions.values().flat_map(Function::instructions).filter(|i| i.word == 0).flat_map(|i| &i.operands) {
            let Operand::Imm(v) = o else { continue };
            let addr = *v as u64 & 0xffff_ffff;
            if !self.functions.contains_key(&addr) && !found.contains_key(&addr) {
                found.extend(self.pack.text_at(&self.image, addr).map(|t| (addr, t)));
            }
        }
        self.image.texts = found;
    }

    /// The end of a function can put an address on the stack for a `ret` that is
    /// just before that address. Returns both.
    fn way_out(&self, push: &Insn) -> Option<(u64, u64)> {
        let Some(&Operand::Imm(target)) = push.operands.first() else { return None };
        let target = target as u64 & 0xffff_ffff;
        let ret = target.checked_sub(1).filter(|r| *r > push.addr && *r - push.addr < 0x10000 && self.image.is_code(*r))?;
        (self.image.bytes_at(ret).first() == Some(&0xc3)).then_some((ret, target))
    }

    /// Where the exceptions of a call are caught, from the address after it.
    /// Functions that belong to a `catch` say where to go on: `detours` receives
    /// it, by the address of their `ret`.
    fn ways(&self, next: u64, detours: &mut BTreeMap<u64, u64>) -> Vec<Way> {
        let Some(region) = self.exceptions.after(next) else { return Vec::new() };
        let called = |t: u64| self.forwarded_import(t).or_else(|| self.symbol_names.get(&t).cloned());
        let mut out: Vec<Way> = Vec::new();
        for catch in &region.catches {
            let way = match &catch.place {
                Start::Shared { address, number } => {
                    let Some(found) = crate::decompile::follow(self, *address, *number, &called) else { continue };
                    Way { catch: catch.clone(), start: found.start, path: found.path }
                }
                Start::Apart { address, next, .. } => {
                    detours.extend(self.ways_on(*address, next));
                    Way { catch: catch.clone(), start: *address, path: Vec::new() }
                }
            };
            out.push(way);
            if catch.what.is_none() {
                break;
            }
        }
        out
    }

    /// The function of a `catch` gives the address where the one around it goes
    /// on, or its number in a list.
    fn ways_on(&self, start: u64, list: &[u64]) -> Vec<(u64, u64)> {
        if self.image.abi == Abi::X86 {
            return self.ways_on_through_eax(start);
        }
        let Some(&end) = self.unwind_ends.get(&start) else { return Vec::new() };
        let mut out = Vec::new();
        let (mut at, mut result) = (start, None);
        let mut known = arm64::Addresses::default();
        while at < end {
            let Some(i) = self.decode(at) else { break };
            if self.image.arch == Arch::Arm64 {
                let op = arm64::decode(i.word, i.addr);
                if let Some((0, a)) = known.step(&op, &|_| None) {
                    result = Some(a);
                }
            } else {
                match i.operands[..] {
                    [Operand::Reg(r), Operand::Mem(m)] if i.name == "lea" && r.num == RAX && m.rip => result = Some(m.disp as u64),
                    [Operand::Reg(r), Operand::Imm(n)] if i.name == "mov" && r.num == RAX => result = list.get(n as usize).copied(),
                    [Operand::Reg(r), Operand::Reg(s)] if i.name == "xor" && r.num == RAX && s.num == RAX => result = list.first().copied(),
                    _ => {}
                }
            }
            if i.name == "ret" {
                let one = if list.len() == 1 { list.first().copied() } else { result };
                out.extend(one.filter(|t| self.image.is_code(*t)).map(|t| (at, t)));
            }
            at = i.end();
        }
        out
    }

    /// The same for 32-bit programs, where the code of a `catch` can be inside the
    /// function: it goes from its start to each `ret`.
    fn ways_on_through_eax(&self, start: u64) -> Vec<(u64, u64)> {
        const MOST: usize = 10_000;
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut queue = vec![(start, None)];
        while let Some((mut at, mut result)) = queue.pop() {
            while seen.len() < MOST && seen.insert(at) {
                let Some(i) = self.decode(at) else { break };
                match i.operands[..] {
                    [Operand::Reg(r), Operand::Imm(v)] if i.name == "mov" && r.num == RAX => result = Some(v as u64 & 0xffff_ffff),
                    _ if i.name == "call" => result = None,
                    _ => {}
                }
                if i.name == "ret" {
                    out.extend(result.filter(|t| self.image.is_code(*t)).map(|t| (at, t)));
                }
                if matches!(i.name, "j" | "jmp") {
                    queue.extend(i.target().map(|t| (t, result)));
                }
                if i.stops() {
                    break;
                }
                at = i.end();
            }
        }
        out
    }

    /// Where a function that handles its own errors receives them after a call.
    fn error_handler(&self, f: &Function, call: &Insn, name: &str) -> Option<u64> {
        let number = f.code.range(..call.addr).next_back().map(|p| p.1).filter(|p| p.name == "push" && p.end() == call.addr)?;
        let Some(&Operand::Imm(number)) = number.operands.first() else { return None };
        // The frame keeps the address of the table from the start.
        let tables = f.code.values().take(30).filter_map(|i| match i.operands[..] {
            [Operand::Mem(m), Operand::Imm(v)] if i.name == "mov" && m.base == Some(RBP) && (-0x20..0).contains(&m.disp) => Some(v as u64 & 0xffff_ffff),
            _ => None,
        });
        let mut tables = tables.filter(|t| self.image.section_at(*t).is_some());
        tables.find_map(|t| self.pack.error_handler(&self.image, name, t, number as u64))
    }

    fn assign_names(&mut self, names: &BTreeMap<u64, String>) {
        let mut used: HashSet<String> = HashSet::new();
        // Described functions keep their exact name.
        let (first, others): (Vec<u64>, Vec<u64>) = self.functions.keys().partition(|a| self.chosen.contains_key(a) || self.symbols.functions.contains_key(a));
        let (chosen, first): (Vec<u64>, Vec<u64>) = first.into_iter().partition(|a| self.chosen.contains_key(a));
        for addr in chosen.iter().chain(&first).chain(&others) {
            let Some(f) = self.functions.get_mut(addr) else { continue };
            let method = self.classes.methods.get(addr);
            let raw = names.get(addr).or(f.forwards.as_ref());
            if let Some((_, full)) = raw.and_then(|n| self.pack.readable(n)) {
                self.titles.insert(*addr, full);
            } else if let Some(m) = method.filter(|_| raw.is_none()) {
                self.titles.insert(*addr, self.classes.title(m));
            }
            let mut name = match (raw, method) {
                (Some(n), _) => shown(self.pack, n),
                (None, Some(m)) => identifier(&format!("{}_{}", self.classes.list[m.class].short, m.label)),
                (None, None) => match self.outline.as_ref().and_then(|o| o.owner(*addr)) {
                        Some(part) => identifier(&format!("{part}_sub_{addr:x}")),
                        None => format!("sub_{addr:x}"),
                    },
            };
            if f.forwards.is_none() && !used.insert(name.clone()) {
                name = format!("{name}_{addr:x}");
                used.insert(name.clone());
            }
            f.name = name;
        }
    }

    /// What the symbols say about a function, when they describe it as it is.
    pub fn described(&self, addr: u64) -> Option<&FunctionSymbols> {
        // Compilers give such names to copies that take other parameters.
        let name = self.symbol_names.get(&addr).map_or("", String::as_str);
        let copy = [".constprop", ".isra", ".part", ".cold"].iter().any(|s| name.contains(s));
        self.symbols.functions.get(&addr).filter(|f| self.is_declared(addr) || !f.changed && !copy)
    }

    /// Whether a function is the program's own version of a standard one. The
    /// library calls it like its own.
    pub fn is_standard(&self, addr: u64) -> bool {
        let included = self.image.told.standard.contains(&addr) && self.functions.get(&addr).is_some_and(|f| f.library);
        (included || self.replaced.contains(&addr))
            && self.functions.get(&addr).and_then(|f| self.pack.prototype(&f.name, &self.image)).is_some_and(|p| !p.variadic)
    }

    /// Declaration of a function, from the symbols or from the role that its
    /// name gives it.
    pub fn declaration(&self, addr: u64) -> Option<Prototype> {
        let name = &self.functions.get(&addr)?.name;
        let whole = |t: &CType| !matches!(t, CType::Record(_) | CType::Array(..) | CType::Named(_));
        let f = self.described(addr).filter(|f| f.params.iter().all(|p| whole(&p.t)));
        let declared = f.and_then(|f| {
            let result = f.result.clone().filter(whole)?;
            let params = f.params.iter().map(|p| p.t.clone()).collect();
            Some(Prototype { name: name.clone(), result, params, variadic: f.variadic })
        });
        let standard = || self.pack.prototype(name, &self.image).filter(|_| self.is_standard(addr));
        declared.or_else(|| self.pack.role(name, &self.image)).or_else(standard)
    }

    /// Functions worth showing: not import stubs, not runtime support code.
    pub fn own_functions(&self) -> impl Iterator<Item = &Function> {
        self.functions.values().filter(|f| {
            let own = f.forwards.is_none() && !f.library && !self.pack.is_runtime(&f.name) && f.position_register().is_none();
            own && self.behind(f.addr).is_none()
        })
    }

    /// Name of the function whose address is stored in an import table entry,
    /// or in the equivalent entry of a statically linked library.
    pub fn import_at(&self, slot: u64) -> Option<&str> {
        let import = self.image.imports.get(&slot).map(|i| i.name.as_str());
        import.or_else(|| self.symbol_names.get(&slot)?.strip_prefix("__imp_"))
    }

    /// Start of the named variable that contains an address.
    pub fn object_containing(&self, addr: u64) -> Option<u64> {
        if addr & IMPORTED != 0 {
            return self.objects.contains_key(&addr).then_some(addr);
        }
        let (&start, (_, size)) = self.objects.range(..=addr).next_back()?;
        let size = if *size > 0 { *size } else { self.extents.get(&start).copied().unwrap_or(0) };
        (addr == start || addr - start < size).then_some(start)
    }

    /// Where a named variable without a known size ends at the latest.
    pub fn end_of_object(&self, addr: u64) -> Option<u64> {
        self.extents.get(&addr).map(|size| addr + size)
    }

    pub fn find(&self, name: &str) -> Option<&Function> {
        let address = name.strip_prefix("0x").and_then(|h| u64::from_str_radix(h, 16).ok());
        match address {
            Some(a) => self.functions.get(&a),
            None => self.functions.values().find(|f| f.name == name),
        }
    }
}

/// Size of a table of addresses followed by something else that has no name,
/// such as strings. `limit` is where the next named variable starts.
fn table_size(image: &Image, start: u64, limit: u64) -> Option<u64> {
    const FOLLOWING: u64 = 4;
    let word = u64::from(image.abi.word());
    let value = |i: u64| image.read_uint(start + i * word, word).filter(|_| (i + 1) * word <= limit);
    let points = |i: u64| value(i).is_some_and(|v| image.is_address(start + i * word, v));
    if !points(0) || !points(1) {
        return None;
    }
    let count = (2..).find(|i| value(*i) != Some(0) && !points(*i))?;
    let other = (count..count + FOLLOWING).all(|i| value(i).is_some() && !points(i));
    other.then_some(count * word)
}

const KEYWORDS: &[&str] = &[
    "asm", "auto", "break", "case", "char", "const", "continue", "default", "do", "double", "else", "enum", "extern",
    "float", "for", "goto", "if", "inline", "int", "long", "register", "restrict", "return", "short", "signed",
    "sizeof", "static", "struct", "switch", "typedef", "union", "unsigned", "void", "volatile", "while",
];

/// The name that the reader sees for a symbol.
pub fn shown(pack: &dyn LanguagePack, symbol: &str) -> String {
    pack.readable(symbol).map_or_else(|| identifier(symbol), |r| r.0)
}

/// Whether a text can be the name of something in C.
pub fn is_identifier(name: &str) -> bool {
    name.len() <= 200 && !name.is_empty() && identifier(name) == name
}

/// Turns a symbol into a valid C identifier.
pub fn identifier(name: &str) -> String {
    // A type that some languages name this way.
    let list = name.strip_prefix("[]").map(|n| format!("slice_{n}"));
    let name = list.as_deref().unwrap_or(name);
    let mut out: String =
        name.chars().take(200).map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect();
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) || KEYWORDS.contains(&out.as_str()) {
        out.insert(0, '_');
    }
    out
}
