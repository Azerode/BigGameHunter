//! Cuts the source of a .NET program between its types, and large types between
//! their members. Each piece repeats the first lines of what it is inside.

use bgh::decompile::Output;
use std::ops::Range;

/// Names of types given for a part.
const MOST_TITLES: usize = 6;

/// Some lines that belong together.
struct Piece {
    /// First lines of the types around it, up to the brace.
    around: Vec<Range<usize>>,
    lines: Range<usize>,
}

pub struct Cut {
    pub titles: Vec<String>,
    /// Addresses of its methods.
    pub functions: Vec<u64>,
    pub code: String,
}

struct Source<'a> {
    lines: Vec<&'a str>,
    limit: usize,
}

impl Source<'_> {
    fn size(&self, lines: &Range<usize>) -> usize {
        self.lines[lines.clone()].iter().map(|l| l.len() + 1).sum()
    }

    /// Cuts a type or a member that starts with this many spaces.
    fn cut(&self, lines: Range<usize>, margin: usize) -> Vec<Piece> {
        let whole = |lines| vec![Piece { around: Vec::new(), lines }];
        if self.size(&lines) <= self.limit {
            return whole(lines);
        }
        let pad = " ".repeat(margin);
        let is_brace = |i: &usize, brace: &str| self.lines[*i].strip_prefix(&pad) == Some(brace);
        let open = lines.clone().find(|i| is_brace(i, "{"));
        let close = lines.clone().rev().find(|i| is_brace(i, "}"));
        let (Some(open), Some(close)) = (open, close.filter(|c| Some(*c) > open)) else { return whole(lines) };
        // Members have an empty line between them. Nothing else does.
        let mut starts = vec![open + 1];
        starts.extend((open + 2..close).filter(|i| self.lines[i - 1].is_empty()));
        if starts.len() < 2 {
            return whole(lines);
        }
        let ends = starts.iter().skip(1).copied().chain([close]);
        let members = starts.iter().copied().zip(ends).map(|(a, b)| a..b);
        let mut out: Vec<Piece> = Vec::new();
        for member in join(members, |i| self.lines[i].starts_with(&pad) && !self.lines[i][margin..].starts_with("        ")) {
            for mut piece in self.cut(member, margin + 4) {
                piece.around.insert(0, lines.start..open + 1);
                match out.last_mut() {
                    Some(last) if last.around == piece.around && last.lines.end == piece.lines.start && self.size(&(last.lines.start..piece.lines.end)) <= self.limit => last.lines.end = piece.lines.end,
                    _ => out.push(piece),
                }
            }
        }
        out
    }

    fn text(&self, piece: &Piece) -> String {
        let mut out = String::new();
        let mut add = |lines: &[&str]| lines.iter().for_each(|l| out.extend([l, "\n"]));
        for a in &piece.around {
            add(&self.lines[a.clone()]);
        }
        let mut lines = &self.lines[piece.lines.clone()];
        while let [rest @ .., ""] = lines {
            lines = rest;
        }
        add(lines);
        for a in piece.around.iter().rev() {
            // The line before has the brace that opens.
            let brace = self.lines[a.end - 1].replace('{', "}");
            add(&[&brace]);
        }
        out
    }
}

/// Members, where those that only have lines further inside join the one before:
/// they are inside another type.
fn join(members: impl Iterator<Item = Range<usize>>, starts: impl Fn(usize) -> bool) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    for m in members {
        match out.last_mut() {
            Some(last) if !starts(m.start) => last.end = m.end,
            _ => out.push(m),
        }
    }
    out
}

