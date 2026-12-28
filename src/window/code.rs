//! Colours of C and machine code.

use eframe::egui::{self, text::LayoutJob, Color32, FontId, TextFormat};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Plain,
    Keyword,
    Function,
    Text,
    Number,
    Comment,
}

const KEYWORDS: &[&str] = &[
    "auto", "bool", "break", "case", "char", "const", "continue", "default", "do", "double", "else", "enum", "extern", "float", "for", "goto",
    "if", "int", "long", "return", "short", "signed", "sizeof", "static", "struct", "switch", "typedef", "union", "unsigned", "void",
    "volatile", "while", "int8_t", "int16_t", "int32_t", "int64_t", "uint8_t", "uint16_t", "uint32_t", "uint64_t", "size_t", "NULL",
    // Of the other languages that are written as C.
    "catch", "delete", "new", "throw", "try",
];

/// Those of the source of .NET programs.
const KEYWORDS_OF_CLASSES: &[&str] = &[
    "abstract", "as", "async", "await", "base", "bool", "break", "byte", "case", "catch", "char", "checked", "class", "const", "continue",
    "decimal", "default", "delegate", "do", "double", "else", "enum", "event", "explicit", "extern", "false", "finally", "fixed", "float",
    "for", "foreach", "get", "goto", "if", "implicit", "in", "init", "int", "interface", "internal", "is", "lock", "long", "namespace", "new",
    "nint", "nuint", "null", "object", "operator", "out", "override", "params", "private", "protected", "public", "readonly", "record", "ref",
    "return", "sbyte", "sealed", "set", "short", "sizeof", "stackalloc", "static", "string", "struct", "switch", "this", "throw", "true",
    "try", "typeof", "uint", "ulong", "unchecked", "unsafe", "ushort", "using", "virtual", "void", "volatile", "when", "where", "while",
    "with", "yield",
];

fn in_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Cuts a line of C into parts of one kind. The parts put together give the line.
pub fn parts<'a>(line: &'a str, is_function: &dyn Fn(&str) -> bool) -> Vec<(Kind, &'a str)> {
    parts_of(line, false, is_function)
}

/// The same, for a line of C or of a .NET program.
pub fn parts_of<'a>(line: &'a str, managed: bool, is_function: &dyn Fn(&str) -> bool) -> Vec<(Kind, &'a str)> {
    let keywords = if managed { KEYWORDS_OF_CLASSES } else { KEYWORDS };
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(c) = rest.chars().next() {
        let (kind, length) = match c {
            '#' if out.iter().all(|p: &(Kind, &str)| p.1.trim().is_empty()) => (Kind::Keyword, rest.len()),
            '/' if rest.starts_with("//") => (Kind::Comment, rest.len()),
            '/' if rest.starts_with("/*") => (Kind::Comment, rest.find("*/").map_or(rest.len(), |i| i + 2)),
            '"' | '\'' => (Kind::Text, quoted(rest, c)),
            c if in_word(c) => {
                let length = rest.find(|c| !in_word(c)).unwrap_or(rest.len());
                let word = &rest[..length];
                let kind = match word {
                    _ if c.is_ascii_digit() => Kind::Number,
                    _ if keywords.contains(&word) => Kind::Keyword,
                    _ if is_function(word) => Kind::Function,
                    _ => Kind::Plain,
                };
                (kind, length)
            }
            _ => (Kind::Plain, rest.find(|c| in_word(c) || matches!(c, '"' | '\'' | '/')).filter(|i| *i > 0).unwrap_or(c.len_utf8())),
        };
        let (part, next) = rest.split_at(length);
        out.push((kind, part));
        rest = next;
    }
    out
}

/// Length of a quoted text, up to the end of the line when it is not closed.
fn quoted(text: &str, quote: char) -> usize {
    let mut escaped = false;
    for (i, c) in text.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            c if c == quote => return i + c.len_utf8(),
            _ => {}
        }
    }
    text.len()
}

/// Cuts an instruction: its name, numbers, and the function it leads to.
pub fn insn_parts(text: &str) -> Vec<(Kind, &str)> {
    let (code, note) = text.find("  ; ").map_or((text, ""), |i| text.split_at(i));
    let (name, rest) = code.split_at(code.find(' ').unwrap_or(code.len()));
    let mut out = vec![(Kind::Keyword, name)];
    out.extend(parts(rest, &|_| false).into_iter().filter(|p| !p.1.is_empty()));
    if let Some(function) = note.strip_prefix("  ; ") {
        out.extend([(Kind::Comment, "  ; "), (Kind::Function, function)]);
    }
    out
}

