//! Records: types whose text, comparison and copy the compiler writes.

use super::names::valid;
use super::body::{first_parameters, initial, name_variables, printer, Code, Writer};
use super::declare::Declarer;
use crate::dotnet::made::CLONE;
use crate::dotnet::signature::Type;
use crate::dotnet::tables;
use crate::dotnet::tree::{Expr, Kind, Origin, Stmt};
use crate::dotnet::Assembly;
use std::collections::{BTreeSet, HashMap};

/// The members that the compiler writes by itself.
const ADDED: &[&str] = &["ToString", "PrintMembers", "op_Equality", "op_Inequality", "GetHashCode", "Equals", "get_EqualityContract", CLONE];

pub fn is_record(a: &Assembly, index: usize) -> bool {
    let has = |name: &str| a.types[index].methods.clone().find(|m| a.methods[*m].name == name);
    has(CLONE).is_some() || a.is_struct(index) && has("PrintMembers").is_some_and(|m| is_added(a, m))
}

/// Whether the compiler wrote a method.
fn is_added(a: &Assembly, method: usize) -> bool {
    a.has_attribute(tables::METHOD, method as u32 + 1, "System.Runtime.CompilerServices", "CompilerGeneratedAttribute")
}

/// What the first line of a record says about its values.
#[derive(Default)]
pub struct Head {
    /// `(int A, int B)`, and the constructor that takes them.
    pub params: String,
    pub made_by: Option<usize>,
    /// What the constructor gives to the one of the base record.
    pub base: String,
    /// The properties that come with the parameters.
    pub properties: BTreeSet<usize>,
    /// Methods that the source does not show.
    pub hidden: BTreeSet<usize>,
}

impl Declarer<'_> {
    /// Finds what a record says in its first line, and takes it out of the
    /// code of its constructor.
    pub fn record_head(&self, index: usize, codes: &mut HashMap<usize, Code>) -> Head {
        let a = self.a;
        let t = &a.types[index];
        let itself = a.itself(index);
        let is_copy = |m: usize| a.methods[m].name == ".ctor" && a.methods[m].signature.params[..] == [itself.clone()] && !a.is_struct(index);
        let mut head = Head {
            hidden: t.methods.clone().filter(|m| a.methods[*m].name == CLONE || is_added(a, *m) && (ADDED.contains(&a.methods[*m].name.as_str()) || is_copy(*m))).collect(),
            ..Head::default()
        };
        let parts = t.methods.clone().find(|m| a.methods[*m].name == "Deconstruct" && is_added(a, *m));
        let Some(parts) = parts else { return head };
        let types: Vec<Type> = a.methods[parts].signature.params.iter().map(|t| t.target().unwrap_or(t).clone()).collect();
        let Some(made_by) = t.methods.clone().find(|m| a.methods[*m].name == ".ctor" && a.methods[*m].signature.params == types) else { return head };
        let Some(properties) = codes.get(&made_by).and_then(|c| self.positional(index, made_by, c)) else { return head };
        let code = codes.get_mut(&made_by).unwrap();
        code.stmts.drain(..properties.len());
        let p = self.printer(Some(index), Some(made_by));
        head.params = format!("({})", self.parameters(made_by, &p));
        if let Some(first) = code.first.take().filter(|c| !c.args.is_empty()) {
            let names = name_variables(a, self.names, code);
            let p = printer(a, self.names, code, names);
            head.base = Writer::new(&p, code.addr).arguments(&first);
        }
        head.hidden.insert(parts);
        head.made_by = Some(made_by);
        head.properties = properties;
        head
    }

    /// The properties that take the parameters of a constructor, one after the
    /// other, when nothing else needs its code.
    fn positional(&self, index: usize, made_by: usize, code: &Code) -> Option<BTreeSet<usize>> {
        let a = self.a;
        let t = &a.types[index];
        let mut out = BTreeSet::new();
        let mut stmts = code.stmts.iter();
        for (i, name) in first_parameters(a, made_by).iter().enumerate() {
            let Some(n) = t.properties.iter().position(|p| valid(&p.name) == *name) else {
                // The base record can have it.
                t.base.as_ref().filter(|b| **b != Type::Object && !a.is_struct(index))?;
                continue;
            };
            let Some(Stmt::Do(Expr { kind: Kind::Assign(place, value), .. })) = stmts.next() else { return None };
            let field = match &place.kind {
                Kind::Field(_, f) => self.names.fields.get(f.own?) == Some(&self.names.properties[index][n]),
                Kind::Property(p) => p.method.own == t.properties[n].setter,
                _ => false,
            };
            let given = matches!(value.kind, Kind::Var(v) if code.vars[v].origin == Origin::Param(i));
            // Records have them for everybody to read; only structures let
            // others change them.
            let public = |m: Option<usize>| m.is_some_and(|m| a.methods[m].flags & 7 == 6 && is_added(a, m) && a.methods[m].flags & 0x40 == 0);
            let first = t.properties[n].setter.is_some_and(|m| a.methods[m].signature.marks.iter().any(|t| a.names_of(*t).1 == "IsExternalInit"));
            let changes = a.is_struct(index) && !a.has_attribute(tables::TYPE_DEF, index as u32 + 1, "System.Runtime.CompilerServices", "IsReadOnlyAttribute");
            if !field || !given || !public(t.properties[n].getter) || !public(t.properties[n].setter) || first == changes || t.properties[n].signature.returns != a.methods[made_by].signature.params[i] {
                return None;
            }
            out.insert(n);
        }
        // The rest are the values of the other members.
        let mut last = None;
        for s in stmts {
            let (f, _) = initial(s, &code.vars).filter(|(f, _)| t.fields.contains(f) && last.is_none_or(|l| l < *f))?;
            last = Some(f);
        }
        Some(out)
    }
}
