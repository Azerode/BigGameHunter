//! What a program leaves or looks for outside: sites, machines, registry keys,
//! files, commands. Each with the functions that use it.

use super::subject::Subject;
use super::{fits, variants};
use std::collections::{BTreeMap, BTreeSet};

/// Kinds, in the order in which they are shown, with their titles.
pub const KINDS: &[(&str, &str)] = &[
    ("address", "Web addresses"),
    ("host", "Machines and domains"),
    ("ip", "IP addresses and ports"),
    ("mail", "Mail addresses"),
    ("wallet", "Bitcoin addresses"),
    ("agent", "Names given to web servers"),
    ("command", "Commands"),
    ("registry", "Registry keys"),
    ("file", "Files"),
    ("pipe", "Pipes"),
    ("lock", "Locks between copies of the program"),
];

/// Ends of names of machines. Those that are also common ends of files, such
/// as `.so` or `.pl`, are left out.
const DOMAINS: &[&str] = &[
    "com", "net", "org", "info", "biz", "io", "ru", "cn", "su", "ir", "kp", "onion", "top", "xyz", "club", "online", "site", "fr", "de", "uk",
    "us", "eu", "nl", "it", "es", "br", "jp", "kr", "in", "tk", "ga", "cf", "gq", "ml", "cc", "me", "tv", "dev", "app", "cloud", "edu", "gov",
    "mil", "int", "ca", "au", "ch", "se", "no", "ua", "ro", "be", "test", "example",
];
const PROGRAMS: &[&str] = &[".exe", ".dll", ".sys", ".bat", ".cmd", ".vbs", ".ps1", ".scr", ".lnk", ".pif", ".hta"];
const FOLDERS: &[&str] = &["etc", "usr", "var", "tmp", "home", "proc", "dev", "root", "opt", "bin", "sbin", "lib", "sys", "run", "boot", "mnt"];
const KEYS: &[&str] = &["hkey_", "hklm\\", "hkcu\\", "software\\", "system\\currentcontrolset", "system\\controlset", "\\registry\\", "hardware\\"];
const COMMANDS: &[&str] = &[
    "cmd /", "cmd.exe /", "powershell", "/bin/sh", "/bin/bash", "bash -c", "sh -c", "schtasks", "reg add", "reg delete", "vssadmin", "wmic ", "netsh ",
    "rundll32", "regsvr32", "net stop", "net user", "sc stop", "sc create", "taskkill", "curl -", "curl http", "wget -", "wget http", "chmod ", "crontab ", "systemctl ", "bcdedit",
    "certutil", "bitsadmin", "iptables ", "nc -", "attrib ", "icacls ", "mshta", "whoami",
];

/// Numbers of kinds of data in certificates, which look like IP addresses.
const NOT_IPS: &[&str] = &["1.2.840.", "1.3.6.", "1.3.14.", "1.3.101.", "1.3.132.", "2.5.4.", "2.5.29.", "2.16.840."];