/// Cuts a source in parts of `limit` characters at most, when methods allow it.
pub fn parts(output: &Output, limit: usize) -> Vec<Cut> {
    let Some(file) = output.files.first() else { return Vec::new() };
    let source = Source { lines: file.text.lines().collect(), limit: limit * 3 / 4 };
    let start = output.types.first().map_or(0, |t| t.first);
    // What is before the first type is the same for all the parts.
    let uses: String = source.lines[..start.min(source.lines.len())].iter().filter(|l| l.starts_with("using ")).flat_map(|l| [l, "\n"]).collect();
    let mut methods: Vec<(usize, u64)> = output.places.iter().map(|(at, (first, _))| (*first, *at)).collect();
    methods.sort_unstable();
    let mut out: Vec<Cut> = Vec::new();
    let mut space: Option<&str> = None;
    for t in &output.types {
        let margin = if t.space.is_empty() { 0 } else { 4 };
        for piece in source.cut(t.first..t.first + t.count, margin) {
            let text = source.text(&piece);
            if out.last().is_none_or(|p| p.code.len() + text.len() > limit) {
                if let (Some(last), Some(s)) = (out.last_mut(), space.take()) {
                    close(&mut last.code, s);
                }
                out.push(Cut { titles: Vec::new(), functions: Vec::new(), code: uses.clone() });
            }
            let part = out.last_mut().expect("there is one since the lines above");
            if space != Some(&t.space) {
                if let Some(s) = space.replace(&t.space) {
                    close(&mut part.code, s);
                }
                if !t.space.is_empty() {
                    part.code.push_str(&format!("\nnamespace {}\n{{\n", t.space));
                }
            }
            if !part.code.ends_with("{\n") {
                part.code.push('\n');
            }
            part.code.push_str(&text);
            if part.titles.last() != Some(&t.name) {
                part.titles.push(t.name.clone());
            }
            let first = methods.partition_point(|m| m.0 < piece.lines.start);
            part.functions.extend(methods[first..].iter().take_while(|m| m.0 < piece.lines.end).map(|m| m.1));
        }
    }
    if let (Some(last), Some(s)) = (out.last_mut(), space) {
        close(&mut last.code, s);
    }
    for part in &mut out {
        let more = part.titles.len().saturating_sub(MOST_TITLES);
        part.titles.truncate(MOST_TITLES);
        part.titles.extend((more > 0).then(|| format!("{more} other types")));
    }
    out
}

fn close(code: &mut String, space: &str) {
    if !space.is_empty() {
        code.push_str("}\n");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bgh::decompile::{SourceFile, TypePlace};

    #[test]
    fn large_types_are_cut_between_members() {
        let method = |n: usize| format!("        void M{n}()\n        {{\n            {};\n        }}\n", "x".repeat(60));
        let inner = format!("        class In\n        {{\n{}        }}\n", method(8).lines().map(|l| format!("    {l}\n")).collect::<String>());
        let text = format!("using System;\n\nnamespace A\n{{\n    class Big\n    {{\n{}\n{}\n{inner}    }}\n\n    class Small\n    {{\n    }}\n}}\n", method(1), method(2));
        let line = |t: &str| text.lines().position(|l| l.contains(t)).unwrap();
        let types = vec![
            TypePlace { name: "A.Big".into(), space: "A".into(), first: line("class Big"), count: line("class Small") - 1 - line("class Big") },
            TypePlace { name: "A.Small".into(), space: "A".into(), first: line("class Small"), count: 3 },
        ];
        let places = [("M1", 1), ("M2", 2), ("M8", 8)].map(|(m, at)| (at, (line(m), 4))).into_iter().collect();
        let output = Output { files: vec![SourceFile { name: "p".into(), text: text.clone(), links: Vec::new() }], types, places, ..Output::default() };
        let all = parts(&output, 250);
        assert_eq!(all.iter().flat_map(|p| p.functions.clone()).collect::<Vec<_>>(), [1, 2, 8]);
        for p in &all {
            assert!(p.code.starts_with("using System;\n\nnamespace A\n{\n    class "), "{}", p.code);
            assert_eq!(p.code.matches('{').count(), p.code.matches('}').count(), "{}", p.code);
        }
        assert!(all.len() > 2, "{}", all.len());
        // Nothing to cut.
        let [one] = &parts(&output, 10_000)[..] else { panic!("one part is enough") };
        assert_eq!(one.code, text);
    }
}
