//! Attributes and constants: values that the tables keep in a compact form.

use super::signature::{Args, Type, TypeId};
use super::tables::{self, compressed, number, Row};
use super::{Assembly, MethodRef};

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Char(u16),
    /// An integer or the value of an enumeration, with its type.
    Int(i64, Type),
    Float(f64, Type),
    Text(String),
    /// A type of the program or of a library.
    Type(Type),
    /// A type that only has a name.
    TypeNamed(String),
    List(Type, Vec<Value>),
}

#[derive(Debug, Clone)]
pub struct Attribute {
    pub made_by: MethodRef,
    pub values: Vec<Value>,
    /// Properties and fields that it sets.
    pub named: Vec<(String, Value)>,
}

impl Assembly<'_> {
    /// The attributes of a type, method or other row.
    pub fn attributes(&self, table: u8, row: u32) -> Vec<Attribute> {
        let rows = self.attributes.get(&Row { table, row }).cloned().unwrap_or_default();
        rows.into_iter().filter_map(|r| self.attribute(r)).collect()
    }

    /// Whether something has the attribute of this name.
    pub fn has_attribute(&self, table: u8, row: u32, space: &str, name: &str) -> bool {
        let rows = self.attributes.get(&Row { table, row });
        rows.into_iter().flatten().any(|r| self.attribute_type(*r).is_some_and(|m| self.is(&m.owner, space, name)))
    }

    fn attribute_type(&self, row: u32) -> Option<MethodRef> {
        self.method_of(self.tables.coded(tables::ATTRIBUTE, row, 1, &tables::ATTRIBUTE_TYPE)?)
    }

    fn attribute(&self, row: u32) -> Option<Attribute> {
        let made_by = self.attribute_type(row)?;
        let mut bytes = self.tables.blob(tables::ATTRIBUTE, row, 2);
        let mut out = Attribute { values: Vec::new(), named: Vec::new(), made_by };
        if bytes.is_empty() {
            return Some(out);
        }
        take(&mut bytes, 2).filter(|p| p == b"\x01\x00")?;
        for t in &out.made_by.used().params {
            out.values.push(self.value(&mut bytes, t)?);
        }
        let count = number(take(&mut bytes, 2)?, 0, 2);
        for _ in 0..count {
            // Whether it is a field or a property does not matter to the source.
            take(&mut bytes, 1)?;
            let t = self.written_type(&mut bytes, 0)?;
            let name = text(&mut bytes)??;
            out.named.push((name, self.value(&mut bytes, &t)?));
        }
        Some(out)
    }

    fn written_type(&self, bytes: &mut &[u8], depth: u32) -> Option<Type> {
        Some(match take(bytes, 1)?[0] {
            0x02 => Type::Bool,
            0x03 => Type::Char,
            0x04 => Type::I1,
            0x05 => Type::U1,
            0x06 => Type::I2,
            0x07 => Type::U2,
            0x08 => Type::I4,
            0x09 => Type::U4,
            0x0a => Type::I8,
            0x0b => Type::U8,
            0x0c => Type::R4,
            0x0d => Type::R8,
            0x0e => Type::Text,
            0x1d if depth < 4 => Type::Array(Box::new(self.written_type(bytes, depth + 1)?), 1),
            // `System.Type`, which the program knows as soon as it uses one.
            0x50 => self.find_type("System.Type").unwrap_or(Type::Unknown),
            0x51 => Type::Object,
            0x55 => self.find_type(&text(bytes)??)?,
            _ => return None,
        })
    }

    /// A type by its full name, possibly followed by its library.
    pub fn find_type(&self, name: &str) -> Option<Type> {
        let name = name.split(',').next()?.trim().replace('+', ".");
        let own = (0..self.types.len()).map(TypeId::Own);
        let library = (0..self.library_types.len()).map(TypeId::Library);
        let (space, last) = name.rsplit_once('.').unwrap_or(("", &name));
        if let Some(p) = super::signature::primitive(space, last) {
            return Some(p);
        }
        own.chain(library).find(|id| self.names_of(*id).1 == last && self.first_title(*id) == name).map(|id| Type::Named(id, Args::default()))
    }

    fn value(&self, bytes: &mut &[u8], t: &Type) -> Option<Value> {
        Some(match t {
            Type::Text => text(bytes)?.map_or(Value::Null, Value::Text),
            Type::Object => {
                let t = self.written_type(bytes, 0)?;
                self.value(bytes, &t)?
            }
            Type::Array(element, 1) => {
                let count = number(take(bytes, 4)?, 0, 4) as u32;
                if count == u32::MAX {
                    return Some(Value::Null);
                }
                let mut out = Vec::new();
                for _ in 0..count {
                    out.push(self.value(bytes, element)?);
                }
                Value::List((**element).clone(), out)
            }
            t if self.is(t, "System", "Type") || *t == Type::Unknown => match text(bytes)? {
                None => Value::Null,
                Some(name) => self.find_type(&name).filter(|_| !name.contains('[')).map_or(Value::TypeNamed(name), Value::Type),
            },
            Type::Named(id, _) => {
                // Enumerations of libraries are nearly always on four bytes.
                let under = match id {
                    TypeId::Own(i) => self.underlying(*i),
                    TypeId::Library(_) => Type::I4,
                };
                match simple(take(bytes, under.size()? as usize)?, &under)? {
                    Value::Int(n, _) => Value::Int(n, t.clone()),
                    other => other,
                }
            }
            t => simple(take(bytes, t.size()? as usize)?, t)?,
        })
    }

    /// The type of the values of an enumeration.
    pub fn underlying(&self, index: usize) -> Type {
        const STATIC: u32 = 0x10;
        let fields = self.types.get(index).map(|t| t.fields.clone()).unwrap_or_default();
        fields.map(|f| &self.fields[f]).find(|f| f.flags & STATIC == 0).map_or(Type::I4, |f| f.ty.clone())
    }

    /// The constant of a field, a parameter or a property.
    pub fn constant_value(&self, table: u8, row: u32) -> Option<Value> {
        let (kind, bytes) = self.constant(table, row as usize)?;
        Some(match kind {
            0x0e => Value::Text(String::from_utf16_lossy(&bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>())),
            0x12 => Value::Null,
            _ => {
                let t = self.written_type(&mut &[kind][..], 0)?;
                simple(bytes, &t)?
            }
        })
    }
}

