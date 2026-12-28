//! What the window to choose files says about the disk: the usual places, and
//! the date, the type and the size of a file.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// A place on the left of the list.
pub struct Place {
    pub name: String,
    pub path: PathBuf,
    pub drive: bool,
}

/// A file or a folder in the list.
#[derive(Debug, Clone)]
pub struct Entry {
    pub name: String,
    pub folder: bool,
    pub hidden: bool,
    pub size: u64,
    /// Seconds since 1970.
    pub changed: Option<i64>,
}

impl Entry {
    pub fn read(e: &std::fs::DirEntry) -> Entry {
        let name = e.file_name().to_string_lossy().into_owned();
        // Follows links, so that a link to a folder can be entered.
        let about = std::fs::metadata(e.path()).ok();
        let seconds = |t: SystemTime| t.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs() as i64);
        Entry {
            folder: about.as_ref().is_some_and(|a| a.is_dir()),
            hidden: hidden(e, &name),
            size: about.as_ref().map_or(0, |a| a.len()),
            changed: about.and_then(|a| a.modified().ok()).and_then(seconds),
            name,
        }
    }

    pub fn kind(&self) -> String {
        if self.folder {
            return "Folder".into();
        }
        let extension = Path::new(&self.name).extension().map(|e| e.to_string_lossy().to_uppercase());
        match extension.as_deref() {
            None => "File".into(),
            Some("EXE") => "Application".into(),
            Some("DLL" | "OCX") => "Windows library".into(),
            Some("SO") => "Linux library".into(),
            Some("BGH") => "Project".into(),
            Some(_) if self.name.contains(".so.") => "Linux library".into(),
            Some(e) => format!("{e} file"),
        }
    }

    /// Whether it can be a program, by its name. Those of Linux have no
    /// extension.
    pub fn program(&self) -> bool {
        let extension = Path::new(&self.name).extension().map(|e| e.to_string_lossy().to_lowercase());
        extension.is_none_or(|e| ["exe", "dll", "ocx", "sys", "scr", "cpl", "so", "elf", "bin", "out"].contains(&e.as_str())) || self.name.contains(".so.")
    }

    /// In kilobytes, as Windows does.
    pub fn size(&self) -> String {
        if self.folder {
            return String::new();
        }
        let digits = self.size.div_ceil(1024).to_string();
        let mut out = String::new();
        for (i, d) in digits.chars().enumerate() {
            if i > 0 && (digits.len() - i).is_multiple_of(3) {
                out.push(',');
            }
            out.push(d);
        }
        out + " KB"
    }

    pub fn date(&self) -> String {
        self.changed.and_then(local).map_or(String::new(), |t| format!("{:04}-{:02}-{:02} {:02}:{:02}", t.year as i64 + 1900, t.month + 1, t.day, t.hour, t.minute))
    }
}

#[cfg(windows)]
fn hidden(e: &std::fs::DirEntry, _: &str) -> bool {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN: u32 = 2;
    e.metadata().is_ok_and(|m| m.file_attributes() & HIDDEN != 0)
}

#[cfg(not(windows))]
fn hidden(_: &std::fs::DirEntry, name: &str) -> bool {
    name.starts_with('.')
}

/// The start of `struct tm`, with room for what some systems add.
#[repr(C)]
#[derive(Default)]
struct Time {
    second: i32,
    minute: i32,
    hour: i32,
    day: i32,
    month: i32,
    year: i32,
    others: [i64; 8],
}

/// The date and the time where the user is.
fn local(seconds: i64) -> Option<Time> {
    let mut time = Time::default();
    #[cfg(windows)]
    extern "C" {
        fn _localtime64_s(time: *mut Time, seconds: *const i64) -> i32;
    }
    #[cfg(not(windows))]
    extern "C" {
        fn localtime_r(seconds: *const i64, time: *mut Time) -> *mut Time;
    }
    // SAFETY: both point to live values, and `Time` is larger than the
    // structure that the C library fills.
    #[cfg(windows)]
    let known = unsafe { _localtime64_s(&mut time, &seconds) == 0 };
    #[cfg(not(windows))]
    let known = unsafe { !localtime_r(&seconds, &mut time).is_null() };
    known.then_some(time)
}

pub fn home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

/// The usual folders of the user, then the disks.
pub fn places() -> Vec<Place> {
    let mut out = Vec::new();
    if let Some(home) = home() {
        let named = std::fs::read_to_string(home.join(".config/user-dirs.dirs")).unwrap_or_default();
        out.push(Place { name: "Home".into(), path: home.clone(), drive: false });
        for name in ["Desktop", "Documents", "Downloads"] {
            let path = listed(&named, name, &home).or_else(|| moved(name)).unwrap_or_else(|| home.join(name));
            if path.is_dir() && path != home {
                out.push(Place { name: name.into(), path, drive: false });
            }
        }
    }
    if cfg!(windows) {
        for letter in 'A'..='Z' {
            let path = PathBuf::from(format!("{letter}:\\"));
            // Asking for a disk that is not there can take a while.
            if letter == 'C' || path.exists() {
                out.push(Place { name: format!("Disk {letter}:"), path, drive: true });
            }
        }
    } else {
        out.push(Place { name: "Computer".into(), path: "/".into(), drive: true });
    }
    out
}

/// Where a Linux desktop says that a folder is: its name depends on the
/// language.
fn listed(text: &str, name: &str, home: &Path) -> Option<PathBuf> {
    let key = format!("XDG_{}_DIR=", if name == "Downloads" { "DOWNLOAD".into() } else { name.to_uppercase() });
    let value = text.lines().find_map(|l| l.trim().strip_prefix(&key))?.trim().trim_matches('"');
    match value.strip_prefix("$HOME") {
        Some(inside) => Some(home.join(inside.trim_start_matches('/'))),
        None => Some(PathBuf::from(value)).filter(|p| p.is_absolute()),
    }
}

/// OneDrive can move the folders of the user into its own.
fn moved(name: &str) -> Option<PathBuf> {
    std::env::var_os("OneDrive").filter(|_| cfg!(windows)).map(|d| Path::new(&d).join(name)).filter(|p| p.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, size: u64) -> Entry {
        Entry { name: name.into(), folder: false, hidden: false, size, changed: Some(1_800_000_000) }
    }

    #[test]
    fn files_are_described() {
        assert_eq!([0, 1, 1025, 28_000_000].map(|s| entry("a", s).size()), ["0 KB", "1 KB", "2 KB", "27,344 KB"]);
        let names = ["a.exe", "B.DLL", "libc.so.6", "x.bgh", "ls", "a.txt"];
        assert_eq!(names.map(|n| entry(n, 0).kind()), ["Application", "Windows library", "Linux library", "Project", "File", "TXT file"]);
        assert_eq!(names.map(|n| entry(n, 0).program()), [true, true, true, false, true, false]);
        // The hour depends on the place.
        assert!(entry("a", 0).date().starts_with("2027-01-1"), "{}", entry("a", 0).date());
    }

    #[test]
    fn folders_of_the_desktop_have_their_own_name() {
        let text = "# comment\nXDG_DESKTOP_DIR=\"$HOME/Bureau\"\nXDG_DOWNLOAD_DIR=\"/data/new\"\nXDG_DOCUMENTS_DIR=\"$HOME/\"\n";
        let found = ["Desktop", "Downloads", "Documents", "Music"].map(|n| listed(text, n, Path::new("/home/a")));
        assert_eq!(found, [Some("/home/a/Bureau".into()), Some("/data/new".into()), Some("/home/a/".into()), None]);
    }
}
