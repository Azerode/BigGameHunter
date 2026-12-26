//! The metadata of a .NET program: heaps, and tables of fixed columns. The
//! layout is that of ECMA-335, partition II. Rows are numbered from 1, and 0
//! means none. Whatever a damaged file says, reading gives a value: zero or
//! nothing when the place does not exist.

use crate::image::Image;

/// What a column holds.
#[derive(Clone, Copy)]
enum Col {
    Two,
    Four,
    Text,
    Guid,
    Blob,
    /// A row of this table.
    Row(u8),
    /// A row of one of several tables, told by the lowest bits.
    Coded(&'static Coded),
}

/// Number of bits for the table, and the tables. 0xff is not used.
pub struct Coded(u32, &'static [u8]);

pub const MODULE: u8 = 0x00;
pub const TYPE_REF: u8 = 0x01;
pub const TYPE_DEF: u8 = 0x02;
pub const FIELD: u8 = 0x04;
pub const METHOD: u8 = 0x06;
pub const PARAM: u8 = 0x08;
pub const INTERFACE: u8 = 0x09;
pub const MEMBER_REF: u8 = 0x0a;
pub const CONSTANT: u8 = 0x0b;
pub const ATTRIBUTE: u8 = 0x0c;
pub const LAYOUT: u8 = 0x0f;
pub const FIELD_LAYOUT: u8 = 0x10;
pub const STANDALONE: u8 = 0x11;
pub const EVENT_MAP: u8 = 0x12;
pub const EVENT: u8 = 0x14;
pub const PROPERTY_MAP: u8 = 0x15;
pub const PROPERTY: u8 = 0x17;
pub const SEMANTICS: u8 = 0x18;
pub const METHOD_IMPL: u8 = 0x19;
pub const MODULE_REF: u8 = 0x1a;
pub const TYPE_SPEC: u8 = 0x1b;
pub const IMPLEMENTATION_MAP: u8 = 0x1c;
pub const FIELD_RVA: u8 = 0x1d;
pub const ASSEMBLY: u8 = 0x20;
pub const ASSEMBLY_REF: u8 = 0x23;
pub const EXPORTED_TYPE: u8 = 0x27;
pub const RESOURCE: u8 = 0x28;
pub const NESTED: u8 = 0x29;
pub const GENERIC_PARAM: u8 = 0x2a;
pub const METHOD_SPEC: u8 = 0x2b;
pub const CONSTRAINT: u8 = 0x2c;
// Those of symbols.
const DOCUMENT: u8 = 0x30;
pub const LOCAL_SCOPE: u8 = 0x32;
pub const LOCAL_VARIABLE: u8 = 0x33;
const LOCAL_CONSTANT: u8 = 0x34;
const IMPORT_SCOPE: u8 = 0x35;

pub static TYPE: Coded = Coded(2, &[TYPE_DEF, TYPE_REF, TYPE_SPEC]);
pub static HAS_CONSTANT: Coded = Coded(2, &[FIELD, PARAM, PROPERTY]);
pub static HAS_ATTRIBUTE: Coded = Coded(
    5,
    &[
        METHOD, FIELD, TYPE_REF, TYPE_DEF, PARAM, INTERFACE, MEMBER_REF, MODULE, 0x0e, PROPERTY, EVENT, STANDALONE, MODULE_REF,
        TYPE_SPEC, ASSEMBLY, ASSEMBLY_REF, 0x26, EXPORTED_TYPE, 0x28, GENERIC_PARAM, CONSTRAINT, METHOD_SPEC,
    ],
);
static HAS_MARSHAL: Coded = Coded(1, &[FIELD, PARAM]);
static HAS_SECURITY: Coded = Coded(2, &[TYPE_DEF, METHOD, ASSEMBLY]);
pub static MEMBER_PARENT: Coded = Coded(3, &[TYPE_DEF, TYPE_REF, MODULE_REF, METHOD, TYPE_SPEC]);
pub static HAS_SEMANTICS: Coded = Coded(1, &[EVENT, PROPERTY]);
pub static METHOD_ANY: Coded = Coded(1, &[METHOD, MEMBER_REF]);
pub static MEMBER: Coded = Coded(1, &[FIELD, METHOD]);
static IMPLEMENTATION: Coded = Coded(2, &[0x26, ASSEMBLY_REF, EXPORTED_TYPE]);
pub static ATTRIBUTE_TYPE: Coded = Coded(3, &[0xff, 0xff, METHOD, MEMBER_REF]);
pub static SCOPE: Coded = Coded(2, &[MODULE, MODULE_REF, ASSEMBLY_REF, TYPE_REF]);
pub static OWNER: Coded = Coded(1, &[TYPE_DEF, METHOD]);

/// The tables of programs, and those that only symbols have.
const SCHEMA: [&[Col]; 0x36] = {
    use Col::*;
    [
        /* 00 Module */ &[Two, Text, Guid, Guid, Guid],
        /* 01 TypeRef */ &[Coded(&SCOPE), Text, Text],
        /* 02 TypeDef */ &[Four, Text, Text, Coded(&TYPE), Row(FIELD), Row(METHOD)],
        /* 03 FieldPtr */ &[Row(FIELD)],
        /* 04 Field */ &[Two, Text, Blob],
        /* 05 MethodPtr */ &[Row(METHOD)],
        /* 06 Method */ &[Four, Two, Two, Text, Blob, Row(PARAM)],
        /* 07 ParamPtr */ &[Row(PARAM)],
        /* 08 Param */ &[Two, Two, Text],
        /* 09 InterfaceImpl */ &[Row(TYPE_DEF), Coded(&TYPE)],
        /* 0a MemberRef */ &[Coded(&MEMBER_PARENT), Text, Blob],
        /* 0b Constant */ &[Two, Coded(&HAS_CONSTANT), Blob],
        /* 0c CustomAttribute */ &[Coded(&HAS_ATTRIBUTE), Coded(&ATTRIBUTE_TYPE), Blob],
        /* 0d FieldMarshal */ &[Coded(&HAS_MARSHAL), Blob],
        /* 0e DeclSecurity */ &[Two, Coded(&HAS_SECURITY), Blob],
        /* 0f ClassLayout */ &[Two, Four, Row(TYPE_DEF)],
        /* 10 FieldLayout */ &[Four, Row(FIELD)],
        /* 11 StandAloneSig */ &[Blob],
        /* 12 EventMap */ &[Row(TYPE_DEF), Row(EVENT)],
        /* 13 EventPtr */ &[Row(EVENT)],
        /* 14 Event */ &[Two, Text, Coded(&TYPE)],
        /* 15 PropertyMap */ &[Row(TYPE_DEF), Row(PROPERTY)],
        /* 16 PropertyPtr */ &[Row(PROPERTY)],
        /* 17 Property */ &[Two, Text, Blob],
        /* 18 MethodSemantics */ &[Two, Row(METHOD), Coded(&HAS_SEMANTICS)],
        /* 19 MethodImpl */ &[Row(TYPE_DEF), Coded(&METHOD_ANY), Coded(&METHOD_ANY)],
        /* 1a ModuleRef */ &[Text],
        /* 1b TypeSpec */ &[Blob],
        /* 1c ImplMap */ &[Two, Coded(&MEMBER), Text, Row(MODULE_REF)],
        /* 1d FieldRVA */ &[Four, Row(FIELD)],
        /* 1e EncLog */ &[Four, Four],
        /* 1f EncMap */ &[Four],
        /* 20 Assembly */ &[Four, Two, Two, Two, Two, Four, Blob, Text, Text],
        /* 21 AssemblyProcessor */ &[Four],
        /* 22 AssemblyOS */ &[Four, Four, Four],
        /* 23 AssemblyRef */ &[Two, Two, Two, Two, Four, Blob, Text, Text, Blob],
        /* 24 AssemblyRefProcessor */ &[Four, Row(ASSEMBLY_REF)],
        /* 25 AssemblyRefOS */ &[Four, Four, Four, Row(ASSEMBLY_REF)],
        /* 26 File */ &[Four, Text, Blob],
        /* 27 ExportedType */ &[Four, Four, Text, Text, Coded(&IMPLEMENTATION)],
        /* 28 ManifestResource */ &[Four, Four, Text, Coded(&IMPLEMENTATION)],
        /* 29 NestedClass */ &[Row(TYPE_DEF), Row(TYPE_DEF)],
        /* 2a GenericParam */ &[Two, Two, Coded(&OWNER), Text],
        /* 2b MethodSpec */ &[Coded(&METHOD_ANY), Blob],
        /* 2c GenericParamConstraint */ &[Row(GENERIC_PARAM), Coded(&TYPE)],
        /* 2d to 2f */ &[],
        &[],
        &[],
        /* 30 Document */ &[Blob, Guid, Blob, Guid],
        /* 31 MethodDebugInformation */ &[Row(DOCUMENT), Blob],
        /* 32 LocalScope */ &[Row(METHOD), Row(IMPORT_SCOPE), Row(LOCAL_VARIABLE), Row(LOCAL_CONSTANT), Four, Four],
        /* 33 LocalVariable */ &[Two, Two, Text],
        /* 34 LocalConstant */ &[Text, Blob],
        /* 35 ImportScope */ &[Row(IMPORT_SCOPE), Blob],
    ]
};

#[derive(Default, Clone)]
struct Table {
    rows: u32,
    /// Place of the first row in the stream of tables.
    start: usize,
    width: usize,
    /// Offset and size of each column.
    columns: Vec<(usize, usize)>,
}

/// A row of a table, as tokens name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Row {
    pub table: u8,
    pub row: u32,
}

impl Row {
    pub fn token(self) -> u32 {
        u32::from(self.table) << 24 | self.row
    }

