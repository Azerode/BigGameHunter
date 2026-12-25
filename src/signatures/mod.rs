//! Recognises library functions included in a program, from signatures.
//!
//! A signature holds the length of a function and a hash of its bytes, without
//! those that depend on where the linker put things. It also tells which
//! functions these places lead to, which decides between functions that look
//! the same. Signature files are untrusted like programs.

mod file;
mod library;
mod search;

pub use file::{decode, encode};
pub use library::{read, Library};
pub use search::{search, Recognised};

use crate::image::{Arch, Format, Image, SymbolKind};
use std::collections::{BTreeMap, HashMap};

/// What a library is made for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub arch: Arch,
    pub format: Format,
}

/// How bytes that the linker writes lead to their target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Distance from the end of a field of 4 bytes.
    Relative,
    Absolute,
    /// Distance to a place that holds the address, or to the target itself when
    /// the linker made it simpler.
    Table,
    /// A call or a jump of ARM64.
    Branch,
    /// Not followed.
    Other,
}

const KINDS: [Kind; 5] = [Kind::Relative, Kind::Absolute, Kind::Table, Kind::Branch, Kind::Other];

/// Bytes of a function that the linker writes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Change {
    pub at: u32,
    pub size: u8,
    /// Where the address is, from `at`.
    pub field: u8,
    pub kind: Kind,
    /// Name of the function or variable it leads to.
    pub to: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Signature {
    pub name: String,
    pub length: u32,
    /// Hash of the first bytes, to find candidates fast.
    pub start: u32,
    pub hash: u64,
    pub changes: Vec<Change>,
}

/// Signatures of one library, in one or more versions.
#[derive(Debug, Clone, PartialEq)]
pub struct Set {
    pub library: String,
    pub target: Target,
    pub signatures: Vec<Signature>,
}

/// Signature files that come with the application. `tools/signatures.py` makes them.
const INCLUDED: &[(Target, &[u8])] = &[
    (Target { arch: Arch::X64, format: Format::Elf }, include_bytes!("included/glibc-x64.sig")),
    (Target { arch: Arch::X86, format: Format::Elf }, include_bytes!("included/glibc-x86.sig")),
    (Target { arch: Arch::Arm64, format: Format::Elf }, include_bytes!("included/glibc-arm64.sig")),
    (Target { arch: Arch::X64, format: Format::Elf }, include_bytes!("included/musl-x64.sig")),
    (Target { arch: Arch::X86, format: Format::Elf }, include_bytes!("included/musl-x86.sig")),
    (Target { arch: Arch::Arm64, format: Format::Elf }, include_bytes!("included/musl-arm64.sig")),
    (Target { arch: Arch::X64, format: Format::Pe }, include_bytes!("included/mingw-x64.sig")),
    (Target { arch: Arch::X86, format: Format::Pe }, include_bytes!("included/mingw-x86.sig")),
];

/// Signatures that come with the application, for one kind of program.
pub fn included(image: &Image) -> Vec<Set> {
    let target = Target { arch: image.arch, format: image.format };
    INCLUDED.iter().filter(|s| s.0 == target).filter_map(|s| decode(s.1).ok()).collect()
}

/// Bytes that decide which signatures are compared.
const START: usize = 16;
/// Shorter functions are only recognised by what calls them.
const SHORTEST: usize = 5;

/// Hash of bytes without those of the changes. `None` when nothing is left.
fn hash(bytes: &[u8], changes: &[Change]) -> u64 {
    let mut value = 0xcbf2_9ce4_8422_2325_u64;
    let mut add = |b: &[u8]| {
        for &b in b {
            value = (value ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
            value ^= value >> 29;
        }
    };
    let mut at = 0;
    for c in changes {
        let start = (c.at as usize).min(bytes.len());
        if start > at {
            add(&bytes[at..start]);
        }
        at = at.max(start + usize::from(c.size));
    }
    add(bytes.get(at..).unwrap_or(&[]));
    value
}

/// Number of bytes that the hash covers.
fn weight(length: u32, changes: &[Change]) -> usize {
    let mut free = 0;
    let mut at = 0;
    for c in changes {
        free += c.at.saturating_sub(at);
        at = at.max(c.at + u32::from(c.size));
    }
    (free + length.saturating_sub(at)) as usize
}

/// Libraries included in a program, with the number of functions recognised
/// among those that its tables list or that a call seems to lead to. This needs
/// no analysis of the program.
pub fn libraries(image: &Image, sets: &[Set]) -> BTreeMap<String, usize> {
    let listed = image.symbols.iter().filter(|s| matches!(s.kind, SymbolKind::Function)).map(|s| s.addr);
    let mut starts: Vec<u64> = image.unwind.iter().map(|u| u.0).chain(listed).chain(image.entry).collect();
    for s in image.sections.iter().filter(|s| s.exec) {
        starts.extend(search::called(image, s.addr, &s.data));
    }
    starts.sort_unstable();
    starts.dedup();
    let mut out = BTreeMap::new();
    for set in search(image, sets, &starts).names.into_values().filter_map(|n| n.1) {
        *out.entry(sets[set].library.clone()).or_default() += 1;
    }
    out
}

impl Set {
    /// Makes the signatures of libraries that belong together.
    pub fn new(name: &str, target: Target, libraries: &[Library]) -> Set {
        let mut signatures = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for l in libraries {
            // The best name of each function, whatever name its caller uses.
            let best: HashMap<&String, &String> = l.aliases.iter().collect();
            let plain = |n: &String| best.get(n).map_or_else(|| n.clone(), |b| (*b).clone());
            for f in &l.functions {
                let changes: Vec<Change> =
                    f.changes.iter().map(|c| Change { to: c.to.as_ref().map(plain), ..c.clone() }).collect();
                let length = f.bytes.len() as u32;
                if weight(length, &changes) < SHORTEST {
                    continue;
                }
                let start = hash(&f.bytes[..f.bytes.len().min(START)], &changes) as u32;
                let s = Signature { name: f.names[0].clone(), length, start, hash: hash(&f.bytes, &changes), changes };
                if seen.insert(s.clone()) {
                    signatures.push(s);
                }
            }
        }
        signatures.sort_by(|a, b| (&a.name, a.length, a.hash).cmp(&(&b.name, b.length, b.hash)));
        Set { library: name.to_string(), target, signatures }
    }
}
