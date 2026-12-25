//! Puts the comments of the project above the lines they are about.

use super::lines::Lines;
use crate::decompile::TypePlace;
use crate::dotnet::Assembly;
use std::collections::BTreeMap;

/// The line, counted from 0, that shows what is at each address.
struct Places<'a> {
    a: &'a Assembly<'a>,
    named: BTreeMap<u64, usize>,
    linked: BTreeMap<u64, usize>,
    /// Start of the code of each method, with the method.
    bodies: BTreeMap<u64, usize>,
}

impl Places<'_> {
    fn new<'a>(a: &'a Assembly<'a>, out: &Lines) -> Places<'a> {
        let mut named: BTreeMap<u64, usize> = out.items.iter().copied().collect();
        for (at, line, _) in &out.methods {
            named.entry(*at).or_insert(*line);
        }
        let mut linked = BTreeMap::new();
        for l in &out.links {
            l.addresses.iter().for_each(|at| _ = linked.entry(*at).or_insert(l.line - 1));
        }
        let bodies = (0..a.methods.len()).filter_map(|m| Some((a.body(m)?.addr, m))).collect();
        Places { a, named, linked, bodies }
    }

    fn line(&self, at: u64) -> Option<usize> {
        self.named.get(&at).or_else(|| self.linked.get(&at)).copied().or_else(|| self.near(at))
    }

    /// Many instructions are only a part of what a line does, and only its
    /// main ones lead to it: the closest one before says where the others are.
    fn near(&self, at: u64) -> Option<usize> {
        let (start, method) = self.bodies.range(..=at).next_back()?;
        let is_there = self.a.body(*method)?.code.iter().any(|i| start + u64::from(i.at) == at);
        is_there.then(|| self.linked.range(start..=&at).next_back())?.map(|l| *l.1)
    }
}

/// Adds the comments to the text. Gives back the addresses of those that have
/// no place in it.
pub fn add(a: &Assembly, out: &mut Lines, types: &mut [TypePlace]) -> Vec<u64> {
    if a.given.comments.is_empty() {
        return Vec::new();
    }
    let places = Places::new(a, out);
    let mut lost = Vec::new();
    let mut found: BTreeMap<usize, Vec<&str>> = BTreeMap::new();
    for (at, text) in &a.given.comments {
        match places.line(*at) {
            Some(line) => found.entry(line).or_default().push(text),
            None => lost.push(*at),
        }
    }
    let mut text = String::with_capacity(out.text.len());
    for (i, line) in out.text.lines().enumerate() {
        let margin = &line[..line.len() - line.trim_start().len()];
        for comment in found.get(&i).into_iter().flatten() {
            let words: Vec<&str> = comment.split_whitespace().collect();
            text.push_str(&format!("{margin}// {}\n", words.join(" ")));
        }
        text.push_str(line);
        text.push('\n');
    }
    out.text = text;
    // How many lines come before each one now.
    let added: Vec<usize> = found.iter().flat_map(|(line, all)| std::iter::repeat_n(*line, all.len())).collect();
    let moved = |line: usize| line + added.partition_point(|l| *l <= line);
    // What starts at a line keeps the comments above it.
    let range = |first: usize, count: usize| {
        let start = first + added.partition_point(|l| *l < first);
        (start, if count == 0 { 0 } else { moved(first + count - 1) + 1 - start })
    };
    out.links.iter_mut().for_each(|l| l.line = moved(l.line - 1) + 1);
    out.items.iter_mut().for_each(|i| i.1 = moved(i.1));
    out.methods.iter_mut().for_each(|m| (m.1, m.2) = range(m.1, m.2));
    types.iter_mut().for_each(|t| (t.first, t.count) = range(t.first, t.count));
    out.count += added.len();
    lost
}
