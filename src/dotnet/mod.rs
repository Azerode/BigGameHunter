//! .NET programs: what their tables say, and their intermediate code. Such a
//! program keeps the names and types of its classes, methods and fields, so
//! nothing here has to be guessed.

pub mod attributes;
pub mod baml;
pub mod code;
pub mod disasm;
pub mod dynamic;
pub mod flow;
pub mod forms;
pub mod given;
pub mod jumps;
pub mod lift;
pub mod made;
pub mod markup;
pub mod names;
pub mod needs;
pub mod packed;
pub mod resources;
#[cfg(test)]
mod runs;
mod scrambled;
pub mod setup;
pub mod shape;
pub mod signature;
pub mod simplify;
pub mod tables;
pub mod texts;
pub mod tree;
pub mod triggers;
mod unless;
pub mod values;
pub mod whole;

use crate::image::{Arch, Image};
use code::Body;
use names::LocalName;
use signature::{Args, Names, Reader, Signature, Type, TypeId};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use tables::{Header, Row, Tables};

/// A type that comes from a library.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct LibraryType {
    pub space: String,
    pub name: String,
    /// The type that contains it.
    pub outer: Option<usize>,
    /// The library that has it.
    pub library: String,
}

#[derive(Debug, Clone, Default)]
pub struct TypeDef {
    pub flags: u32,
    pub space: String,
    pub name: String,
    pub base: Option<Type>,
    pub interfaces: Vec<Type>,
    pub generics: Vec<Generic>,
    /// Places in the lists of the program.
    pub fields: std::ops::Range<usize>,
    pub methods: std::ops::Range<usize>,
    pub properties: Vec<Property>,
    pub events: Vec<Event>,
    pub outer: Option<usize>,
    pub nested: Vec<usize>,
    /// Methods that answer for a method of an interface or of the base, by name.
    pub overrides: Vec<(usize, MethodRef)>,
    /// Alignment and size that the source asked for.
    pub layout: Option<(u32, u32)>,
}

#[derive(Debug, Clone, Default)]
pub struct Generic {
    pub row: u32,
    pub name: String,
    pub flags: u32,
    pub constraints: Vec<Type>,
}

#[derive(Debug, Clone)]
pub struct Field {
    pub flags: u32,
    pub name: String,
    pub ty: Type,
    pub marks: Vec<TypeId>,
    pub owner: usize,
    /// Address of its first value, for tables in the file.
    pub data: Option<u64>,
    /// Place in a structure whose layout is chosen.
    pub offset: Option<u32>,
}

#[derive(Debug, Clone, Default)]
pub struct Param {
    pub row: u32,
    pub flags: u32,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct Method {
    pub flags: u32,
    pub implementation: u32,
    pub name: String,
    pub signature: Signature,
    /// Names of the parameters. The result comes separately.
    pub params: Vec<Param>,
    pub result: Option<Param>,
    pub generics: Vec<Generic>,
    pub owner: usize,
    /// Address of its header, when it has code.
    pub body: Option<u64>,
    /// Library, name and options of a native function that it stands for.
    pub native: Option<(String, String, u32)>,
}

#[derive(Debug, Clone)]
pub struct Property {
    pub row: u32,
    pub name: String,
    pub signature: Signature,
    pub getter: Option<usize>,
    pub setter: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct Event {
    pub row: u32,
    pub name: String,
    pub ty: Type,
    pub add: Option<usize>,
    pub remove: Option<usize>,
    pub raise: Option<usize>,
}

/// A method, as the code names it.
#[derive(Debug, Clone, PartialEq)]
pub struct MethodRef {
    /// `Unknown` for functions outside of any class.
    pub owner: Type,
    pub name: String,
    pub signature: Signature,
    /// Types given to a generic method.
    pub args: Vec<Type>,
    pub own: Option<usize>,
}

impl MethodRef {
    /// Parameters and result, with the generic types replaced.
    pub fn used(&self) -> Signature {
        self.signature.with(self.owner.generic_args(), &self.args)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FieldRef {
    pub owner: Type,
    pub name: String,
    /// With the generic types replaced.
    pub ty: Type,
    pub own: Option<usize>,
}

/// What a token means.
#[derive(Debug, Clone, PartialEq)]
pub enum Member {
    Type(Type),
    Field(FieldRef),
    Method(MethodRef),
}

pub struct Assembly<'a> {
    pub image: &'a Image,
    pub flags: u32,
    pub tables: Tables,
    /// Address of the tables in the program.
    metadata: u64,
    pub name: String,
    pub libraries: Vec<String>,
    pub types: Vec<TypeDef>,
    pub library_types: Vec<LibraryType>,
    /// Types that only help to do operations on `dynamic` values.
    pub described: BTreeSet<usize>,
    /// Names that the code only looks for when it runs.
    pub late: BTreeSet<String>,
    /// The type of each row of `TypeRef`.
    refs: Vec<Type>,
    pub fields: Vec<Field>,
    pub methods: Vec<Method>,
    /// Types that are structures or enumerations, as their uses show.
    values: BTreeSet<TypeId>,
    /// Rows of attributes, by what they describe.
    attributes: BTreeMap<Row, Vec<u32>>,
    /// Constants of fields, parameters and properties.
    constants: BTreeMap<Row, u32>,
    /// What each method is known by.
    addresses: Vec<Option<u64>>,
    /// Names of local variables, by the row of their method.
    local_names: BTreeMap<u32, Vec<LocalName>>,
    /// The method where the program starts.
    pub entry: Option<usize>,
    /// What a project changes.
    pub given: given::Given,
}

struct Known<'a> {
    tables: &'a Tables,
    refs: &'a [Type],
}

impl Names for Known<'_> {
    fn named(&self, row: Row) -> Type {
        if row.table == tables::TYPE_REF {
            return self.refs.get((row.row as usize).wrapping_sub(1)).cloned().unwrap_or(Type::Unknown);
        }
        if row.row == 0 || row.row > self.tables.count(tables::TYPE_DEF) {
            return Type::Unknown;
        }
        let text = |column| self.tables.text(tables::TYPE_DEF, row.row, column);
        signature::primitive(&text(2), &text(1)).unwrap_or(Type::Named(TypeId::Own(row.row as usize - 1), Args::default()))
    }

