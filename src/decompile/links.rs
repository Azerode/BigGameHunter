//! Links between lines of C and machine code.
//!
//! While the C is written, each line starts with the addresses that it comes
//! from, between two characters that never appear in the C. They follow the
//! line wherever it goes, until `take` removes them from the finished text.

use super::ir::*;
use crate::model::Program;
use std::collections::BTreeSet;

const START: char = '\u{1}';
const END: char = '\u{2}';

/// A line of a file, counted from 1, and the instructions behind it.
#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub line: usize,
    pub addresses: Vec<u64>,
}

/// Something that a function calls.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Called {
    /// The function that calls, and the address of the call.
    pub from: u64,
    pub site: u64,
    pub name: String,
    /// Address of a function of the program.
    pub to: Option<u64>,
}

/// The mark of a line, empty when nothing is known.
pub fn mark(from: &Origins) -> String {
    if from.addresses().is_empty() {
        return String::new();
    }
    let list: Vec<String> = from.addresses().iter().map(u64::to_string).collect();
    format!("{START}{}{END}", list.join(","))
}

/// The addresses of a marked line, and the line itself.
pub fn split(line: &str) -> (Vec<u64>, &str) {
    match line.strip_prefix(START).and_then(|l| l.split_once(END)) {
        Some((list, rest)) => (list.split(',').filter_map(|a| a.parse().ok()).collect(), rest),
        None => (Vec::new(), line),
    }
}

/// Removes the marks of a finished text.
pub fn take(text: &str) -> (String, Vec<Link>) {
    let mut out = String::with_capacity(text.len());
    let mut links = Vec::new();
    for (i, line) in text.split_inclusive('\n').enumerate() {
        let (addresses, rest) = split(line);
        out.push_str(rest);
        if !addresses.is_empty() {
            links.push(Link { line: i + 1, addresses });
        }
    }
    (out, links)
}

/// Writes a comment above the line that an instruction belongs to, or else
/// above the closest one before.
pub fn comment(code: &mut String, addr: u64, text: &str) {
    let mut best: Option<(u64, usize, String)> = None;
    let mut start = 0;
    for line in code.split_inclusive('\n') {
        let (addresses, rest) = split(line);
        let close = addresses.iter().copied().filter(|a| *a <= addr).max();
        if let Some(a) = close.filter(|a| best.as_ref().is_none_or(|b| *a > b.0)) {
            let mut pad: String = rest.chars().take_while(|c| *c == ' ').collect();
            // The brace closes what comes before.
            let place = if rest.trim_start().starts_with('}') {
                pad.push_str("    ");
                start + line.len()
            } else {
                start
            };
            best = Some((a, place, pad));
        }
        start += line.len();
    }
    let (place, pad) = best.map_or((0, "    ".to_string()), |b| (b.1, b.2));
    code.insert_str(place, &format!("{pad}// {text}\n"));
}

/// Calls of one function, and the data that it uses.
pub fn references(program: &Program, func: &Func, calls: &mut BTreeSet<Called>, uses: &mut BTreeSet<(u64, u64)>) {
    func.for_each_expr(&mut |e| {
        e.visit(&mut |e| match e {
            Expr::Addr(a) => {
                uses.insert((*a, func.addr));
            }
            Expr::Call(c) => {
                let (name, to) = match &c.callee {
                    Callee::Address(a) => match program.functions.get(a) {
                        Some(f) => (f.name.clone(), Some(*a)),
                        None => return,
                    },
                    // These stand for instructions, not for functions.
                    Callee::Import(name) if name.starts_with("bgh_") => return,
                    Callee::Import(name) => (name.clone(), None),
                    Callee::Pointer(_) => return,
                };
                calls.insert(Called { from: func.addr, site: c.site, name, to });
            }
            _ => {}
        })
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_disappear_from_the_text() {
        let line = |a: &[u64], text: &str| {
            let from = a.iter().fold(Origins::default(), |o, a| o.with(&Origins::at(*a)));
            format!("{}{text}\n", mark(&from))
        };
        let mut text = line(&[], "{") + &line(&[9, 3, 3], "    a();") + &line(&[12], "    } else {") + &line(&[20], "    b();");
        comment(&mut text, 5, "inside a");
        comment(&mut text, 13, "else");
        comment(&mut text, 1, "nowhere");
        let (text, links) = take(&text);
        assert_eq!(text, "    // nowhere\n{\n    // inside a\n    a();\n    } else {\n        // else\n    b();\n");
        let lines: Vec<(usize, Vec<u64>)> = links.into_iter().map(|l| (l.line, l.addresses)).collect();
        assert_eq!(lines, [(4, vec![3, 9]), (5, vec![12]), (7, vec![20])]);
    }
}
