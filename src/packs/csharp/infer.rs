//! What a call can leave out: the class of a method that extends another type,
//! and the types that the compiler finds by itself from the arguments.

use super::hidden::local_name;
use super::library;
use crate::dotnet::signature::{Type, TypeId};
use crate::dotnet::tables;
use crate::dotnet::tree::*;
use crate::dotnet::{Assembly, MethodRef};
use std::collections::HashSet;

/// Whether the source could write `first.method(others)`.
pub fn extends(a: &Assembly, m: &MethodRef, args: &[Expr], own: &HashSet<&str>) -> bool {
    let Some(first) = args.first().filter(|_| !m.signature.instance) else { return false };
    let is_extension = match m.own {
        Some(i) => a.has_attribute(tables::METHOD, i as u32 + 1, "System.Runtime.CompilerServices", "ExtensionAttribute"),
        // Another method of the program could answer to the name.
        None => library::extends(a, m) && !own.contains(m.name.as_str()),
    };
    let wanted = m.used().params.first().cloned().unwrap_or(Type::Unknown);
    let named = !matches!(first.kind, Kind::Null | Kind::Default | Kind::Lambda(_) | Kind::Function(..) | Kind::Address(_) | Kind::Given(_) | Kind::Int(_) | Kind::StackAlloc(_));
    // Only objects are seen as something else without a word.
    let fits = first.ty == wanted || a.is_value(&first.ty) == Some(false) && a.is_value(&wanted) == Some(false);
    is_extension && named && fits && !matches!(first.ty, Type::Ref(_) | Type::Pointer(_) | Type::Unknown | Type::Null) && !hides(a, &first.ty, &m.name)
}

/// Whether a type has a method of this name, which would come first.
fn hides(a: &Assembly, ty: &Type, name: &str) -> bool {
    let mut ty = ty.clone();
    for _ in 0..50 {
        let Some(def) = a.own(&ty) else { break };
        let other = |t: &Type| a.own(t).is_some_and(|d| d.methods.clone().any(|m| a.methods[m].name == name));
        if def.methods.clone().any(|m| a.methods[m].name == name) || def.interfaces.iter().any(other) {
            return true;
        }
        let Some(base) = &def.base else { return false };
        ty = base.clone();
    }
    library::hides(a, &ty, name)
}

/// The methods of the program that extend other types.
pub fn extensions<'a>(a: &'a Assembly) -> HashSet<&'a str> {
    let is_extension = |m: &usize| a.has_attribute(tables::METHOD, *m as u32 + 1, "System.Runtime.CompilerServices", "ExtensionAttribute");
    (0..a.methods.len()).filter(is_extension).map(|m| a.methods[m].name.as_str()).collect()
}

/// The types of a generic method, as its arguments tell them.
struct Found<'a, 'b> {
    a: &'a Assembly<'b>,
    known: Vec<Option<Type>>,
    /// What the code gives to the method.
    right: &'a [Type],
}

/// Whether the arguments of a generic method are enough to know its types,
/// after the first ones that it takes from the method around it.
pub fn deducible(a: &Assembly, m: &MethodRef, args: &[Expr], inherited: usize) -> bool {
    // Those inside a method also receive the variables that they share.
    let shared = if local_name(&m.name).is_some() { m.signature.params.len().saturating_sub(args.len()) } else { 0 };
    let open = &m.signature.params[..m.signature.params.len() - shared];
    if m.args.len() <= inherited || args.len() != open.len() {
        return false;
    }
    let mut found = Found { a, known: vec![None; m.args.len()], right: &m.args };
    let plain = open.iter().zip(args).filter(|(_, e)| !matches!(e.kind, Kind::Lambda(_) | Kind::Function(..)));
    for (open, e) in plain {
        // Values without a type of their own say nothing.
        if has_open(open) && (matches!(e.kind, Kind::Null | Kind::Default) || !says_type(e) || !found.join(open, &e.ty)) {
            return false;
        }
    }
    for (open, e) in open.iter().zip(args) {
        if let Kind::Lambda(l) = &e.kind {
            if has_open(open) && found.of_lambda(open, l).is_none() {
                return false;
            }
        }
    }
    found.known.iter().zip(&m.args).skip(inherited).all(|(k, t)| k.as_ref() == Some(t))
}

fn has_open(t: &Type) -> bool {
    let mut found = false;
    t.walk(&mut |t| found |= matches!(t, Type::MethodVar(_)));
    found
}

