//! Structures for the objects of a program: the fields of each class, and the
//! methods that its tables lead to.

use super::flow::{families, Family, Flow, Lead, LARGEST};
use super::{Classes, Kind, Slot};
use crate::ctype::CType;
use crate::symbols::{Field, Record, Symbols};
use std::collections::{BTreeMap, BTreeSet};

/// The names that objects have in the source.
#[derive(Debug, Clone, Default)]
pub struct Shapes {
    /// Name of the structure of each class.
    tags: Vec<String>,
    names: BTreeMap<String, usize>,
    /// The class and the position of each table, by the name of its structure.
    pub tables: BTreeMap<String, (usize, usize)>,
    /// Functions behind each place of the tables.
    pub reached: BTreeMap<Family, Vec<u64>>,
    /// Name of each place of the tables.
    labels: BTreeMap<Family, String>,
}

impl Shapes {
    pub fn new(classes: &Classes) -> Shapes {
        let mut out = Shapes { reached: families(classes), ..Shapes::default() };
        for (i, c) in classes.list.iter().enumerate() {
            let mut tag = c.short.clone();
            let mut n = 2;
            while out.names.contains_key(&tag) {
                tag = format!("{}_{n}", c.short);
                n += 1;
            }
            out.names.insert(tag.clone(), i);
            out.tags.push(tag);
        }
        for (c, class) in classes.list.iter().enumerate() {
            for (i, t) in class.tables.iter().enumerate() {
                out.tables.insert(out.table_name(c, t.offset), (c, i));
            }
        }
        for (family, functions) in &out.reached {
            let named = functions.iter().filter_map(|a| classes.methods.get(a)).find_map(|m| match m.kind {
                Kind::Constructor => None,
                Kind::Destructor => Some("destructor".to_string()),
                Kind::Deleter => Some("delete_object".to_string()),
                Kind::Method => Some(m.label.clone()),
                Kind::Step => Some(m.label.trim_end_matches("_step").to_string()),
            });
            if let Some(name) = named {
                let start = format!("{}_", classes.list[family.0].short);
                let own = name.strip_prefix(&start).map(str::to_string);
                out.labels.insert(*family, own.unwrap_or(name));
            }
        }
        out
    }

    fn table_name(&self, class: usize, offset: i64) -> String {
        let part = if offset == 0 { String::new() } else { format!("_{offset}") };
        format!("struct {}_table{part}", self.tags[class])
    }
}

impl Classes {
    /// The structure of the objects of a class.
    pub fn structure(&self, class: usize) -> CType {
        CType::Record(self.structure_name(class))
    }

    fn structure_name(&self, class: usize) -> String {
        format!("struct {}", self.shapes.tags[class])
    }

    /// The class whose structure has this name.
    pub fn of_structure(&self, name: &str) -> Option<usize> {
        self.shapes.names.get(name.strip_prefix("struct ")?).copied()
    }

    /// The type for what can lead to an object of any of two classes.
    pub fn common_type(&self, a: &CType, b: &CType) -> Option<CType> {
        let (CType::Pointer(x), CType::Pointer(y)) = (a, b) else { return None };
        match (&**x, &**y) {
            (CType::Record(x), CType::Record(y)) => Some(self.structure(self.common(self.of_structure(x)?, self.of_structure(y)?)?).pointer()),
            _ => None,
        }
    }

    /// Type of an address that leads to an object.
    pub fn lead_type(&self, lead: &Lead) -> CType {
        (0..lead.depth).fold(self.structure(lead.class), |t, _| t.pointer())
    }

    /// Type of the address of a table of methods.
    pub fn table_type(&self, class: usize, offset: i64) -> CType {
        CType::Named(self.shapes.table_name(class, offset)).pointer()
    }

    /// The names of the methods of a table, all of them different.
    pub fn labels(&self, class: usize, table: usize) -> Vec<String> {
        let t = &self.list[class].tables[table];
        let mut used = BTreeSet::new();
        (0..t.slots.len())
            .map(|i| {
                if let Some(word) = self.common_name(i) {
                    return word.to_string();
                }
                let (root, offset) = self.origin(class, t.offset, i);
                let known = self.shapes.labels.get(&(root, offset, i)).cloned();
                let name = known.unwrap_or_else(|| match t.slots[i] {
                    Slot::Empty => ["destructor", "delete_object"].get(i).filter(|_| self.words.is_empty()).map_or_else(|| format!("method_{}", i - self.words.len()), |n| n.to_string()),
                    _ => format!("method_{}", i - self.words.len()),
                });
                if used.insert(name.clone()) { name } else { format!("{name}_{i}") }
            })
            .collect()
    }

    /// The functions that a virtual call can reach.
    pub fn reached(&self, (class, offset, position): Family) -> &[u64] {
        let (root, at) = self.origin(class, offset, position);
        self.shapes.reached.get(&(root, at, position)).map_or(&[], Vec::as_slice)
    }

    /// The structures of all the classes, with the fields that the code uses.
    pub fn records(&self, flow: &Flow, symbols: &Symbols, word: u8) -> Vec<(String, Record)> {
        flow.fields.iter().map(|(class, fields)| (self.structure_name(*class), self.record(*class, fields, symbols, word))).collect()
    }

    fn record(&self, class: usize, fields: &BTreeMap<i64, CType>, symbols: &Symbols, word: u8) -> Record {
        let size = |t: &CType| i64::from(t.size(word));
        let mut all: BTreeMap<i64, (String, CType)> = BTreeMap::new();
        // The descriptions of a damaged file can tell any distance.
        for t in self.list[class].tables.iter().filter(|t| (0..LARGEST).contains(&t.offset)) {
            let name = if t.offset == 0 { "methods".to_string() } else { format!("methods_{}", t.offset) };
            all.insert(t.offset, (name, self.table_type(class, t.offset)));
        }
        let tables: Vec<i64> = all.keys().copied().collect();
        for (offset, t) in fields.range(0..LARGEST) {
            if tables.iter().all(|at| offset + size(t) <= *at || *offset >= at + i64::from(word)) {
                all.insert(*offset, (format!("field_{offset}"), t.clone()));
            }
        }
        let mut out = Vec::new();
        let (mut end, mut most) = (0, 1);
        for (offset, (name, t)) in all {
            let align = symbols.alignment(&t, word.into());
            most = most.max(align);
            end = offset + size(&t);
            out.push(Field { name, offset: offset as u64, t, bits: None });
        }
        Record { union: false, size: (end as u64).next_multiple_of(most), fields: out }
    }
}

/// Fields for the memory between the others, where the code uses nothing.
pub fn padded(record: &Record, symbols: &Symbols, most: u64) -> Record {
    let mut out = Record { fields: Vec::new(), ..record.clone() };
    let mut end = 0;
    for f in &record.fields {
        if f.offset > end && f.offset != end.next_multiple_of(symbols.alignment(&f.t, most)) {
            let gap = CType::Array(Box::new(CType::Int(1, false)), f.offset - end);
            out.fields.push(Field { name: format!("unknown_{end}"), offset: end, t: gap, bits: None });
        }
        end = f.offset + symbols.size(&f.t);
        out.fields.push(f.clone());
    }
    // The next element of an array starts further.
    let most = record.fields.iter().map(|f| symbols.alignment(&f.t, most)).max().unwrap_or(1);
    if record.size > end.next_multiple_of(most) {
        let gap = CType::Array(Box::new(CType::Int(1, false)), record.size - end);
        out.fields.push(Field { name: format!("unknown_{end}"), offset: end, t: gap, bits: None });
    }
    out
}