    fn spec(&self, row: u32) -> &[u8] {
        self.tables.blob(tables::TYPE_SPEC, row, 0)
    }
}

/// What a method does for a property or an event.
const SETTER: u32 = 1;
const GETTER: u32 = 2;
const ADD: u32 = 8;
const REMOVE: u32 = 16;
const RAISE: u32 = 32;

impl<'a> Assembly<'a> {
    pub fn load(image: &'a Image) -> Result<Assembly<'a>, String> {
        let Header { flags, entry, tables, metadata } = tables::load(image, image.dotnet.ok_or("this is not a .NET program")?)?;
        let (library_types, refs) = library_types(&tables);
        let count = |t| tables.count(t);
        let mut out = Assembly {
            image,
            flags,
            name: tables.text(tables::ASSEMBLY, 1, 7),
            libraries: (1..=count(tables::ASSEMBLY_REF)).map(|r| tables.text(tables::ASSEMBLY_REF, r, 6)).collect(),
            types: Vec::new(),
            library_types,
            described: BTreeSet::new(),
            late: BTreeSet::new(),
            refs,
            fields: Vec::new(),
            methods: Vec::new(),
            values: BTreeSet::new(),
            attributes: BTreeMap::new(),
            constants: BTreeMap::new(),
            addresses: Vec::new(),
            local_names: names::load(image),
            entry: None,
            tables,
            metadata,
            given: given::Given::default(),
        };
        if out.name.is_empty() {
            out.name = out.tables.text(tables::MODULE, 1, 1).trim_end_matches(".dll").trim_end_matches(".exe").to_string();
        }
        out.index();
        out.load_fields();
        out.load_methods();
        out.find_addresses();
        out.load_types();
        out.load_members();
        // Even an empty program has one, for what is in no other.
        if out.types.is_empty() {
            return Err("this .NET program has no types".into());
        }
        out.complete_types();
        out.find_values();
        out.find_described();
        let entry = Row::of_token(entry);
        let own = entry.table == tables::METHOD && flags & 0x10 == 0 && (1..=out.methods.len()).contains(&(entry.row as usize));
        out.entry = own.then(|| entry.row as usize - 1);
        Ok(out)
    }

    fn known(&self) -> Known<'_> {
        Known { tables: &self.tables, refs: &self.refs }
    }

    /// Reads a signature, and `None` when it is damaged.
    fn read<T>(&self, bytes: &[u8], read: impl FnOnce(&mut Reader) -> Option<T>) -> Option<T> {
        read(&mut Reader::new(bytes, &self.known()))
    }