/// Whether the text of a value has the type that the code gives it.
fn says_type(e: &Expr) -> bool {
    match &e.kind {
        Kind::Null | Kind::Default | Kind::Boxed(_) | Kind::Lambda(_) | Kind::Function(..) | Kind::Lost(_) | Kind::Token(_) => false,
        Kind::Int(_) => matches!(e.ty, Type::I4 | Type::Bool | Type::Char),
        Kind::Choose(three) => [&three[1], &three[2]].into_iter().all(|e| matches!(e.kind, Kind::Null) || says_type(e)) && three[1..].iter().any(says_type),
        Kind::OrElse(a, b) => says_type(a) && says_type(b),
        Kind::Address(p) | Kind::Given(p) => says_type(p),
        _ => e.ty != Type::Unknown,
    }
}

impl Found<'_, '_> {
    /// Compares the type that a method declares with the one it receives.
    fn join(&mut self, open: &Type, actual: &Type) -> bool {
        match (open, actual) {
            (Type::MethodVar(n), t) => match self.known.get_mut(*n as usize) {
                Some(known @ None) => {
                    *known = Some(t.clone());
                    true
                }
                Some(Some(known)) => known == t,
                None => false,
            },
            (Type::Ref(o), Type::Ref(t)) | (Type::Pointer(o), Type::Pointer(t)) => self.join(o, t),
            (Type::Array(o, n), Type::Array(t, m)) => n == m && self.join(o, t),
            (Type::Named(id, open), Type::Named(other, given)) if self.a.names_of(*id) == self.a.names_of(*other) => open.iter().zip(given.iter()).all(|(o, t)| self.join(o, t)),
            (Type::Named(id, open), t) => match self.above(t, *id, 0) {
                Some(given) => open.iter().zip(&given).all(|(o, t)| self.join(o, t)),
                // The other arguments may be enough.
                None => matches!(t, Type::Named(TypeId::Library(_), _)),
            },
            _ => !has_open(open),
        }
    }

    /// The parameters of a type that another one is made from.
    fn above(&self, t: &Type, wanted: TypeId, depth: u32) -> Option<Vec<Type>> {
        if depth > 20 {
            return None;
        }
        let name = self.a.names_of(wanted);
        if let Type::Named(id, args) = t {
            if self.a.names_of(*id) == name {
                return Some(args.to_vec());
            }
        }
        if let Some(def) = self.a.own(t) {
            return def.interfaces.iter().chain(&def.base).find_map(|i| self.above(&i.with(t.generic_args(), &[]), wanted, depth + 1));
        }
        let is_list = name.0 == "System.Collections.Generic" && matches!(name.1, "IEnumerable`1" | "ICollection`1" | "IReadOnlyCollection`1" | "IList`1" | "IReadOnlyList`1");
        match t {
            Type::Array(t, 1) if is_list => Some(vec![(**t).clone()]),
            Type::Text if name.1 == "IEnumerable`1" => Some(vec![Type::Char]),
            _ if name.1 == "IEnumerable`1" => library::item(self.a, t, self.right).map(|t| vec![t]),
            _ => None,
        }
    }

    /// What a lambda gives, once the types that it takes are known.
    fn of_lambda(&mut self, open: &Type, l: &Lambda) -> Option<()> {
        let Type::Named(id, args) = open else { return None };
        let gives = matches!(self.a.names_of(*id).1.split('`').next(), Some("Func" | "Converter"));
        let (last, takes) = args.split_last()?;
        let is_known = |t: &Type, known: &[Option<Type>]| {
            let mut all = true;
            t.walk(&mut |t| all &= !matches!(t, Type::MethodVar(n) if known.get(*n as usize).is_none_or(Option::is_none)));
            all
        };
        if !takes.iter().all(|t| is_known(t, &self.known)) {
            return None;
        }
        if is_known(last, &self.known) {
            return Some(());
        }
        if !gives || l.is_async {
            return None;
        }
        let mut all: Vec<&Expr> = Vec::new();
        l.body.iter().for_each(|s| {
            s.walk(&mut |s| {
                if let Stmt::Return(Some(e), _) = s {
                    all.push(e);
                }
            })
        });
        let mut said = false;
        for e in all {
            if e.kind != Kind::Null {
                (says_type(e) && self.join(last, &e.ty)).then_some(())?;
                said = true;
            }
        }
        said.then_some(())
    }
}
