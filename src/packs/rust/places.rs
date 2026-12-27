//! The places of the source that a program keeps, to show them when it stops
//! with an error: a file, a line and a column.

use crate::image::Image;
use std::collections::BTreeMap;

/// Crates that the library has its own copies of.
pub const INSIDE: &[&str] = &["addr2line", "adler2", "adler", "cfg_if", "gimli", "libc", "memchr", "miniz_oxide", "object", "rustc_demangle"];

/// Another one, whose code is copied in the crates that use it.
const COPIED: &str = "hashbrown";

/// Longest path of a file.
const LONGEST: u64 = 600;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub file: String,
    pub line: u64,
    pub column: u64,
}

/// Whose source a file is.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Owner {
    /// The standard library, or a crate that is inside it.
    Library,
    /// A crate that the author uses, with its name.
    Crate(String),
    Author,
}

/// All the places of a program, by address.
pub fn read(image: &Image) -> BTreeMap<u64, Place> {
    let word = u64::from(image.abi.word());
    let size = 2 * word + 8;
    let mut out = BTreeMap::new();
    for s in image.sections.iter().filter(|s| !s.exec && s.data.len() as u64 >= size) {
        let number = |at: u64, size: u64| {
            let bytes = &s.data[at as usize..(at + size) as usize];
            bytes.iter().rev().fold(0, |v, b| v << 8 | u64::from(*b))
        };
        let last = s.data.len() as u64 - size;
        for at in (0..=last).step_by(word as usize) {
            let (file, length) = (number(at, word), number(at + word, word));
            let (line, column) = (number(at + 2 * word, 4), number(at + 2 * word + 4, 4));
            if !(4..LONGEST).contains(&length) || line == 0 || column == 0 || line > 1_000_000 || column > 10_000 {
                continue;
            }
            // Newer versions count a zero at the end.
            let path = image.bytes_at(file).get(..length as usize).and_then(|b| std::str::from_utf8(b).ok());
            let path = path.map(|p| p.strip_suffix('\0').unwrap_or(p)).filter(|p| p.ends_with(".rs") && !p.contains(char::is_control));
            out.extend(path.map(|p| (s.addr + at, Place { file: p.replace('\\', "/"), line, column })));
        }
    }
    out
}

impl Place {
    pub fn owner(&self) -> Owner {
        let f = self.file.as_str();
        // `/rustc/HASH/library/…`, and the crates that only the library uses.
        if f.starts_with("/rustc/") || f.contains("/lib/rustlib/src/rust/") || self.dependency().is_some() || self.is_relative() {
            return Owner::Library;
        }
        let crates = self.in_registry().or_else(|| f.split_once("/git/checkouts/").map(|c| c.1));
        match crates.and_then(|c| c.split('/').next()) {
            Some(name) => Owner::Crate(without_version(name).replace('-', "_")),
            None => Owner::Author,
        }
    }

    /// Whether the file has the short path that older versions give to the files
    /// of the library, when they compile the library itself.
    fn is_relative(&self) -> bool {
        const PARTS: &[&str] = &["std/", "core/", "alloc/", "panic_unwind/", "unwind/", "test/", "proc_macro/", "backtrace/"];
        self.file.strip_prefix("library/").is_some_and(|f| PARTS.iter().any(|p| f.starts_with(p)))
    }

    /// The path from the name of the crate, for those that `cargo` downloaded:
    /// `…/registry/src/INDEX/NAME-VERSION/…`, or without `src`.
    fn in_registry(&self) -> Option<&str> {
        let inside = self.file.split_once("/registry/")?.1;
        Some(inside.strip_prefix("src/").unwrap_or(inside).split_once('/')?.1)
    }

    /// The crate that only the library uses and that the file is from. Some
    /// versions give the place where the makers of Rust had it.
    fn dependency(&self) -> Option<String> {
        let makers = || self.in_registry().filter(|_| self.file.starts_with("/cargo/registry/"));
        let name = |path: &str| without_version(path.split('/').next().unwrap_or_default()).replace('-', "_");
        let listed = |c: &String| INSIDE.contains(&c.as_str()) || c == COPIED;
        self.file.strip_prefix("/rust/deps/").map(name).or_else(|| makers().map(name).filter(listed))
    }