/// Calls that say what a text or a number is: the function, the argument and
/// the kind.
const GIVEN: &[(&str, usize, &str)] = &[
    ("gethostbyname", 0, "host"),
    ("getaddrinfo", 0, "host"),
    ("GetAddrInfo", 0, "host"),
    ("InternetConnect", 1, "host"),
    ("WinHttpConnect", 1, "host"),
    ("DnsQuery*", 0, "host"),
    ("inet_addr", 0, "ip"),
    ("inet_pton", 1, "ip"),
    ("InternetOpen", 0, "agent"),
    ("WinHttpOpen", 0, "agent"),
    ("CreateMutex", 2, "lock"),
    ("CreateMutexEx", 1, "lock"),
    ("OpenMutex", 2, "lock"),
    ("CreateEvent", 3, "lock"),
    ("sem_open", 0, "lock"),
    ("shm_open", 0, "lock"),
    ("CreateNamedPipe", 0, "pipe"),
    ("mkfifo", 0, "pipe"),
    ("WinExec", 0, "command"),
    ("system", 0, "command"),
    ("popen", 0, "command"),
    ("System.Net.Dns.GetHost*", 0, "host"),
    ("System.Net.Dns.Resolve", 0, "host"),
    ("System.Net.Sockets.TcpClient..ctor", 0, "host"),
    ("System.Net.Sockets.TcpClient.Connect*", 0, "host"),
    ("System.Net.Sockets.UdpClient.Connect", 0, "host"),
    ("System.Net.Sockets.Socket.Connect*", 0, "host"),
    ("System.Net.NetworkInformation.Ping.Send*", 0, "host"),
    ("System.Net.Mail.SmtpClient..ctor", 0, "host"),
    ("System.Net.IPAddress.Parse", 0, "ip"),
    ("System.Net.HttpWebRequest.set_UserAgent", 0, "agent"),
    ("System.Threading.Mutex..ctor", 1, "lock"),
    ("System.Threading.Mutex.OpenExisting", 0, "lock"),
    ("System.Threading.EventWaitHandle..ctor", 2, "lock"),
    ("System.IO.Pipes.NamedPipeServerStream..ctor", 0, "pipe"),
    ("System.IO.Pipes.NamedPipeClientStream..ctor", 0, "pipe"),
    ("System.IO.Pipes.NamedPipeClientStream..ctor", 1, "pipe"),
    ("Microsoft.Win32.RegistryKey.OpenSubKey", 0, "registry"),
    ("Microsoft.Win32.RegistryKey.CreateSubKey", 0, "registry"),
    ("System.Diagnostics.Process.Start", 0, "command"),
    ("System.Diagnostics.Process.Start", 1, "command"),
    ("System.Diagnostics.ProcessStartInfo..ctor", 0, "command"),
    ("System.Diagnostics.ProcessStartInfo..ctor", 1, "command"),
    ("System.Diagnostics.ProcessStartInfo.set_FileName", 0, "command"),
    ("System.Diagnostics.ProcessStartInfo.set_Arguments", 0, "command"),
];
const PORTS: &[(&str, usize)] = &[
    ("InternetConnect", 2),
    ("WinHttpConnect", 2),
    ("htons", 0),
    ("System.Net.Sockets.TcpClient..ctor", 1),
    ("System.Net.Sockets.TcpClient.Connect*", 1),
    ("System.Net.Sockets.Socket.Connect*", 1),
    ("System.Net.Sockets.TcpListener..ctor", 1),
    ("System.Net.IPEndPoint..ctor", 1),
];

#[derive(Debug, Clone, PartialEq)]
pub struct Trace {
    /// One of `KINDS`.
    pub kind: &'static str,
    pub value: String,
    /// Functions that use it, and where. Empty for a text that nothing seems
    /// to use.
    pub places: BTreeSet<(u64, u64)>,
    /// The file does not show it.
    pub made: bool,
}

/// A function and an instruction of it.
type Places = BTreeSet<(u64, u64)>;

/// An IP address, with a port or without.
fn is_ip(text: &str) -> bool {
    let (host, port) = text.split_once(':').map_or((text, None), |(h, p)| (h, Some(p)));
    let parts: Vec<&str> = host.split('.').collect();
    let small = |p: &&str| (1..=3).contains(&p.len()) && p.parse::<u8>().is_ok() && (p.len() == 1 || !p.starts_with('0'));
    parts.len() == 4 && !NOT_IPS.iter().any(|n| host.starts_with(n)) && parts.iter().all(small) && port.is_none_or(|p| p.parse::<u16>().is_ok())
}

fn is_host(text: &str) -> bool {
    let host = text.split_once(':').filter(|(_, p)| p.parse::<u16>().is_ok()).map_or(text, |(h, _)| h);
    let parts: Vec<&str> = host.split('.').collect();
    let good = |p: &&str| !p.is_empty() && !p.starts_with('-') && p.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    parts.len() >= 2 && parts.iter().all(good) && DOMAINS.contains(&parts[parts.len() - 1]) && parts[parts.len() - 2].len() > 1
}