    pub fn of_token(token: u32) -> Row {
        Row { table: (token >> 24) as u8, row: token & 0xff_ffff }
    }
}

pub struct Tables {
    /// Version of the runtime that the program was made for.
    pub version: String,
    /// The number of the program that symbols are for.
    pub id: Vec<u8>,
    tables: Vec<Table>,
    data: Vec<u8>,
    /// Where they are in the metadata.
    place: usize,
    texts: Vec<u8>,
    blobs: Vec<u8>,
    user: Vec<u8>,
}

/// Flags and entry point of the header of .NET programs.
pub struct Header {
    pub flags: u32,
    pub entry: u32,
    pub tables: Tables,
    /// Address of the metadata.
    pub metadata: u64,
}

pub fn number(bytes: &[u8], at: usize, size: usize) -> u64 {
    let bytes = at.checked_add(size).and_then(|end| bytes.get(at..end)).unwrap_or(&[]);
    bytes.iter().rev().fold(0, |v, &b| v << 8 | u64::from(b))
}

/// Reads the header at an address.
pub fn load(image: &Image, at: u64) -> Result<Header, String> {
    let header = image.bytes_at(at);
    let broken = || "the .NET tables of this file are damaged".to_string();
    if header.len() < 72 {
        return Err(broken());
    }
    let metadata = image.base.wrapping_add(number(header, 8, 4));
    let tables = Tables::load(image.bytes_at(metadata)).ok_or_else(broken)?;
    Ok(Header { flags: number(header, 16, 4) as u32, entry: number(header, 20, 4) as u32, tables, metadata })
}

impl Tables {
    pub fn load(metadata: &[u8]) -> Option<Tables> {
        if metadata.get(..4)? != b"BSJB" {
            return None;
        }
        let length = number(metadata, 12, 4) as usize;
        let version = metadata.get(16..16usize.checked_add(length)?)?;
        let version = String::from_utf8_lossy(version).trim_end_matches('\0').to_string();
        let mut at = 16 + length;
        let count = number(metadata, at + 2, 2);
        at += 4;
        let mut outside = [0; 64];
        let mut out = Tables { version, id: Vec::new(), tables: vec![Table::default(); SCHEMA.len()], data: Vec::new(), place: 0, texts: Vec::new(), blobs: Vec::new(), user: Vec::new() };
        for _ in 0..count.min(64) {
            let (start, size) = (number(metadata, at, 4) as usize, number(metadata, at + 4, 4) as usize);
            let name: Vec<u8> = metadata.get(at + 8..)?.iter().take(32).take_while(|b| **b != 0).copied().collect();
            at += 8 + (name.len() / 4 + 1) * 4;
            let rest = metadata.get(start..).unwrap_or(&[]);
            let bytes = rest[..size.min(rest.len())].to_vec();
            match &name[..] {
                b"#~" | b"#-" => (out.data, out.place) = (bytes, start),
                // The first one counts when a file repeats a name to confuse its readers.
                b"#Strings" if out.texts.is_empty() => out.texts = bytes,
                b"#Blob" if out.blobs.is_empty() => out.blobs = bytes,
                b"#US" if out.user.is_empty() => out.user = bytes,
                b"#Pdb" => {
                    outside = rows_outside(&bytes);
                    out.id = bytes.into_iter().take(20).collect();
                }
                _ => {}
            }
        }
        out.lay_out(&outside)?;
        Some(out)
    }

