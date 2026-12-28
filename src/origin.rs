//! How the file was made: the tools that built it, and those that hid its code
//! afterwards.

use crate::image::{Format, Image};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Origin {
    /// Compilers and linkers, in words. The one that made most of it first.
    pub tools: Vec<String>,
    /// Why the code in the file is not the one that runs.
    pub hidden: Option<Hidden>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hidden {
    /// The tool, when it left its name.
    pub tool: Option<&'static str>,
    /// What shows it.
    pub evidence: String,
}

/// Most tools that are told.
const MOST: usize = 4;

/// Names that tools give to their sections, or the start of them.
const SECTIONS: &[(&str, &str)] = &[
    ("UPX0", "UPX"), ("UPX1", "UPX"), (".aspack", "ASPack"), (".adata", "ASPack"), (".MPRESS1", "MPRESS"), (".MPRESS2", "MPRESS"),
    (".petite", "Petite"), (".nsp0", "NsPack"), (".nsp1", "NsPack"), ("PEC2", "PECompact"), ("pec1", "PECompact"), (".RLPack", "RLPack"),
    (".Upack", "Upack"), (".ByDwing", "Upack"), ("PELOCKnt", "PELock"), (".themida", "Themida"), (".winlice", "WinLicense"),
    (".vmp0", "VMProtect"), (".vmp1", "VMProtect"), (".vmp2", "VMProtect"), (".enigma1", "Enigma Protector"), (".enigma2", "Enigma Protector"),
];

/// Reads what the file says of its own making.
/// `notes` has the texts that compilers of Linux leave in a section of their own.
pub fn find(file: &[u8], image: &Image, notes: &[u8]) -> Origin {
    let mut tools = Vec::new();
    match image.format {
        Format::Pe => {
            tools.extend(linker(file));
            for s in image.sections.iter().filter(|s| !s.exec) {
                signed(&s.data, false, &mut tools);
            }
        }
        Format::Elf => signed(notes, true, &mut tools),
    }
    // Each file that was linked can have the text of its compiler.
    let mut counts: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    for (i, t) in tools.iter().enumerate() {
        counts.entry(t).or_insert((0, i)).0 += 1;
    }
    let mut order: Vec<(&str, (usize, usize))> = counts.into_iter().collect();
    order.sort_by_key(|(_, (count, first))| (std::cmp::Reverse(*count), *first));
    let tools = order.into_iter().take(MOST).map(|t| t.0.to_string()).collect();
    Origin { tools, hidden: hidden(file, image) }
}

/// The texts that compilers sign with, such as `GCC: (GNU) 13.2.0`. `all` when
/// the place has nothing else.
fn signed(data: &[u8], all: bool, out: &mut Vec<String>) {
    /// Longest one that is read.
    const LONGEST: usize = 120;
    const SIGNS: &[&[u8]] = &[b"GCC: (", b"clang version "];
    let mut start = 0;
    while start < data.len() {
        let end = data[start..].iter().position(|b| *b == 0).map_or(data.len(), |i| start + i);
        let text = &data[start..end];
        // Clang adds who distributes it before its name.
        let near = &text[..text.len().min(LONGEST)];
        let known = all || SIGNS.iter().any(|s| near.starts_with(s)) || near.windows(15).any(|w| w == b" clang version ");
        if known && text.len() <= LONGEST && text.iter().all(|b| (b' '..=b'~').contains(b)) && text.iter().any(u8::is_ascii_digit) {
            let text = String::from_utf8_lossy(text);
            out.push(text.strip_prefix("GCC: ").map_or(text.to_string(), |t| format!("GCC {t}")));
        }
        start = end + 1;
    }
}

/// The linker of a Windows program. Those of Microsoft leave a mark, and their
/// version is that of Visual Studio.
fn linker(file: &[u8]) -> Option<String> {
    let number = |at: usize| Some(u32::from_le_bytes(file.get(at..at + 4)?.try_into().ok()?) as usize);
    let header = number(0x3c)?;
    let start = file.get(..header.min(4096))?;
    let version = file.get(header + 26..header + 28)?;
    let (major, minor) = (version[0], version[1]);
    // The first lines, for the systems that cannot start it.
    if start.windows(30).any(|w| w == b"This program must be run under") {
        return Some("a compiler of Borland or Embarcadero".into());
    }
    if !start.windows(4).any(|w| w == b"Rich") {
        return None;
    }
    let studio = match (major, minor) {
        (6, _) => "Visual Studio 6",
        (7, 0) => "Visual Studio .NET 2002",
        (7, _) => "Visual Studio .NET 2003",
        (8, _) => "Visual Studio 2005",
        (9, _) => "Visual Studio 2008",
        (10, _) => "Visual Studio 2010",
        (11, _) => "Visual Studio 2012",
        (12, _) => "Visual Studio 2013",
        (14, 0..=9) => "Visual Studio 2015",
        (14, 10..=19) => "Visual Studio 2017",
        (14, 20..=29) => "Visual Studio 2019",
        (14, 30..=49) => "Visual Studio 2022",
        (14, 50..=59) => "Visual Studio 2026",
        _ => return Some(format!("Microsoft linker {major}.{minor:02}")),
    };
    Some(format!("{studio} (linker {major}.{minor:02})"))
}

/// How many bits each byte really says, from 0 to 8. Code is near 6, and what is
/// compressed or encrypted near 8.
fn density(data: &[u8]) -> f64 {
    let mut counts = [0usize; 256];
    data.iter().for_each(|b| counts[usize::from(*b)] += 1);
    let share = |c: usize| c as f64 / data.len() as f64;
    counts.iter().filter(|c| **c > 0).map(|c| -share(*c) * share(*c).log2()).sum()
}

fn hidden(file: &[u8], image: &Image) -> Option<Hidden> {
    let named = image.sections.iter().find_map(|s| Some((&s.name, SECTIONS.iter().find(|k| s.name.starts_with(k.0))?.1)));
    if let Some((section, tool)) = named {
        return Some(Hidden { tool: Some(tool), evidence: format!("has the section {section}") });
    }
    // On Linux, UPX removes the names of the sections, and signs next to the header.
    let unnamed = image.format == Format::Elf && image.sections.iter().all(|s| s.name.starts_with("segment"));
    if unnamed && file.get(..file.len().min(1024))?.windows(4).any(|w| w == b"UPX!") {
        return Some(Hidden { tool: Some("UPX"), evidence: "has its mark after the header".into() });
    }
    // The code of these programs is not that of the processor.
    if image.dotnet.is_some() {
        return None;
    }
    /// A few bytes can look like anything.
    const ENOUGH: usize = 4096;
    const DENSE: f64 = 7.2;
    /// What unpacks a program asks for the other functions of the system itself.
    /// Other programs can keep their pictures among the code.
    const IMPORTS: usize = 40;
    if image.imports.len() > IMPORTS {
        return None;
    }
    let dense = image.sections.iter().find(|s| s.exec && s.data.len() >= ENOUGH && density(&s.data) >= DENSE)?;
    Some(Hidden { tool: None, evidence: format!("the code in {} looks compressed or encrypted", dense.name) })
}

impl Hidden {
    /// What the reader has to know before the source.
    pub fn warning(&self) -> String {
        let how = match self.tool {
            Some(tool) => format!("this program was packed or protected with {tool}"),
            None => format!("this program seems packed or protected: {}", self.evidence),
        };
        let advice = if self.tool == Some("UPX") { ". `upx -d` gives the program back" } else { "" };
        format!("{how}. What is shown is mostly the code that starts it, not its own{advice}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compilers_sign_their_work() {
        let mut out = Vec::new();
        signed(b"GCC: (Ubuntu 13.2.0-23ubuntu4) 13.2.0\0Ubuntu clang version 18.1.3 (1ubuntu1)\0a GCC: (x) 1\0GCC: (%s)\0GCC: (\x01) 1\0", false, &mut out);
        assert_eq!(out, ["GCC (Ubuntu 13.2.0-23ubuntu4) 13.2.0", "Ubuntu clang version 18.1.3 (1ubuntu1)"]);
        out.clear();
        signed(b"\0Linker: LLD 18.1.3\0", true, &mut out);
        assert_eq!(out, ["Linker: LLD 18.1.3"]);
    }

    #[test]
    fn compressed_data_is_dense() {
        assert_eq!(density(&[7; 100]), 0.0);
        let all: Vec<u8> = (0..=255).collect();
        assert_eq!(density(&all), 8.0);
        assert!(density(b"int main(void) { return total(array, 3); }") < 5.0);
    }

    #[test]
    fn linkers_have_the_version_of_their_studio() {
        let mut file = vec![0; 300];
        file[0x3c] = 200;
        assert_eq!(linker(&file), None);
        file[100..104].copy_from_slice(b"Rich");
        (file[226], file[227]) = (14, 38);
        assert_eq!(linker(&file).as_deref(), Some("Visual Studio 2022 (linker 14.38)"));
        (0..file.len()).for_each(|end| _ = linker(&file[..end]));
    }
}