    /// Remembers which attributes and constants belong to what.
    fn index(&mut self) {
        let t = &self.tables;
        for r in 1..=t.count(tables::ATTRIBUTE) {
            if let Some(parent) = t.coded(tables::ATTRIBUTE, r, 0, &tables::HAS_ATTRIBUTE) {
                self.attributes.entry(parent).or_default().push(r);
            }
        }
        for r in 1..=t.count(tables::CONSTANT) {
            if let Some(parent) = t.coded(tables::CONSTANT, r, 1, &tables::HAS_CONSTANT) {
                self.constants.insert(parent, r);
            }
        }
    }

    fn load_fields(&mut self) {
        let t = &self.tables;
        let mut fields: Vec<Field> = (1..=t.count(tables::FIELD))
            .map(|r| {
                let (ty, marks) = self.read(t.blob(tables::FIELD, r, 2), |s| s.field()).unwrap_or((Type::Unknown, Vec::new()));
                Field { flags: t.cell(tables::FIELD, r, 0), name: t.text(tables::FIELD, r, 1), ty, marks, owner: 0, data: None, offset: None }
            })
            .collect();
        let place = |table, r| (t.cell(table, r, 1) as usize).wrapping_sub(1);
        for r in 1..=t.count(tables::FIELD_RVA) {
            if let Some(f) = fields.get_mut(place(tables::FIELD_RVA, r)) {
                f.data = Some(self.image.base.wrapping_add(t.cell(tables::FIELD_RVA, r, 0).into()));
            }
        }
        for r in 1..=t.count(tables::FIELD_LAYOUT) {
            if let Some(f) = fields.get_mut(place(tables::FIELD_LAYOUT, r)) {
                f.offset = Some(t.cell(tables::FIELD_LAYOUT, r, 0));
            }
        }
        self.fields = fields;
    }

    fn load_methods(&mut self) {
        let t = &self.tables;
        let mut generics = self.generics();
        let mut methods = Vec::new();
        for r in 1..=t.count(tables::METHOD) {
            let empty = Signature { instance: false, convention: 0, generics: 0, returns: Type::Unknown, params: Vec::new(), fixed: 0, marks: Vec::new() };
            let signature = self.read(t.blob(tables::METHOD, r, 4), |s| s.signature()).unwrap_or(empty);
            let (mut params, mut result) = (vec![Param::default(); signature.params.len()], None);
            for p in t.run(tables::METHOD, r, 5, tables::PARAM) {
                let param = Param { row: p, flags: t.cell(tables::PARAM, p, 0), name: t.text(tables::PARAM, p, 2) };
                match t.cell(tables::PARAM, p, 1) as usize {
                    0 => result = Some(param),
                    n => {
                        if let Some(place) = params.get_mut(n - 1) {
                            *place = param;
                        }
                    }
                }
            }
            let rva = u64::from(t.cell(tables::METHOD, r, 0));
            let implementation = t.cell(tables::METHOD, r, 1);
            methods.push(Method {
                flags: t.cell(tables::METHOD, r, 2),
                implementation,
                name: t.text(tables::METHOD, r, 3),
                signature,
                params,
                result,
                generics: generics.remove(&Row { table: tables::METHOD, row: r }).unwrap_or_default(),
                owner: 0,
                // Machine code, in programs that mix both.
                body: (rva != 0 && implementation & 3 == 0).then(|| self.image.base.wrapping_add(rva)),
                native: None,
            });
        }
        for r in 1..=t.count(tables::IMPLEMENTATION_MAP) {
            let Some(Row { table: tables::METHOD, row }) = t.coded(tables::IMPLEMENTATION_MAP, r, 1, &tables::MEMBER) else { continue };
            let library = t.text(tables::MODULE_REF, t.cell(tables::IMPLEMENTATION_MAP, r, 3), 0);
            if let Some(m) = methods.get_mut(row as usize - 1) {
                m.native = Some((library, t.text(tables::IMPLEMENTATION_MAP, r, 2), t.cell(tables::IMPLEMENTATION_MAP, r, 0)));
            }
        }
        self.methods = methods;
    }