fn is_mail(text: &str) -> bool {
    let good = |c: char| c.is_ascii_alphanumeric() || "._+-".contains(c);
    text.split_once('@').is_some_and(|(who, at)| !who.is_empty() && who.chars().all(good) && is_host(&at.to_lowercase()))
}

fn is_wallet(text: &str) -> bool {
    let old = |c: char| c.is_ascii_alphanumeric() && !"0OIl".contains(c);
    let mixed = |t: &str| t.chars().filter(char::is_ascii_digit).count() >= 3 && t.chars().any(|c| c.is_ascii_uppercase()) && t.chars().any(|c| c.is_ascii_lowercase());
    match text.strip_prefix("bc1") {
        Some(rest) => [42, 62].contains(&text.len()) && rest.chars().all(|c| "qpzry9x8gf2tvdw0s3jn54khce6mua7l".contains(c)),
        None => (26..=35).contains(&text.len()) && text.starts_with(['1', '3']) && text.chars().all(old) && mixed(text),
    }
}

/// What a text shows, with the part that matters.
fn read(text: &str) -> Vec<(&'static str, String)> {
    let mut out: Vec<(&str, String)> = Vec::new();
    let text = text.trim();
    let lower = text.to_lowercase();
    if text.contains('\n') && text.len() > 300 {
        // Help and other long texts only give their addresses.
    } else if KEYS.iter().any(|k| lower.starts_with(k)) {
        return vec![("registry", text.into())];
    } else if lower.starts_with("\\\\.\\pipe\\") {
        return vec![("pipe", text.into())];
    } else if lower.starts_with("mozilla/") {
        return vec![("agent", text.into())];
    } else if COMMANDS.iter().any(|c| lower.starts_with(c) || ["& ", "| ", "; ", "%comspec% "].iter().any(|b| lower.contains(&format!("{b}{c}")))) && !text.ends_with(['.', ':']) {
        out.push(("command", text.into()));
    } else if !text.contains("://") && !text.contains(char::is_whitespace) || lower.starts_with("c:\\") {
        let drive = text.len() > 3 && text.as_bytes()[0].is_ascii_alphabetic() && text[1..].starts_with(":\\");
        let variable = text.strip_prefix('%').and_then(|t| t.split_once("%\\")).is_some_and(|t| t.0.len() > 2);
        let folder = text.strip_prefix('/').and_then(|t| t.split_once('/')).is_some_and(|t| FOLDERS.contains(&t.0) && !t.1.is_empty());
        let program = PROGRAMS.iter().any(|p| lower.ends_with(p) && lower.len() > p.len());
        if drive || variable || folder || program || text.starts_with("~/") {
            return vec![("file", text.into())];
        }
    }
    for word in text.split(|c: char| c.is_whitespace() || "\"'<>()[]{}|,;`".contains(c)) {
        let start = word.find("://").map(|i| word[..i].rfind(|c: char| !c.is_ascii_alphanumeric()).map_or(0, |j| j + 1));
        let word = word.trim_end_matches(['.', ':', '!', '?', '/']);
        match start {
            // Only a scheme is not an address.
            Some(at) => out.extend(word.get(at..).filter(|w| w.split_once("://").is_some_and(|(s, rest)| s.len() > 1 && rest.len() > 2)).map(|w| ("address", w.into()))),
            None if is_ip(word) => out.push(("ip", word.into())),
            None if is_mail(word) => out.push(("mail", word.into())),
            None if is_host(word) => out.push(("host", word.into())),
            None if is_wallet(word) => out.push(("wallet", word.into())),
            None => {}
        }
    }
    out
}

