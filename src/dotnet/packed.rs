//! Programs published as one file: a native program that starts .NET, followed
//! by the libraries, sometimes compressed.

use crate::symbols::inflate;

/// Written by .NET in all these programs, after the place of the list of files.
const MARK: [u8; 32] = [
    0x8b, 0x12, 0x02, 0xb9, 0x6a, 0x61, 0x20, 0x38, 0x72, 0x7b, 0x93, 0x02, 0x14, 0xd7, 0xa0, 0x32, 0x13, 0xf5, 0xb9, 0xe6, 0xef, 0xae, 0x33, 0x18, 0xee, 0x3b, 0x2d, 0xce, 0x24, 0xb3, 0x6a, 0xae,
];

/// Most files that are read, and size of the largest one.
const MOST: usize = 100_000;
const LARGEST: usize = 1 << 30;

#[derive(Debug, Clone, PartialEq)]
pub struct Packed {
    /// With its folder, when it has one.
    pub name: String,
    start: usize,
    size: usize,
    /// Size in the file, when it is compressed.
    compressed: Option<usize>,
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn bytes(&mut self, count: usize) -> Option<&[u8]> {
        let found = self.data.get(self.at..self.at.checked_add(count)?)?;
        self.at += count;
        Some(found)
    }

    fn short(&mut self) -> Option<u32> {
        self.bytes(4).map(|b| u32::from_le_bytes(b.try_into().unwrap()))
    }

    fn long(&mut self) -> Option<usize> {
        self.bytes(8).and_then(|b| u64::from_le_bytes(b.try_into().unwrap()).try_into().ok())
    }

    /// Its length comes first, seven bits in each byte.
    fn text(&mut self) -> Option<String> {
        let mut size = 0;
        for shift in [0, 7, 14] {
            let byte = self.bytes(1)?[0];
            size |= usize::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return self.bytes(size).map(|b| String::from_utf8_lossy(b).into_owned());
            }
        }
        None
    }
}

/// Where the list of the files is. Zero is for a program that only starts
/// another file, next to it.
fn list_place(program: &[u8]) -> Option<usize> {
    let at = program.windows(MARK.len()).position(|w| w[0] == MARK[0] && *w == MARK)?;
    let place = program.get(at.checked_sub(8)?..at)?;
    u64::from_le_bytes(place.try_into().unwrap()).try_into().ok()
}

/// Whether a native program only starts the .NET library of the same name,
/// which is next to it.
pub fn only_starts(program: &[u8]) -> bool {
    list_place(program) == Some(0)
}

/// The files inside a program. Nothing when it is no such program.
pub fn files(program: &[u8]) -> Option<Vec<Packed>> {
    let at = list_place(program).filter(|at| *at > 0)?;
    let mut r = Reader { data: program, at };
    let (version, _, count) = (r.short()?, r.short()?, r.short()? as usize);
    let _ = r.text()?;
    if !matches!(version, 1 | 2 | 6) || count > MOST {
        return None;
    }
    if version >= 2 {
        // Two files that .NET reads first, and options.
        r.bytes(5 * 8)?;
    }
    let mut out = Vec::new();
    for _ in 0..count {
        let (start, size) = (r.long()?, r.long()?);
        let compressed = if version >= 6 { Some(r.long()?).filter(|c| *c > 0) } else { None };
        r.bytes(1)?;
        out.push(Packed { name: r.text()?, start, size, compressed });
    }
    Some(out)
}

impl Packed {
    pub fn is_library(&self) -> bool {
        self.ends_with(".dll") || self.ends_with(".exe")
    }

    fn ends_with(&self, end: &str) -> bool {
        self.name.to_lowercase().ends_with(end)
    }

    /// The name without its folder.
    fn short_name(&self) -> &str {
        self.name.rsplit(['/', '\\']).next().unwrap_or(&self.name)
    }

    pub fn read(&self, program: &[u8]) -> Option<Vec<u8>> {
        let end = self.start.checked_add(self.compressed.unwrap_or(self.size))?;
        let bytes = program.get(self.start..end)?;
        match self.compressed {
            None => Some(bytes.to_vec()),
            Some(_) if self.size > LARGEST => None,
            Some(_) => inflate(bytes, self.size).filter(|b| b.len() == self.size),
        }
    }
}

/// The library where the program starts: the one that has settings.
pub fn main(files: &[Packed]) -> Option<&Packed> {
    const SETTINGS: &str = ".runtimeconfig.json";
    let name = files.iter().find_map(|f| f.name.strip_suffix(SETTINGS));
    let main = name.and_then(|n| files.iter().find(|f| f.name.strip_suffix(".dll") == Some(n)));
    main.or_else(|| files.iter().find(|f| f.is_library()))
}

/// The file with this name, with or without its folder and its end.
pub fn find<'a>(files: &'a [Packed], name: &str) -> Option<&'a Packed> {
    let is = |f: &&Packed| [f.name.as_str(), f.short_name()].iter().any(|n| n.eq_ignore_ascii_case(name));
    let without_end = |f: &&Packed| f.is_library() && f.short_name().rsplit_once('.').is_some_and(|n| n.0.eq_ignore_ascii_case(name));
    files.iter().find(is).or_else(|| files.iter().find(without_end))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program with two files, as version 1 of the format writes them.
    fn example() -> Vec<u8> {
        let mut out = b"MZ start".to_vec();
        out.extend(1000u64.to_le_bytes());
        out.extend(MARK);
        out.resize(200, 0);
        out.extend(b"library");
        out.resize(1000, 0);
        for n in [1u32, 0, 2] {
            out.extend(n.to_le_bytes());
        }
        out.extend(b"\x02id");
        for (start, size, name) in [(200u64, 7u64, "in/a.dll"), (0, 2, "in/a.runtimeconfig.json")] {
            out.extend(start.to_le_bytes());
            out.extend(size.to_le_bytes());
            out.push(1);
            out.push(name.len() as u8);
            out.extend(name.as_bytes());
        }
        out
    }

    #[test]
    fn files_are_found_and_damage_is_no_problem() {
        let program = example();
        let all = files(&program).unwrap();
        assert_eq!(all.len(), 2);
        let first = main(&all).unwrap();
        assert_eq!((first.name.as_str(), first.read(&program).unwrap().as_slice()), ("in/a.dll", &b"library"[..]));
        assert!(find(&all, "A").is_some() && find(&all, "a.dll").is_some() && find(&all, "b").is_none());
        assert!(!only_starts(&program) && files(b"MZ").is_none());
        for end in 0..program.len() {
            assert!(files(&program[..end]).is_none());
        }
        for i in 1000..program.len() {
            let mut other = program.clone();
            other[i] = 0xff;
            for f in files(&other).into_iter().flatten() {
                let _ = f.read(&other);
            }
        }
    }
}