    /// Generic parameters of each type and method, in order.
    fn generics(&self) -> BTreeMap<Row, Vec<Generic>> {
        let t = &self.tables;
        let mut constraints: BTreeMap<u32, Vec<Type>> = BTreeMap::new();
        for r in 1..=t.count(tables::CONSTRAINT) {
            if let Some(c) = t.coded(tables::CONSTRAINT, r, 1, &tables::TYPE) {
                constraints.entry(t.cell(tables::CONSTRAINT, r, 0)).or_default().push(self.type_of(c));
            }
        }
        let mut out: BTreeMap<Row, Vec<Generic>> = BTreeMap::new();
        for r in 1..=t.count(tables::GENERIC_PARAM) {
            let Some(owner) = t.coded(tables::GENERIC_PARAM, r, 2, &tables::OWNER) else { continue };
            out.entry(owner).or_default().push(Generic {
                row: r,
                name: t.text(tables::GENERIC_PARAM, r, 3),
                flags: t.cell(tables::GENERIC_PARAM, r, 1),
                constraints: constraints.remove(&r).unwrap_or_default(),
            });
        }
        out
    }

    fn load_types(&mut self) {
        let t = &self.tables;
        let mut generics = self.generics();
        let run = |r, column, table| {
            let rows = t.run(tables::TYPE_DEF, r, column, table);
            rows.start as usize - 1..rows.end as usize - 1
        };
        let mut types: Vec<TypeDef> = (1..=t.count(tables::TYPE_DEF))
            .map(|r| TypeDef {
                flags: t.cell(tables::TYPE_DEF, r, 0),
                name: t.text(tables::TYPE_DEF, r, 1),
                space: t.text(tables::TYPE_DEF, r, 2),
                base: t.coded(tables::TYPE_DEF, r, 3, &tables::TYPE).map(|b| self.type_of(b)),
                generics: generics.remove(&Row { table: tables::TYPE_DEF, row: r }).unwrap_or_default(),
                fields: run(r, 4, tables::FIELD),
                methods: run(r, 5, tables::METHOD),
                ..TypeDef::default()
            })
            .collect();
        let place = |table, r, column| (t.cell(table, r, column) as usize).wrapping_sub(1);
        for r in 1..=t.count(tables::INTERFACE) {
            let interface = t.coded(tables::INTERFACE, r, 1, &tables::TYPE).map(|i| self.type_of(i));
            if let (Some(owner), Some(i)) = (types.get_mut(place(tables::INTERFACE, r, 0)), interface) {
                owner.interfaces.push(i);
            }
        }
        for r in 1..=t.count(tables::LAYOUT) {
            if let Some(owner) = types.get_mut(place(tables::LAYOUT, r, 2)) {
                owner.layout = Some((t.cell(tables::LAYOUT, r, 0), t.cell(tables::LAYOUT, r, 1)));
            }
        }
        for r in 1..=t.count(tables::NESTED) {
            let (inner, outer) = (place(tables::NESTED, r, 0), place(tables::NESTED, r, 1));
            // An outer type comes first, so a damaged file cannot make a circle.
            if outer < inner && inner < types.len() && types[inner].outer.is_none() {
                types[inner].outer = Some(outer);
                types[outer].nested.push(inner);
            }
        }
        for (i, def) in types.iter().enumerate() {
            for f in def.fields.clone() {
                self.fields[f].owner = i;
            }
            for m in def.methods.clone() {
                self.methods[m].owner = i;
            }
        }
        self.types = types;
    }