fn take<'b>(bytes: &mut &'b [u8], count: usize) -> Option<&'b [u8]> {
    let (out, rest) = bytes.split_at_checked(count)?;
    *bytes = rest;
    Some(out)
}

/// A text, or `None` inside for the one that is null.
fn text(bytes: &mut &[u8]) -> Option<Option<String>> {
    if bytes.first() == Some(&0xff) {
        take(bytes, 1)?;
        return Some(None);
    }
    let size = compressed(bytes)? as usize;
    Some(Some(String::from_utf8_lossy(take(bytes, size)?).into_owned()))
}

/// A number, a character or a boolean.
pub fn simple(bytes: &[u8], t: &Type) -> Option<Value> {
    let size = t.size()?;
    let n = number(bytes.get(..size as usize)?, 0, size as usize);
    let signed = |n: u64| (n << (64 - size * 8)) as i64 >> (64 - size * 8);
    Some(match t {
        Type::Bool => Value::Bool(n != 0),
        Type::Char => Value::Char(n as u16),
        Type::R4 => Value::Float(f64::from(f32::from_bits(n as u32)), Type::R4),
        Type::R8 => Value::Float(f64::from_bits(n), Type::R8),
        t if t.is_unsigned() => Value::Int(n as i64, t.clone()),
        t => Value::Int(signed(n), t.clone()),
    })
}