    /// Finds the place of every table and column.
    fn lay_out(&mut self, outside: &[u32; 64]) -> Option<()> {
        let sizes = *self.data.get(6)?;
        let present = number(&self.data, 8, 8);
        let mut at = 24;
        let mut rows = [0u32; 64];
        for (i, r) in rows.iter_mut().enumerate().filter(|(i, _)| present >> i & 1 == 1) {
            *r = number(&self.data, at, 4) as u32;
            at += 4;
            // Without the size of its rows, those after it cannot be found.
            if i >= SCHEMA.len() && outside.iter().all(|r| *r == 0) {
                return None;
            }
        }
        rows.iter_mut().zip(outside).filter(|(r, _)| **r == 0).for_each(|(r, o)| *r = *o);
        if sizes & 0x40 != 0 {
            at += 4;
        }
        let heap = |bit: u8| if sizes & bit != 0 { 4 } else { 2 };
        let width = |c: &Col| match c {
            Col::Two => 2,
            Col::Four => 4,
            Col::Text => heap(1),
            Col::Guid => heap(2),
            Col::Blob => heap(4),
            Col::Row(t) => if rows[usize::from(*t)] > 0xffff { 4 } else { 2 },
            Col::Coded(Coded(bits, tables)) => {
                let most = tables.iter().filter(|t| **t != 0xff).map(|t| rows[usize::from(*t)]).max().unwrap_or(0);
                if most >= 1 << (16 - bits) { 4 } else { 2 }
            }
        };
        for (i, schema) in SCHEMA.iter().enumerate() {
            let here = if present >> i & 1 == 1 { rows[i] } else { 0 };
            let mut table = Table { rows: here, start: at, ..Table::default() };
            for c in *schema {
                table.columns.push((table.width, width(c)));
                table.width += width(c);
            }
            // A table cannot have more rows than the file has room for.
            let room = self.data.len().saturating_sub(at) / table.width.max(1);
            table.rows = table.rows.min(room as u32);
            at += table.rows as usize * table.width;
            self.tables[i] = table;
        }
        Some(())
    }