    /// Properties, events, and methods that answer for others.
    fn load_members(&mut self) {
        let t = &self.tables;
        let mut roles: BTreeMap<Row, Vec<(u32, usize)>> = BTreeMap::new();
        for r in 1..=t.count(tables::SEMANTICS) {
            let method = (t.cell(tables::SEMANTICS, r, 1) as usize).wrapping_sub(1);
            if let Some(what) = t.coded(tables::SEMANTICS, r, 2, &tables::HAS_SEMANTICS).filter(|_| method < self.methods.len()) {
                roles.entry(what).or_default().push((t.cell(tables::SEMANTICS, r, 0), method));
            }
        }
        let role = |table, row, kind| roles.get(&Row { table, row }).and_then(|l| l.iter().find(|m| m.0 & kind != 0)).map(|m| m.1);
        let mut found: Vec<(usize, Property)> = Vec::new();
        for r in 1..=t.count(tables::PROPERTY_MAP) {
            for p in t.run(tables::PROPERTY_MAP, r, 1, tables::PROPERTY) {
                let Some(signature) = self.read(t.blob(tables::PROPERTY, p, 2), |s| s.signature()) else { continue };
                let [getter, setter] = [GETTER, SETTER].map(|k| role(tables::PROPERTY, p, k));
                let property = Property { row: p, name: t.text(tables::PROPERTY, p, 1), signature, getter, setter };
                found.push(((t.cell(tables::PROPERTY_MAP, r, 0) as usize).wrapping_sub(1), property));
            }
        }
        let mut events: Vec<(usize, Event)> = Vec::new();
        for r in 1..=t.count(tables::EVENT_MAP) {
            for e in t.run(tables::EVENT_MAP, r, 1, tables::EVENT) {
                let ty = t.coded(tables::EVENT, e, 2, &tables::TYPE).map_or(Type::Unknown, |ty| self.type_of(ty));
                let [add, remove, raise] = [ADD, REMOVE, RAISE].map(|k| role(tables::EVENT, e, k));
                events.push(((t.cell(tables::EVENT_MAP, r, 0) as usize).wrapping_sub(1), Event { row: e, name: t.text(tables::EVENT, e, 1), ty, add, remove, raise }));
            }
        }
        let mut overrides = Vec::new();
        for r in 1..=t.count(tables::METHOD_IMPL) {
            let [body, declared] = [1, 2].map(|c| t.coded(tables::METHOD_IMPL, r, c, &tables::METHOD_ANY).and_then(|m| self.method_of(m)));
            if let (Some(body), Some(declared)) = (body.and_then(|b| b.own), declared) {
                overrides.push(((t.cell(tables::METHOD_IMPL, r, 0) as usize).wrapping_sub(1), (body, declared)));
            }
        }
        for (owner, p) in found {
            self.types.get_mut(owner).into_iter().for_each(|t| t.properties.push(p.clone()));
        }
        for (owner, e) in events {
            self.types.get_mut(owner).into_iter().for_each(|t| t.events.push(e.clone()));
        }
        for (owner, o) in overrides {
            self.types.get_mut(owner).into_iter().for_each(|t| t.overrides.push(o.clone()));
        }
    }

    /// Finds which types of libraries are structures: signatures say it.
    fn find_values(&mut self) {
        let t = &self.tables;
        let (mut values, mut classes) = (BTreeSet::new(), BTreeSet::new());
        for (table, column) in [(tables::FIELD, 2), (tables::METHOD, 4), (tables::MEMBER_REF, 2), (tables::STANDALONE, 0), (tables::TYPE_SPEC, 0), (tables::METHOD_SPEC, 1), (tables::PROPERTY, 2)] {
            for r in 1..=t.count(table) {
                let blob = t.blob(table, r, column);
                let known = self.known();
                let mut s = Reader::new(blob, &known);
                let _ = match (table, blob.first()) {
                    (tables::TYPE_SPEC, _) => s.read().map(drop),
                    (tables::METHOD_SPEC, _) => s.given().map(drop),
                    (_, Some(6)) => s.field().map(drop),
                    (_, Some(7)) => s.locals().map(drop),
                    _ => s.signature().map(drop),
                };
                values.append(&mut s.values);
                classes.append(&mut s.classes);
            }
        }
        values.retain(|v| matches!(v, TypeId::Library(_)) && !classes.contains(v));
        self.values = values;
    }

    /// The type of a row of `TypeDef`, `TypeRef` or `TypeSpec`.
    pub fn type_of(&self, row: Row) -> Type {
        Reader::new(&[], &self.known()).of_row(row)
    }

    /// What a token of the code names.
    pub fn member(&self, token: u32) -> Option<Member> {
        let row = Row::of_token(token);
        Some(match row.table {
            tables::TYPE_REF | tables::TYPE_DEF | tables::TYPE_SPEC => Member::Type(self.type_of(row)),
            tables::FIELD => Member::Field(self.field_of(row)?),
            tables::MEMBER_REF if self.tables.blob(tables::MEMBER_REF, row.row, 2).first() == Some(&6) => Member::Field(self.field_of(row)?),
            _ => Member::Method(self.method_of(row)?),
        })
    }

    /// The type itself, as its own code names it.
    pub fn itself(&self, index: usize) -> Type {
        let def = &self.types[index];
        signature::primitive(&def.space, &def.name).unwrap_or_else(|| Type::Named(TypeId::Own(index), (0..def.generics.len() as u32).map(Type::Var).collect()))
    }