    /// Whether the code of the file is only compiled inside the library: the rest
    /// can be copied in the crates that use it.
    pub fn is_inside(&self) -> bool {
        const FILES: &[&str] = &["/library/std/src/sys/", "/library/std/src/panicking.rs", "/library/std/src/rt.rs", "/library/std/src/thread/current", "/library/std/src/../../backtrace/", "/library/std/src/backtrace"];
        const SHARED: &[&str] = &["/sys/sync/", "/sys/thread_local/", "/sys/pal/unix/sync/"];
        self.dependency().is_some_and(|c| c != COPIED) || self.is_relative() || FILES.iter().any(|i| self.file.contains(i)) && !SHARED.iter().any(|c| self.file.contains(c))
    }

    /// Whether the code of the file of the library stays in functions of its own,
    /// because it is long.
    pub fn is_apart(&self) -> bool {
        const APART: &[&str] = &["/library/core/src/slice/sort/", "/library/alloc/src/raw_vec", "/library/std/src/thread/local.rs", "/library/std/src/sync/mp"];
        APART.iter().any(|a| self.file.contains(a))
    }

    /// The path without what depends on the computer of the author.
    pub fn short(&self) -> &str {
        let f = self.file.as_str();
        if let Some(path) = self.in_registry() {
            return path;
        }
        if let Some((_, path)) = f.split_once("/library/") {
            return path;
        }
        f.trim_start_matches("./")
    }

    /// The module that the file is for: `src/store/index.rs` is `store_index`.
    pub fn module(&self) -> String {
        let path = self.short().trim_end_matches(".rs");
        let (before, inside) = path.rsplit_once("/src/").or(path.strip_prefix("src/").map(|p| ("", p))).unwrap_or(("", path.rsplit('/').next().unwrap_or(path)));
        let krate = without_version(before.rsplit('/').next().unwrap_or_default());
        let parts = std::iter::once(krate).chain(inside.split('/')).filter(|p| !p.is_empty() && !matches!(*p, "lib" | "mod"));
        let name = parts.collect::<Vec<_>>().join("_");
        crate::model::identifier(&name)
    }
}

/// `regex-automata-0.4.9` is `regex-automata`.
fn without_version(name: &str) -> &str {
    name.rsplit_once('-').filter(|(_, v)| v.starts_with(|c: char| c.is_ascii_digit())).map_or(name, |n| n.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(file: &str) -> Place {
        Place { file: file.into(), line: 3, column: 5 }
    }

    #[test]
    fn whose_file_it_is() {
        let library = at("/rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/core/src/slice/sort/stable/drift.rs");
        assert_eq!((library.owner(), library.module().as_str()), (Owner::Library, "core_slice_sort_stable_drift"));
        assert!(!library.is_inside() && at("/rust/deps/addr2line-0.25.1/src/unit.rs").is_inside());
        // Older versions.
        let old = at("/cargo/registry/src/index.crates.io-6f17d22bba15001f/gimli-0.26.2/src/read/line.rs");
        let new = at("/cargo/registry/25cdd57fae9f0462/gimli-0.34.0/src/read/line.rs");
        assert!(new.owner() == Owner::Library && new.is_inside() && new.module() == "gimli_read_line");
        assert!(!at("/cargo/registry/25cdd57fae9f0462/hashbrown-0.17.1/src/raw.rs").is_inside());
        assert!(old.owner() == Owner::Library && old.is_inside() && at("library/std/src/rt.rs").is_inside());
        assert_eq!(at("library/shapes/src/lib.rs").owner(), Owner::Author);
        let used = at("/home/me/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/regex-automata-0.4.9/src/util/pool.rs");
        assert_eq!((used.owner(), used.module().as_str()), (Owner::Crate("regex_automata".into()), "regex_automata_util_pool"));
        assert_eq!(used.short(), "regex-automata-0.4.9/src/util/pool.rs");
        let own = at("src/store/mod.rs");
        assert_eq!((own.owner(), own.module().as_str()), (Owner::Author, "store"));
        assert_eq!(at("shop.rs").module(), "shop");
        assert_eq!(at("crates/ignore/src/walk.rs").module(), "ignore_walk");
    }
}