    pub fn count(&self, table: u8) -> u32 {
        self.tables.get(usize::from(table)).map_or(0, |t| t.rows)
    }

    /// A column of a row. Text and blobs are places in their heaps.
    pub fn cell(&self, table: u8, row: u32, column: usize) -> u32 {
        let Some(t) = self.tables.get(usize::from(table)).filter(|t| row > 0 && row <= t.rows) else { return 0 };
        let (offset, size) = t.columns[column];
        number(&self.data, t.start + (row as usize - 1) * t.width + offset, size) as u32
    }

    /// Where a row is, from the start of the metadata.
    pub fn place(&self, table: u8, row: u32) -> usize {
        self.tables.get(usize::from(table)).map_or(0, |t| self.place + t.start + (row as usize).saturating_sub(1) * t.width)
    }

    pub fn coded(&self, table: u8, row: u32, column: usize, kind: &Coded) -> Option<Row> {
        decode(self.cell(table, row, column), kind)
    }

    /// The text that a column names.
    pub fn text(&self, table: u8, row: u32, column: usize) -> String {
        let at = self.cell(table, row, column) as usize;
        let bytes = self.texts.get(at..).unwrap_or(&[]);
        let end = bytes.iter().take(4096).position(|b| *b == 0).unwrap_or(0);
        String::from_utf8_lossy(&bytes[..end]).into_owned()
    }

    /// The bytes that a column names.
    pub fn blob(&self, table: u8, row: u32, column: usize) -> &[u8] {
        sized(&self.blobs, self.cell(table, row, column) as usize)
    }

    /// A text in the code of the program, as UTF-16.
    pub fn user_text(&self, at: u32) -> Vec<u16> {
        sized(&self.user, at as usize).chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect()
    }

    /// Rows of a list that a row starts, and that the next row ends.
    pub fn run(&self, table: u8, row: u32, column: usize, listed: u8) -> std::ops::Range<u32> {
        let last = self.count(listed) + 1;
        let start = self.cell(table, row, column).clamp(1, last);
        let end = if row < self.count(table) { self.cell(table, row + 1, column).clamp(1, last) } else { last };
        start..end.max(start)
    }
}

/// Number of rows of the tables that symbols name but that are in the program.
fn rows_outside(bytes: &[u8]) -> [u32; 64] {
    let named = number(bytes, 24, 8);
    let mut at = 32;
    std::array::from_fn(|i| {
        if named >> i & 1 == 0 {
            return 0;
        }
        at += 4;
        number(bytes, at - 4, 4) as u32
    })
}

pub fn decode(value: u32, Coded(bits, tables): &Coded) -> Option<Row> {
    let table = *tables.get((value & ((1 << bits) - 1)) as usize)?;
    let row = value >> bits;
    (table != 0xff && row != 0).then_some(Row { table, row })
}

/// Bytes that start with their own length.
fn sized(heap: &[u8], at: usize) -> &[u8] {
    let mut rest = heap.get(at..).unwrap_or(&[]);
    match compressed(&mut rest) {
        Some(n) => rest.get(..n as usize).unwrap_or(&[]),
        None => &[],
    }
}

/// A number that takes one, two or four bytes.
pub fn compressed(bytes: &mut &[u8]) -> Option<u32> {
    let first = *bytes.first()?;
    let (size, mask) = match first {
        0..=0x7f => (1, 0x7f),
        0x80..=0xbf => (2, 0x3fff),
        0xc0..=0xdf => (4, 0x1fff_ffff),
        _ => return None,
    };
    let (n, rest) = bytes.split_at_checked(size)?;
    *bytes = rest;
    Some(n.iter().fold(0u32, |v, b| v << 8 | u32::from(*b)) & mask)
}