    pub fn field_of(&self, row: Row) -> Option<FieldRef> {
        if row.table == tables::FIELD {
            let index = (row.row as usize).checked_sub(1)?;
            let f = self.fields.get(index)?;
            return Some(FieldRef { owner: self.itself_checked(f.owner)?, name: f.name.clone(), ty: f.ty.clone(), own: Some(index) });
        }
        let t = &self.tables;
        let parent = t.coded(row.table, row.row, 0, &tables::MEMBER_PARENT)?;
        let owner = if parent.table == tables::MODULE_REF { Type::Unknown } else { self.type_of(parent) };
        let (ty, _) = self.read(t.blob(row.table, row.row, 2), |s| s.field())?;
        let name = t.text(row.table, row.row, 1);
        let own = self.own(&owner).and_then(|d| d.fields.clone().find(|f| self.fields[*f].name == name));
        let ty = own.map(|f| &self.fields[f].ty).filter(|t| **t == ty).cloned().unwrap_or(ty);
        Some(FieldRef { ty: ty.with(owner.generic_args(), &[]), owner, name, own })
    }

    fn itself_checked(&self, index: usize) -> Option<Type> {
        (index < self.types.len()).then(|| self.itself(index))
    }

    /// The method of a row of `Method`, `MemberRef` or `MethodSpec`.
    pub fn method_of(&self, row: Row) -> Option<MethodRef> {
        let t = &self.tables;
        match row.table {
            tables::METHOD => {
                let index = (row.row as usize).checked_sub(1)?;
                let m = self.methods.get(index)?;
                // The first type contains the functions outside of any class.
                let owner = if m.owner == 0 { Type::Unknown } else { self.itself_checked(m.owner)? };
                Some(MethodRef { owner, name: m.name.clone(), signature: m.signature.clone(), args: Vec::new(), own: Some(index) })
            }
            tables::MEMBER_REF => {
                let parent = t.coded(row.table, row.row, 0, &tables::MEMBER_PARENT)?;
                let signature = self.read(t.blob(row.table, row.row, 2), |s| s.signature())?;
                let name = t.text(row.table, row.row, 1);
                if parent.table == tables::METHOD {
                    return Some(MethodRef { signature, ..self.method_of(parent)? });
                }
                let owner = if parent.table == tables::MODULE_REF { Type::Unknown } else { self.type_of(parent) };
                let same = |m: &usize| {
                    let m = &self.methods[*m];
                    m.name == name && m.signature.params == signature.params && m.signature.returns == signature.returns && m.signature.generics == signature.generics
                };
                let own = self.own(&owner).and_then(|d| d.methods.clone().find(same));
                // It says more than the call.
                let signature = own.map(|m| &self.methods[m].signature).filter(|s| **s == signature).cloned().unwrap_or(signature);
                Some(MethodRef { owner, name, signature, args: Vec::new(), own })
            }
            tables::METHOD_SPEC => {
                let method = self.method_of(t.coded(row.table, row.row, 0, &tables::METHOD_ANY)?)?;
                let args = self.read(t.blob(row.table, row.row, 1), |s| s.given())?;
                Some(MethodRef { args, ..method })
            }
            _ => None,
        }
    }

    /// The signature behind a call through a pointer.
    pub fn standalone(&self, token: u32) -> Option<Signature> {
        self.read(self.tables.blob(tables::STANDALONE, Row::of_token(token).row, 0), |s| s.signature())
    }

    /// The definition of a type of the program.
    pub fn own(&self, ty: &Type) -> Option<&TypeDef> {
        match ty {
            Type::Named(TypeId::Own(i), _) => self.types.get(*i),
            _ => None,
        }
    }

    pub fn is_enum(&self, index: usize) -> bool {
        self.types.get(index).and_then(|t| t.base.as_ref()).is_some_and(|b| self.is(b, "System", "Enum"))
    }

    pub fn is_struct(&self, index: usize) -> bool {
        let base = self.types.get(index).and_then(|t| t.base.as_ref());
        base.is_some_and(|b| self.is(b, "System", "ValueType")) && !(self.types[index].space == "System" && self.types[index].name == "Enum")
    }

    pub fn is_delegate(&self, index: usize) -> bool {
        self.types.get(index).and_then(|t| t.base.as_ref()).is_some_and(|b| self.is(b, "System", "MulticastDelegate"))
    }

    pub fn is_interface(&self, index: usize) -> bool {
        self.types.get(index).is_some_and(|t| t.flags & 0x20 != 0)
    }

