//! What the window remembers from one time to the next, in a small text file:
//! its size, and the last programs with the function that was shown.

use std::path::{Path, PathBuf};

/// Programs that are remembered.
const MOST: usize = 10;
/// Largest file that is read.
const LARGEST: u64 = 1 << 20;
const FIRST_LINE: &str = "BigGameHunter window 1";

/// A program that was open, with what was used to read it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Recent {
    pub program: PathBuf,
    pub project: Option<PathBuf>,
    pub symbols: Option<PathBuf>,
    pub signatures: Vec<PathBuf>,
    /// Address of the function that was shown last.
    pub place: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Memory {
    /// Where it is written. Nothing is, without it.
    pub file: Option<PathBuf>,
    /// Width and height of the window.
    pub size: Option<(u32, u32)>,
    pub maximized: bool,
    /// The last one first.
    pub recent: Vec<Recent>,
}

/// The folder where the programs of the user keep their settings.
fn file() -> Option<PathBuf> {
    let folder = |name: &str| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    let settings = if cfg!(windows) {
        folder("APPDATA")
    } else {
        folder("XDG_CONFIG_HOME").or_else(|| Some(super::places::home()?.join(".config")))
    };
    Some(settings?.join("BigGameHunter").join("window.txt"))
}

impl Memory {
    pub fn load() -> Memory {
        let Some(file) = file() else { return Memory::default() };
        let small = std::fs::metadata(&file).is_ok_and(|m| m.len() <= LARGEST);
        let text = Some(&file).filter(|_| small).and_then(|f| std::fs::read_to_string(f).ok());
        Memory { file: Some(file), ..Memory::read(&text.unwrap_or_default()) }
    }

    /// Lines that make no sense are left out: another version can have written them.
    fn read(text: &str) -> Memory {
        let mut out = Memory::default();
        let mut lines = text.lines();
        if lines.next() != Some(FIRST_LINE) {
            return out;
        }
        for line in lines {
            let (word, rest) = line.split_once('\t').unwrap_or((line, ""));
            match word {
                "size" => {
                    let size = rest.split_once('\t').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
                    // A window that nobody can find or use is worse than the usual one.
                    out.size = size.filter(|(w, h)| (400..=16_000).contains(w) && (300..=16_000).contains(h));
                }
                "maximized" => out.maximized = true,
                "program" if out.recent.len() < MOST && !rest.is_empty() => out.recent.push(Recent { program: rest.into(), ..Recent::default() }),
                _ => {
                    let Some(last) = out.recent.last_mut().filter(|_| !rest.is_empty()) else { continue };
                    match word {
                        "project" => last.project = Some(rest.into()),
                        "symbols" => last.symbols = Some(rest.into()),
                        "signatures" => last.signatures.push(rest.into()),
                        "place" => last.place = u64::from_str_radix(rest, 16).ok(),
                        _ => {}
                    }
                }
            }
        }
        out
    }

    fn write(&self) -> String {
        let mut out = format!("{FIRST_LINE}\n");
        if let Some((w, h)) = self.size {
            out.push_str(&format!("size\t{w}\t{h}\n"));
        }
        if self.maximized {
            out.push_str("maximized\n");
        }
        for r in &self.recent {
            // A few names cannot be written as text.
            let Some(program) = plain(&r.program) else { continue };
            out.push_str(&format!("program\t{program}\n"));
            let files = [("project", &r.project), ("symbols", &r.symbols)].into_iter().filter_map(|(w, f)| Some((w, f.as_ref()?)));
            for (word, file) in files.chain(r.signatures.iter().map(|f| ("signatures", f))) {
                if let Some(file) = plain(file) {
                    out.push_str(&format!("{word}\t{file}\n"));
                }
            }
            if let Some(place) = r.place {
                out.push_str(&format!("place\t{place:x}\n"));
            }
        }
        out
    }

    /// Failing to remember is no reason to disturb the user.
    pub fn save(&self) {
        let Some(file) = &self.file else { return };
        if let Some(folder) = file.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        let _ = crate::replace(file, self.write().as_bytes());
    }

    pub fn find(&self, program: &Path) -> Option<&Recent> {
        let program = whole(program);
        self.recent.iter().find(|r| r.program == program)
    }

    /// Puts a program first in the list.
    pub fn add(&mut self, mut new: Recent) {
        new.program = whole(&new.program);
        for file in new.project.iter_mut().chain(&mut new.symbols).chain(&mut new.signatures) {
            *file = whole(file);
        }
        // Another window can have opened something since.
        if let Some(text) = self.file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()) {
            self.recent = Memory::read(&text).recent;
        }
        self.recent.retain(|r| r.program != new.program);
        self.recent.insert(0, new);
        self.recent.truncate(MOST);
    }
}

/// The next start can be in another folder.
fn whole(file: &Path) -> PathBuf {
    std::path::absolute(file).unwrap_or_else(|_| file.to_path_buf())
}

fn plain(file: &Path) -> Option<&str> {
    file.to_str().filter(|f| !f.contains(['\n', '\r']))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_remembered_is_read_again() {
        let mut memory = Memory { size: Some((1500, 900)), maximized: true, ..Memory::default() };
        let place = |n: &str| std::env::temp_dir().join(n);
        for i in 0..12 {
            memory.add(Recent { program: place(&format!("p{i}.exe")), ..Recent::default() });
        }
        memory.add(Recent { program: place("p5.exe"), project: Some(place("é a.bgh")), symbols: Some(place("p5.pdb")), signatures: vec![place("a.sig"), place("b.sig")], place: Some(0x401000) });
        assert_eq!(memory.recent.len(), MOST);
        assert_eq!((memory.recent[0].place, &memory.recent[1].program), (Some(0x401000), &place("p11.exe")));
        assert_eq!(memory.recent.iter().filter(|r| r.program == place("p5.exe")).count(), 1);
        assert_eq!(Memory::read(&memory.write()), memory);
        assert!(memory.find(&place("p5.exe")).is_some() && memory.find(&place("p0.exe")).is_none());
    }

    #[test]
    fn a_damaged_file_is_no_problem() {
        for text in ["", "x", "BigGameHunter window 1\nsize\t1\t1\nplace\t10\nproject\t/a\nwhat\n\nprogram\n", "BigGameHunter window 1\nsize\t-5\tx"] {
            assert_eq!(Memory::read(text), Memory::default(), "{text}");
        }
    }
}
