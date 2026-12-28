//! What the functions of the standard library receive and return. The list comes
//! from its sources: see `tools/library.go`.

use crate::ctype::CType;
use crate::symbols::{Group, Groups};
use std::collections::HashMap;

const LIST: &str = include_str!("library.txt");

/// The parameters and the results of each function, by package and name.
pub struct Library(HashMap<(&'static str, &'static str), (&'static str, &'static str)>);

impl Library {
    pub fn read() -> Library {
        let mut package = "";
        let mut all = HashMap::new();
        for line in LIST.lines() {
            if let Some(p) = line.strip_prefix('=') {
                package = p;
                continue;
            }
            let mut words = line.split(' ');
            if let (Some(name), Some(params), Some(results)) = (words.next(), words.next(), words.next()) {
                all.insert((package, name), (params, results));
            }
        }
        Library(all)
    }

    /// The letters of a function that receives this number of parts: other
    /// versions of the library can have another one with the same name.
    fn letters(&self, name: &str, received: usize) -> Option<(&'static str, &'static str)> {
        let known = self.0.get(&super::names::split(name)?)?;
        (types(known.0, 8)?.len() == received).then_some(*known)
    }

    pub fn results(&self, name: &str, received: usize, word: u8) -> Option<Vec<CType>> {
        types(self.letters(name, received)?.1, word)
    }

    /// The texts and the slices among the parameters and the results.
    pub fn groups(&self, name: &str, received: usize) -> Option<Groups> {
        let (params, results) = self.letters(name, received)?;
        Some(Groups { params: groups(params), results: groups(results) })
    }
}

/// The structure of a text.
pub fn text() -> CType {
    CType::Record("struct string".into())
}

/// The structure of a slice, when nothing says what it contains.
pub fn slice() -> CType {
    CType::Record("struct slice".into())
}

fn groups(letters: &str) -> Vec<Group> {
    let mut out = Vec::new();
    let mut first = 0;
    for l in letters.bytes() {
        let count = match l {
            b's' | b'e' => 2,
            b'l' => 3,
            b'-' => 0,
            _ => 1,
        };
        match l {
            b's' => out.push(Group { first, count, t: text() }),
            b'l' => out.push(Group { first, count, t: slice() }),
            // The rest is on the stack.
            b'*' => break,
            _ => {}
        }
        first += count;
    }
    out
}

/// The type of each part. Nothing when one of them stays on the stack.
fn types(letters: &str, word: u8) -> Option<Vec<CType>> {
    let mut out = Vec::new();
    for l in letters.bytes() {
        match l {
            b's' => out.extend([CType::Char.pointer(), CType::Int(word, true)]),
            b'l' => out.extend([CType::Void.pointer(), CType::Int(word, true), CType::Int(word, true)]),
            b'e' => out.extend([CType::Void.pointer(), CType::Void.pointer()]),
            b'p' => out.push(CType::Void.pointer()),
            b'i' => out.push(CType::Int(word, true)),
            b'1'..=b'8' => out.push(CType::Int(l - b'0', true)),
            b'f' => out.push(CType::Float(4)),
            b'd' => out.push(CType::Float(8)),
            b'-' => {}
            _ => return None,
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn functions_of_the_library_have_their_results() {
        let library = Library::read();
        let count = |name: &str, received| library.results(name, received, 8).map(|r| r.len());
        assert_eq!(count("os.Stat", 2), Some(4));
        assert_eq!(count("os.(*File).Close", 1), Some(2));
        assert_eq!(count("net/http.(*Client).Get", 3), Some(3));
        assert_eq!(count("strings.ToLower", 2), Some(2));
        assert_eq!(count("strings.ToLower", 3), None);
        assert_eq!(count("main.main", 0), None);
        let path = Group { first: 0, count: 2, t: text() };
        let content = Group { first: 0, count: 3, t: slice() };
        assert_eq!(library.groups("os.ReadFile", 2), Some(Groups { params: vec![path], results: vec![content] }));
        assert_eq!(library.results("math.Sqrt", 1, 8), Some(vec![CType::Float(8)]));
    }
}