    /// Whether a variable of this type contains the value itself. `None` for
    /// generic parameters.
    pub fn is_value(&self, ty: &Type) -> Option<bool> {
        Some(match ty {
            Type::Named(TypeId::Own(i), _) => self.is_struct(*i) || self.is_enum(*i),
            Type::Named(id, _) => self.values.contains(id),
            Type::Var(_) | Type::MethodVar(_) | Type::Unknown => return None,
            Type::Reference | Type::Pointer(_) | Type::Function(_) | Type::Ref(_) => true,
            t => t.is_primitive(),
        })
    }

    /// The number that an array of this type contains, also for enumerations.
    pub fn stored(&self, array: &Type) -> Type {
        match array {
            Type::Array(t, _) => match &**t {
                Type::Named(TypeId::Own(i), _) if self.is_enum(*i) => self.underlying(*i),
                Type::Named(..) => Type::I4,
                t => t.clone(),
            },
            _ => Type::Unknown,
        }
    }

    /// Whether a type has this name.
    pub fn is(&self, ty: &Type, space: &str, name: &str) -> bool {
        match ty {
            Type::Named(TypeId::Own(i), _) => self.types.get(*i).is_some_and(|t| t.outer.is_none() && t.name == name && t.space == space),
            Type::Named(TypeId::Library(i), _) => self.library_types.get(*i).is_some_and(|t| t.outer.is_none() && t.name == name && t.space == space),
            _ => false,
        }
    }

    /// Namespace, name and container of a type.
    pub fn names_of(&self, id: TypeId) -> (&str, &str, Option<TypeId>) {
        match id {
            TypeId::Own(i) => self.types.get(i).map_or(("", "", None), |t| (&t.space, &t.name, t.outer.map(TypeId::Own))),
            TypeId::Library(i) => self.library_types.get(i).map_or(("", "", None), |t| (&t.space, &t.name, t.outer.map(TypeId::Library))),
        }
    }

    /// The type and the number of the elements of a buffer inside a structure.
    pub fn buffer(&self, field: usize) -> Option<(Type, i64)> {
        let all = self.attributes(tables::FIELD, field as u32 + 1);
        let mark = all.iter().find(|m| self.is(&m.made_by.owner, "System.Runtime.CompilerServices", "FixedBufferAttribute"))?;
        let Some(attributes::Value::Int(count, _)) = mark.values.get(1) else { return None };
        let Type::Named(TypeId::Own(inner), _) = self.fields[field].ty else { return None };
        let element = self.types[inner].fields.clone().next().map(|f| self.fields[f].ty.clone())?;
        element.is_primitive().then_some((element, *count))
    }

    pub fn body(&self, method: usize) -> Option<Body> {
        code::body(self.image, self.methods.get(method)?.body?)
    }

    /// The address by which a method is known: that of its first instruction.
    /// Compilers write the same code once for several methods. Those after the
    /// first one have the address of their row in the tables.
    pub fn address(&self, method: usize) -> Option<u64> {
        *self.addresses.get(method)?
    }

    /// Address of a row of a table in the file.
    pub fn row_address(&self, table: u8, index: usize) -> u64 {
        self.metadata.wrapping_add(self.tables.place(table, index as u32 + 1) as u64)
    }

    fn find_addresses(&mut self) {
        let mut seen = BTreeSet::new();
        let all = (0..self.methods.len()).map(|m| self.start(m).map(|at| if seen.insert(at) { at } else { self.row_address(tables::METHOD, m) }));
        self.addresses = all.collect();
    }

    /// Address of the first instruction of a method.
    fn start(&self, method: usize) -> Option<u64> {
        let at = self.methods[method].body?;
        let bytes = self.image.bytes_at(at);
        let header = if bytes.first()? & 3 == 2 { 1 } else { u64::from(bytes.get(1)? >> 4) * 4 };
        Some(at + header)
    }

    /// Types of the local variables of a method, and whether they are pinned.
    pub fn locals(&self, body: &Body) -> Vec<(Type, bool)> {
        self.read(self.tables.blob(tables::STANDALONE, Row::of_token(body.locals).row, 0), |s| s.locals()).unwrap_or_default()
    }

    /// The names that the symbols give to a local variable of a method.
    pub fn names_of_local(&self, method: usize, slot: usize) -> Vec<LocalName> {
        self.local_names.get(&(method as u32 + 1)).into_iter().flatten().filter(|n| n.slot == slot).cloned().collect()
    }