pub fn colour(kind: Kind, dark: bool, plain: Color32) -> Color32 {
    let (on_dark, on_light) = match kind {
        Kind::Plain => return plain,
        Kind::Keyword => (0x7aa2f7, 0x1f4fbf),
        Kind::Function => (0xe0af68, 0x8a5300),
        Kind::Text => (0x9ece6a, 0x2f6f1f),
        Kind::Number => (0xd19a9a, 0xa02a2a),
        Kind::Comment => (0x8089a8, 0x626a80),
    };
    let c: u32 = if dark { on_dark } else { on_light };
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

pub fn job(parts: &[(Kind, &str)], font: &FontId, visuals: &egui::Visuals, marked: Option<&str>) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    for (kind, text) in parts {
        let color = colour(*kind, visuals.dark_mode, visuals.text_color());
        let same = marked == Some(text) && matches!(kind, Kind::Plain | Kind::Function);
        let background = if same { visuals.warn_fg_color.gamma_multiply(0.25) } else { Color32::TRANSPARENT };
        job.append(text, 0.0, TextFormat { font_id: font.clone(), color, background, ..TextFormat::default() });
    }
    job
}

/// The word at a character of a line.
pub fn word_at(parts: &[(Kind, &str)], at: usize) -> Option<String> {
    let mut start = 0;
    for (kind, text) in parts {
        let end = start + text.chars().count();
        if (start..end).contains(&at) {
            return (*kind == Kind::Function).then(|| text.to_string());
        }
        start = end;
    }
    None
}

/// A word of the C under the pointer.
#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    pub text: String,
    /// The member of a structure, or the name of one: `a.b`, `p->b`, `struct b`.
    pub member: bool,
}

/// The name at a character of a line, if there is one.
pub fn name_at(parts: &[(Kind, &str)], at: usize) -> Option<Word> {
    let mut start = 0;
    for (i, (kind, text)) in parts.iter().enumerate() {
        let end = start + text.chars().count();
        if (start..end).contains(&at) {
            let name = matches!(kind, Kind::Plain | Kind::Function) && text.chars().next().is_some_and(in_word);
            return name.then(|| Word { text: text.to_string(), member: is_member(&parts[..i]) });
        }
        start = end;
    }
    None
}

fn is_member(before: &[(Kind, &str)]) -> bool {
    match before {
        [.., (Kind::Plain, last)] if last.ends_with('.') || last.ends_with("->") => true,
        [.., (_, "struct" | "union"), (_, " ")] => true,
        _ => false,
    }
}

/// Gives another name to what has this one in a line. Members of structures,
/// strings and comments stay.
pub fn renamed(line: &str, old: &str, new: &str) -> String {
    let parts = parts(line, &|_| false);
    let same = |i: usize| parts[i] == (Kind::Plain, old) && !is_member(&parts[..i]);
    (0..parts.len()).map(|i| if same(i) { new } else { parts[i].1 }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_cut_by_kind() {
        let line = r#"    v1 = read("a\"b // c", 0x10) / 'x'; // done"#;
        let parts = parts(line, &|w| w == "read");
        assert_eq!(parts.iter().map(|p| p.1).collect::<String>(), line);
        let of = |k| parts.iter().filter(|p| p.0 == k).map(|p| p.1).collect::<Vec<_>>();
        assert_eq!(of(Kind::Text), [r#""a\"b // c""#, "'x'"]);
        assert_eq!((of(Kind::Number), of(Kind::Comment), of(Kind::Function)), (vec!["0x10"], vec!["// done"], vec!["read"]));
        assert_eq!(word_at(&parts, 10).as_deref(), Some("read"));
        assert_eq!(word_at(&parts, 5), None);
        for odd in ["", "\"open", "/", "a/b", "é = '\\", "/* a */ int"] {
            assert_eq!(super::parts(odd, &|_| false).iter().map(|p| p.1).collect::<String>(), odd);
        }
        let p = super::parts("a.b = p->b + b(\"b\");", &|_| false);
        assert_eq!(name_at(&p, 2), Some(Word { text: "b".into(), member: true }));
        assert_eq!(name_at(&p, 13), Some(Word { text: "b".into(), member: false }));
        assert_eq!((name_at(&p, 4), name_at(&p, 16)), (None, None));
        assert_eq!(renamed("a.b = p->b + b(\"b\"); // b", "b", "total"), "a.b = p->b + total(\"b\"); // b");
        assert_eq!(renamed("struct b *b;", "b", "c"), "struct b *c;");
        let insn = insn_parts("call 0x1080  ; malloc");
        assert_eq!(insn.last(), Some(&(Kind::Function, "malloc")));
    }
}
