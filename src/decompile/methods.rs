//! Virtual calls: which functions they reach, and the structures of the tables
//! that they go through.

use super::signature::{int_registers, Param, Place, Returns, Signature};
use super::types::Shared;
use super::Context;
use super::ir::{Call, Callee};
use crate::classes::flow::{own_position, Family};
use crate::classes::Slot;
use crate::ctype::CType;
use crate::image::Abi;

impl Context<'_> {
    /// The method that a virtual call goes to.
    pub fn family(&self, site: u64) -> Option<Family> {
        self.program.classes.flow.calls.get(&site).copied()
    }

    /// The type of what a `catch` receives.
    pub fn caught(&self, what: &str) -> Option<CType> {
        let own = self.program.classes.list.iter().position(|c| c.name == what).filter(|_| self.shows_objects());
        own.map(|c| self.program.classes.structure(c).pointer()).or_else(|| self.program.pack.caught(what, &self.program.image))
    }

    /// The function that tells the parameters of a method: the one that uses
    /// the most.
    pub fn shown_by(&self, family: Family) -> Option<u64> {
        let known = self.program.classes.reached(family).iter().filter_map(|a| Some((*a, self.signatures.get(a)?.params.len())));
        known.reduce(|a, b| if b.1 > a.1 { b } else { a }).map(|f| f.0)
    }

    /// The functions that a call can go to, among those of the program.
    pub fn targets(&self, c: &Call) -> Vec<u64> {
        match &c.callee {
            Callee::Address(a) => vec![*a],
            Callee::Pointer(_) => self.family(c.site).map_or(Vec::new(), |f| self.program.classes.reached(f).to_vec()),
            _ => Vec::new(),
        }
    }

    /// What a virtual call gives and receives.
    pub fn virtual_signature(&self, site: u64) -> Option<Signature> {
        let family = self.family(site)?;
        let shown = self.signatures.get(&self.shown_by(family)?)?;
        let mut params = shown.params.clone();
        let own = own_place(self);
        if params.iter().all(|p| p.place != own) {
            params.insert(0, Param { place: own, size: self.program.image.abi.word(), float: false, extent: None, walked: false });
        }
        let all = self.program.classes.reached(family).iter().filter_map(|a| self.signatures.get(a)?.returns);
        let returns = all.reduce(|a, b| match (a, b) {
            (Returns::Int(x), Returns::Int(y)) => Returns::Int(x.max(y)),
            (Returns::Nothing | Returns::Unknown, b) => b,
            (a, _) => a,
        });
        Some(Signature { params, returns, variadic: false, more: None, prototype: None })
    }

    /// Type of an argument of a virtual call.
    pub fn virtual_parameter(&self, site: u64, index: usize, shared: &Shared) -> Option<CType> {
        self.method_parameter(self.family(site)?, index, shared)
    }

    fn method_parameter(&self, family: Family, index: usize, shared: &Shared) -> Option<CType> {
        let (class, offset, _) = family;
        if index == 0 {
            return Some(match offset {
                0 if self.shows_objects() => self.program.classes.structure(class).pointer(),
                _ => CType::Void.pointer(),
            });
        }
        let f = self.shown_by(family)?;
        // Functions that do not use their object have one parameter less.
        let own = own_place(self);
        let lacks = self.signatures.get(&f)?.params.iter().all(|p| p.place != own);
        shared.param(f, index - usize::from(lacks)).cloned()
    }

    /// Type of the result of a virtual call.
    pub fn virtual_result(&self, site: u64, shared: &Shared) -> Option<CType> {
        self.method_result(self.family(site)?, shared)
    }

    fn method_result(&self, family: Family, shared: &Shared) -> Option<CType> {
        let mut known = self.program.classes.reached(family).iter().filter_map(|a| shared.result(*a));
        let first = known.next()?;
        Some(known.fold(first, |a, b| if *a == CType::Void || b.is_pointer() && !a.is_pointer() { b } else { a }).clone())
    }

    /// The object that a parameter of a function leads to.
    pub fn received(&self, addr: u64, place: Place) -> Option<CType> {
        let position = super::position(self.program.image.abi, place)?;
        if self.program.described(addr).is_some() {
            return None;
        }
        let lead = self.program.classes.flow.params.get(&(addr, position)).filter(|_| self.shows_objects());
        lead.map(|l| self.program.classes.lead_type(l)).or_else(|| self.program.library.params.get(&(addr, position)).cloned()).or_else(|| self.program.structs.params.get(&(addr, position)).cloned())
    }

    /// Whether objects have structures made from the code.
    pub fn shows_objects(&self) -> bool {
        self.program.classes.flow.shown
    }

    /// Whether a structure is that of a class, made from the code.
    pub fn is_object(&self, name: &str) -> bool {
        self.shows_objects() && self.program.classes.of_structure(name).is_some() || self.program.structs.records.contains_key(name)
    }

    /// Whether a place is after the end of an object, which is not in an array:
    /// its true class then has more fields.
    pub fn is_outside(&self, t: &CType, offset: i64) -> bool {
        let object = matches!(t, CType::Record(n) if self.is_object(n));
        object && !(0..self.program.symbols.size(t) as i64).contains(&offset)
    }

    /// Whether a function receives its object here.
    pub fn is_own(&self, addr: u64, place: Place) -> bool {
        let method = self.program.classes.methods.contains_key(&addr) || self.program.classes.flow.members.contains(&addr);
        method && place == own_place(self)
    }

    /// Definition of the structure of a table, with its methods.
    pub fn table(&self, name: &str, shared: &Shared) -> Option<String> {
        let classes = &self.program.classes;
        let (class, table) = *classes.shapes.tables.get(name)?;
        let t = &classes.list[class].tables[table];
        let mut out = format!("\n{name} {{\n");
        for (i, (label, slot)) in classes.labels(class, table).iter().zip(&t.slots).enumerate() {
            if classes.words.get(i).is_some() {
                out.push_str(&format!("    {};\n", CType::Int(self.program.image.abi.word(), true).declare(&label)));
                continue;
            }
            let family = (class, t.offset, i);
            let own = own_place(self);
            let params = self.shown_by(family).and_then(|f| self.signatures.get(&f)).map_or(&[][..], |s| &s.params);
            let count = params.len() + usize::from(params.iter().all(|p| p.place != own));
            let types: Vec<String> = (0..count).filter_map(|n| self.method_parameter(family, n, shared)).map(|t| t.name()).collect();
            // Nothing tells the parameters when no class has the method.
            let list = if self.shown_by(family).is_some() { types.join(", ") } else { String::new() };
            let result = self.method_result(family, shared).unwrap_or(CType::Void);
            let note = match slot {
                Slot::Import(n) => format!(" // {}", self.program.pack.readable(n).map_or(n.clone(), |r| r.1)),
                Slot::Abstract => " // abstract".into(),
                _ => String::new(),
            };
            out.push_str(&format!("    {};{note}\n", result.declare(&format!("(*{label})({list})"))));
        }
        out.push_str("};\n");
        Some(out)
    }
}

/// Where methods receive their object.
fn own_place(cx: &Context) -> Place {
    match (cx.program.image.abi, own_position(cx.program)) {
        (Abi::X86, 0) => Place::Register(1),
        (Abi::X86, n) => Place::Stack(usize::from(n) - 1),
        (abi, n) => Place::Register(int_registers(abi)[usize::from(n)]),
    }
}