    /// Type and bytes of a constant.
    pub fn constant(&self, table: u8, index: usize) -> Option<(u8, &[u8])> {
        let r = *self.constants.get(&Row { table, row: index as u32 })?;
        Some((self.tables.cell(tables::CONSTANT, r, 0) as u8, self.tables.blob(tables::CONSTANT, r, 2)))
    }

    /// Full name of a method, as errors of .NET write it: `Space.Type.Method`.
    pub fn title(&self, method: usize) -> String {
        let m = &self.methods[method];
        let name = self.method_name(method);
        if m.owner == 0 { name.to_string() } else { format!("{}.{name}", self.type_title(TypeId::Own(m.owner))) }
    }

    pub fn type_title(&self, id: TypeId) -> String {
        self.title_with(id, true)
    }

    /// The full name of a type, as the program itself has it.
    pub fn first_title(&self, id: TypeId) -> String {
        self.title_with(id, false)
    }

    fn title_with(&self, id: TypeId, given: bool) -> String {
        let (space, name, outer) = self.names_of(id);
        let given_name = if let (TypeId::Own(i), true) = (id, given) { self.given.types.get(&i) } else { None };
        // The number of generic parameters stays.
        let name = given_name.map_or(name.to_string(), |n| format!("{n}{}", name.find('`').map_or("", |i| &name[i..])));
        match outer {
            Some(o) => format!("{}.{name}", self.title_with(o, given)),
            None if space.is_empty() => name,
            None => format!("{space}.{name}"),
        }
    }

    /// The processor that it needs, or `None` when any will do.
    pub fn processor(&self) -> Option<Arch> {
        const ONLY_INTERMEDIATE: u32 = 1;
        const NEEDS_32_BITS: u32 = 2;
        let any = self.image.arch == Arch::X86 && self.flags & ONLY_INTERMEDIATE != 0 && self.flags & NEEDS_32_BITS == 0;
        (!any).then_some(self.image.arch)
    }
}

/// Types taken from libraries, each once, and the type of each row.
fn library_types(t: &Tables) -> (Vec<LibraryType>, Vec<Type>) {
    let count = t.count(tables::TYPE_REF);
    let mut own: HashMap<(String, String), usize> = HashMap::new();
    for r in 1..=t.count(tables::TYPE_DEF) {
        own.entry((t.text(tables::TYPE_DEF, r, 2), t.text(tables::TYPE_DEF, r, 1))).or_insert(r as usize - 1);
    }
    let mut out: Vec<LibraryType> = Vec::new();
    let mut known: HashMap<LibraryType, usize> = HashMap::new();
    let mut rows: Vec<Option<Type>> = vec![None; count as usize];
    // A type inside another one can come before it in a table that was rewritten.
    for _ in 0..4 {
        for r in 1..=count {
            if rows[r as usize - 1].is_some() {
                continue;
            }
            let (name, space) = (t.text(tables::TYPE_REF, r, 1), t.text(tables::TYPE_REF, r, 2));
            let scope = t.coded(tables::TYPE_REF, r, 0, &tables::SCOPE);
            let (outer, library) = match scope {
                Some(Row { table: tables::TYPE_REF, row }) => match rows.get(row as usize - 1) {
                    Some(Some(Type::Named(TypeId::Library(o), _))) => (Some(*o), out[*o].library.clone()),
                    _ => continue,
                },
                Some(Row { table: tables::ASSEMBLY_REF, row }) => (None, t.text(tables::ASSEMBLY_REF, row, 6)),
                Some(Row { table: tables::MODULE, .. }) => {
                    if let Some(i) = own.get(&(space.clone(), name.clone())) {
                        rows[r as usize - 1] = Some(Type::Named(TypeId::Own(*i), Args::default()));
                        continue;
                    }
                    (None, String::new())
                }
                _ => (None, String::new()),
            };
            if let Some(p) = signature::primitive(&space, &name).filter(|_| outer.is_none()) {
                rows[r as usize - 1] = Some(p);
                continue;
            }
            // Two libraries can send to the same type, so the library does not count.
            let key = LibraryType { space, name, outer, library: String::new() };
            let index = *known.entry(key.clone()).or_insert_with(|| {
                out.push(LibraryType { library, ..key });
                out.len() - 1
            });
            rows[r as usize - 1] = Some(Type::Named(TypeId::Library(index), Args::default()));
        }
    }
    (out, rows.into_iter().map(|t| t.unwrap_or(Type::Unknown)).collect())
}