/// Finds the traces of a program that has been decompiled whole.
pub fn traces(subject: &Subject) -> Vec<Trace> {
    let own = &subject.own;
    let mut found: BTreeMap<(usize, String), (Places, bool)> = BTreeMap::new();
    let mut add = |kind: &str, value: String, places: Places, made: bool| {
        let Some(kind) = KINDS.iter().position(|k| k.0 == kind) else { return };
        let entry = found.entry((kind, value)).or_insert((BTreeSet::new(), made));
        entry.0.extend(places);
        entry.1 &= made;
    };
    for t in &subject.texts {
        let (text, users) = (&t.text, &t.places);
        let places: Places = users.iter().filter(|u| own.contains(&u.0)).copied().collect();
        // The list of libraries is not a trace.
        if places.is_empty() && subject.needed.iter().any(|l| l.eq_ignore_ascii_case(text)) {
            continue;
        }
        // What only a library uses says nothing about the program.
        if users.is_empty() || !places.is_empty() {
            for (kind, value) in read(text) {
                add(kind, value, places.clone(), false);
            }
        }
    }
    for h in subject.own_hidden() {
        for (kind, value) in read(&h.text) {
            add(kind, value, BTreeSet::from([(h.function, h.at)]), true);
        }
    }
    for c in subject.contacts.iter().filter(|c| own.contains(&c.function)) {
        add("ip", c.address.clone(), BTreeSet::from([(c.function, c.at)]), false);
    }
    for c in subject.outside() {
        let names = variants(&c.name);
        let place = BTreeSet::from([(c.from, c.site)]);
        let value = |i: usize| c.arguments.get(i).copied().flatten();
        for (_, i, kind) in GIVEN.iter().filter(|g| names.iter().any(|n| fits(g.0, n))) {
            let text = value(*i).and_then(|a| Some(&subject.texts[subject.texts.binary_search_by_key(&a, |t| t.start).ok()?].text));
            // Programs also start the browser with an address.
            if let Some(text) = text.filter(|t| !t.contains("://")) {
                let kind = if *kind == "host" && is_ip(text) { "ip" } else { kind };
                add(kind, text.clone(), place.clone(), false);
            }
        }
        for (_, i) in PORTS.iter().filter(|p| names.iter().any(|n| fits(p.0, n))) {
            if let Some(port) = value(*i).filter(|p| *p & 0xffff != 0) {
                add("ip", format!("port {}", port & 0xffff), place.clone(), false);
            }
        }
    }
    found.into_iter().map(|((kind, value), (places, made))| Trace { kind: KINDS[kind].0, value, places, made }).collect()
}

#[cfg(test)]
mod tests {
    use super::read;

    #[test]
    fn texts_are_read_for_what_they_are() {
        for (text, kind, value) in [
            ("http://example.org/a?b=1", "address", "http://example.org/a?b=1"),
            ("See <https://example.org/help>.", "address", "https://example.org/help"),
            ("connect 192.0.2.7:4444", "ip", "192.0.2.7:4444"),
            ("mail.example.com", "host", "mail.example.com"),
            ("abcdefghij234567.onion:80", "host", "abcdefghij234567.onion:80"),
            ("write to someone@example.com now", "mail", "someone@example.com"),
            ("1BoatSLRHtKNngkdXEeobR76b53LETtpyT", "wallet", "1BoatSLRHtKNngkdXEeobR76b53LETtpyT"),
            ("Software\\Microsoft\\Windows\\CurrentVersion\\Run", "registry", "Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            ("%TEMP%\\a.tmp", "file", "%TEMP%\\a.tmp"),
            ("/etc/passwd", "file", "/etc/passwd"),
            ("svchost.exe", "file", "svchost.exe"),
            ("cmd.exe /c whoami", "command", "cmd.exe /c whoami"),
            ("\\\\.\\pipe\\talk", "pipe", "\\\\.\\pipe\\talk"),
        ] {
            assert_eq!(read(text), [(kind, value.to_string())], "{text}");
        }
        for text in ["version 1.2.3", "1.2.3.400", "2.5.29.15", "http://", "%s://%s", "libc.so.6", "a/b", "main.c", "Hello, world.", "%d%\\n", "e.g", "/", "3.14.15.926", "50% done", "curl 8.5.0 (linux)", "error in curl library"] {
            assert_eq!(read(text), [], "{text}");
        }
    }
}
