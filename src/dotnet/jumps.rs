//! Removes jumps that a person would not have written: to a few statements that
//! end the method, or over what an `else` can hold.

use super::tree::*;
use std::collections::{BTreeMap, BTreeSet};

/// Largest expression that is written again instead of a jump to it.
const SMALL: usize = 8;

/// Where the jumps to a place are.
#[derive(Default, Clone, Copy)]
struct Jumps {
    count: usize,
}

/// What a label leads to.
struct Tail {
    code: Vec<Stmt>,
    /// Nothing comes to it without a jump.
    alone: bool,
}

/// Writes the same code with as few jumps as possible.
pub fn remove(code: &mut Vec<Stmt>) {
    ADDED.with(|a| a.set(0));
    merge(code);
    remove_all(code);
}

fn remove_all(code: &mut Vec<Stmt>) {
    // Each round removes at least one jump, or stops.
    loop {
        let before = jumps(code);
        otherwise(code);
        let count = jumps(code);
        let mut tails = BTreeMap::new();
        collect(code, &mut tails);
        tails.retain(|to, t| {
            let count = count.get(to).map_or(0, |j| j.count);
            count == 1 && t.alone && !mentions(&t.code, *to) || small(&t.code, count)
        });
        // One after the other: a tail can have a jump to another one.
        if let Some((to, tail)) = tails.into_iter().find(|(to, t)| reachable(code, *to, &t.code)) {
            put(code, to, &tail.code);
            if !jumps(code).contains_key(&to) {
                forget(code, to, tail.alone);
            }
            continue;
        }
        if jumps(code).len() == before.len() {
            sections(code, &jumps(code));
            return;
        }
    }
}

fn jumps(code: &[Stmt]) -> BTreeMap<u32, Jumps> {
    let mut out: BTreeMap<u32, Jumps> = BTreeMap::new();
    for s in code {
        s.walk(&mut |s| {
            if let Stmt::Goto(t) = s {
                out.entry(*t).or_default().count += 1;
            }
        });
    }
    out
}

fn labels(code: &[Stmt]) -> BTreeSet<u32> {
    let mut out = BTreeSet::new();
    for s in code {
        s.walk(&mut |s| {
            if let Stmt::Label(t) = s {
                out.insert(*t);
            }
        });
    }
    out
}

fn mentions(code: &[Stmt], to: u32) -> bool {
    jumps(code).contains_key(&to)
}

/// Whether some code has a `break` or a `continue` for what is around it.
fn leaves(code: &[Stmt]) -> bool {
    code.iter().any(|s| match s {
        Stmt::Break | Stmt::Continue => true,
        // A `continue` in a `switch` is for the loop around it.
        Stmt::Switch(..) => s.blocks().into_iter().any(|b| super::shape::continues(b)),
        Stmt::Loop(_) | Stmt::While(..) | Stmt::DoWhile(..) | Stmt::For(..) | Stmt::Foreach(..) => false,
        _ => s.blocks().into_iter().any(|b| leaves(b)),
    })
}

/// The statements after each label, when they end and nothing else is needed
/// around them.
fn collect(code: &[Stmt], out: &mut BTreeMap<u32, Tail>) {
    for (i, s) in code.iter().enumerate() {
        s.blocks().into_iter().for_each(|b| collect(b, out));
        let Stmt::Label(to) = s else { continue };
        let Some(end) = code[i + 1..].iter().position(Stmt::ends) else { continue };
        let tail = &code[i + 1..i + 2 + end];
        let before = code[..i].iter().rev().take_while(|s| matches!(s, Stmt::Label(_))).count();
        // The labels before it lead here too.
        let alone = before == 0 && i > 0 && code[i - 1].ends();
        if !leaves(tail) && !tail.iter().any(|s| matches!(s, Stmt::Label(_))) {
            out.insert(*to, Tail { code: tail.to_vec(), alone });
        }
    }
}

/// Short statements that end the method, or a longer one for one place.
fn small(code: &[Stmt], jumps: usize) -> bool {
    let (Some(Stmt::Return(..) | Stmt::Throw(..)), 1..=3) = (code.last(), code.len()) else { return false };
    if !code[..code.len() - 1].iter().all(|s| matches!(s, Stmt::Do(_))) {
        return false;
    }
    let all: Option<Vec<usize>> = code.iter().flat_map(Stmt::exprs).map(weight).collect();
    let size: usize = all.map_or(usize::MAX, |a| a.iter().sum());
    size <= SMALL || jumps <= 2 && size <= 3 * SMALL
}

/// Whether the answers to exceptions around the jump would change what the
/// statements do.
fn harmless(code: &[Stmt], finally: Option<&Vec<Stmt>>) -> bool {
    match code {
        [Stmt::Return(None, _)] => true,
        [Stmt::Return(Some(e), _)] => match e.kind {
            Kind::Var(v) => !finally.is_some_and(|f| f.iter().any(|s| uses(s, v))),
            _ => e.is_constant(),
        },
        _ => false,
    }
}

fn uses(s: &Stmt, v: VarId) -> bool {
    let mut found = false;
    s.walk(&mut |s| s.exprs().into_iter().for_each(|e| found |= super::simplify::uses_var(e, v)));
    found
}

/// Whether the statements can take the place of a jump, and some jump has it.
fn reachable(code: &[Stmt], to: u32, tail: &[Stmt]) -> bool {
    code.iter().any(|s| match s {
        Stmt::Goto(t) => *t == to,
        Stmt::Try { finally, .. } => {
            // A label in the same `try` needs nothing more.
            let here = labels(std::slice::from_ref(s)).contains(&to);
            let allowed = here || harmless(tail, finally.as_ref());
            allowed && s.blocks().into_iter().take(1 + answers(s)).any(|b| reachable(b, to, tail))
        }
        _ => s.blocks().into_iter().any(|b| reachable(b, to, tail)),
    })
}

fn answers(s: &Stmt) -> usize {
    if let Stmt::Try { catches, .. } = s { catches.len() } else { 0 }
}

/// Replaces the jumps, where the statements mean the same.
fn put(code: &mut Vec<Stmt>, to: u32, tail: &[Stmt]) {
    let mut i = 0;
    while i < code.len() {
        if matches!(code[i], Stmt::Goto(t) if t == to) {
            code.splice(i..=i, tail.iter().cloned());
            i += tail.len();
            continue;
        }
        let s = &mut code[i];
        let count = if matches!(s, Stmt::Try { .. }) { 1 + answers(s) } else { usize::MAX };
        let allowed = match s {
            Stmt::Try { finally, .. } => harmless(tail, finally.as_ref()) || labels(std::slice::from_ref(s)).contains(&to),
            _ => true,
        };
        if allowed {
            s.blocks_mut().into_iter().take(count).for_each(|b| put(b, to, tail));
        }
        i += 1;
    }
}

/// Removes a label, with its statements when nothing else leads there.
fn forget(code: &mut Vec<Stmt>, to: u32, alone: bool) {
    if let Some(i) = code.iter().position(|s| matches!(s, Stmt::Label(t) if *t == to)) {
        let end = code[i + 1..].iter().position(Stmt::ends).map_or(i, |e| i + 1 + e);
        code.drain(i..=if alone { end } else { i });
        return;
    }
    code.iter_mut().flat_map(Stmt::blocks_mut).for_each(|b| forget(b, to, alone));
}

/// Removes the jumps to a label of the same list that an `else` replaces:
/// `if (c) { a; goto next; } b; next:` is `if (c) { a; } else { b; }`.
fn otherwise(code: &mut Vec<Stmt>) {
    code.iter_mut().flat_map(Stmt::blocks_mut).for_each(otherwise);
    let mut i = 0;
    while i < code.len() {
        i += 1;
        let Stmt::Label(to) = code[i - 1] else { continue };
        let Some(start) = code[..i - 1].iter().position(|s| mentions(std::slice::from_ref(s), to)) else { continue };
        let part = &code[start..i - 1];
        // Nothing can jump into the `else` from outside.
        let mut others = jumps(&code[..start]);
        others.extend(jumps(&code[i - 1..]));
        if labels(part).iter().any(|l| others.contains_key(l)) {
            continue;
        }
        // Each place must still be there for the jumps to it.
        let whole = |new: &[Stmt]| {
            let (kept, used) = (labels(new), jumps(new));
            kept.is_subset(&labels(part)) && labels(part).iter().all(|l| kept.contains(l) || !used.contains_key(l)) && reaches(new, &mut Vec::new(), &kept)
        };
        if let Some(new) = through(part, to, &[]).filter(|n| whole(n)) {
            let (old, count) = (i - 1 - start, new.len());
            code.splice(start..i - 1, new);
            i = i + count - old;
        }
    }
}

/// The same statements without jumps to a place, when it comes right after
/// them. Where they end without a jump, `rest` runs first.
fn through(code: &[Stmt], to: u32, rest: &[Stmt]) -> Option<Vec<Stmt>> {
    let Some(i) = code.iter().position(|s| mentions(std::slice::from_ref(s), to)) else {
        let mut out = code.to_vec();
        if !ends(code) {
            out.extend_from_slice(rest);
        }
        return Some(out);
    };
    let mut out = code[..i].to_vec();
    match &code[i] {
        Stmt::Goto(_) => {}
        Stmt::If(c, yes, no) => {
            // What follows can jump there too.
            let all = through(&code[i + 1..], to, rest)?;
            if falls(yes, to) && falls(no, to) && !brief(&all) {
                return None;
            }
            let (yes, no) = (through(yes, to, &all)?, through(no, to, &all)?);
            match (yes.is_empty(), no.is_empty()) {
                (true, true) => out.push(Stmt::Do(c.clone())),
                (true, false) => out.push(Stmt::If(not(c.clone()), no, yes)),
                _ => out.push(Stmt::If(c.clone(), yes, no)),
            }
        }
        Stmt::Switch(e, sections) => {
            let all = through(&code[i + 1..], to, rest)?;
            out.push(Stmt::Switch(e.clone(), stopped(sections, to, all)?));
        }
        _ => return None,
    }
    Some(out)
}

/// The sections of a `switch` when `break` leads to a place that they jump to.
/// What it led to becomes a section.
fn stopped(sections: &[Section], to: u32, all: Vec<Stmt>) -> Option<Vec<Section>> {
    let mut out = sections.to_vec();
    if !all.is_empty() {
        let host = host(&mut out, &all)?;
        let after = fresh();
        for (i, s) in out.iter_mut().enumerate() {
            if Some(i) != host.exact {
                stop(&mut s.body, None, after);
            }
        }
        let mut body = all;
        if !ends(&body) {
            body.push(Stmt::Break);
        }
        host.fill(&mut out, after, body);
    }
    out.iter_mut().for_each(|s| stop_jumps(&mut s.body, to));
    out.iter().all(|s| !mentions(&s.body, to)).then_some(out)
}

/// Where the code that comes after a `switch` can go inside it.
struct Host {
    section: usize,
    /// The section whose own end leads there, and not only jumps.
    exact: Option<usize>,
}

impl Host {
    fn fill(self, sections: &mut [Section], after: u32, mut body: Vec<Stmt>) {
        let s = &mut sections[self.section].body;
        if self.exact.is_some() && !matches!(s[..], [Stmt::Break]) {
            s.pop();
            s.append(&mut body);
        } else {
            *s = std::iter::once(Stmt::Label(after)).chain(body).collect();
        }
    }
}

fn host(sections: &mut Vec<Section>, code: &[Stmt]) -> Option<Host> {
    if breaks(code) {
        return None;
    }
    if let Some(i) = sections.iter().position(|s| matches!(s.body[..], [Stmt::Break])) {
        return Some(Host { section: i, exact: Some(i) });
    }
    if !sections.iter().any(|s| s.default) {
        sections.push(Section { values: Vec::new(), default: true, body: Vec::new() });
        return Some(Host { section: sections.len() - 1, exact: None });
    }
    let count: usize = sections.iter().map(|s| stops(&s.body)).sum();
    let i = sections.iter().position(|s| matches!(s.body.last(), Some(Stmt::Break))).filter(|_| count == 1)?;
    Some(Host { section: i, exact: Some(i) })
}

thread_local! {
    /// Places that the original code does not have.
    static ADDED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

fn fresh() -> u32 {
    ADDED.with(|a| {
        a.set(a.get() + 1);
        ADDED_PLACES | a.get()
    })
}

/// Whether the end of some statements can be reached without a jump.
fn falls(code: &[Stmt], to: u32) -> bool {
    match code.last() {
        Some(Stmt::If(_, yes, no)) if mentions(code, to) => falls(yes, to) || falls(no, to),
        _ => !ends(code),
    }
}

/// One simple statement, which can be written twice.
fn brief(code: &[Stmt]) -> bool {
    match code {
        [] => true,
        [Stmt::Do(e)] => weight(e).is_some_and(|w| w <= SMALL),
        _ => small(code, 2),
    }
}

/// Number of parts of an expression, unless it has a method inside.
fn weight(e: &Expr) -> Option<usize> {
    let (mut size, mut simple) = (0, true);
    e.walk(&mut |e| {
        size += 1;
        simple &= !matches!(e.kind, Kind::Lambda(_));
    });
    simple.then_some(size)
}

/// Places of a `switch` that jumps can name: the sections that start with a
/// label, when no jump to it comes from another `switch` inside.
pub fn entries(sections: &[Section]) -> BTreeMap<u32, usize> {
    let mut out = BTreeMap::new();
    for (i, s) in sections.iter().enumerate() {
        if let Some(Stmt::Label(to)) = s.body.first() {
            if sections.iter().all(|s| !hidden(&s.body, *to)) {
                out.insert(*to, i);
            }
        }
    }
    out
}

/// Whether a jump to a place comes from a `switch` inside.
fn hidden(code: &[Stmt], to: u32) -> bool {
    code.iter().any(|s| match s {
        Stmt::Switch(..) => mentions(std::slice::from_ref(s), to),
        _ => s.blocks().into_iter().any(|b| hidden(b, to)),
    })
}

/// How many jumps need a label.
pub fn count(code: &[Stmt]) -> usize {
    fn named(s: &Stmt) -> usize {
        let here = if let Stmt::Switch(_, sections) = s {
            let (entries, inside) = (entries(sections), jumps(std::slice::from_ref(s)));
            entries.keys().filter_map(|to| inside.get(to)).map(|j| j.count).sum()
        } else {
            0
        };
        here + s.blocks().into_iter().flatten().map(named).sum::<usize>()
    }
    jumps(code).values().map(|j| j.count).sum::<usize>() - code.iter().map(named).sum::<usize>()
}

/// Marks the places that the original code does not have: those after a
/// `switch`, once they have become one of its sections.
const ADDED_PLACES: u32 = 1 << 29;

/// Puts what comes after a `switch`, and that its sections jump to, in them.
fn sections(code: &mut Vec<Stmt>, all: &BTreeMap<u32, Jumps>) {
    code.iter_mut().flat_map(Stmt::blocks_mut).for_each(|b| sections(b, all));
    for i in (0..code.len()).rev() {
        if matches!(code[i], Stmt::Switch(..)) && code[i + 1..].iter().any(|s| matches!(s, Stmt::Label(_))) {
            separate(code, i, all);
            together(code, i, all);
        }
    }
}

/// The section that does nothing else than a jump to a place.
fn bare(sections: &[Section], to: u32) -> Option<usize> {
    sections.iter().position(|s| matches!(s.body[..], [Stmt::Goto(t)] if t == to))
}

/// Whether the code from a label can go in a section: all the jumps to it are
/// in the `switch`, and one of its sections is for it.
fn goes_inside(sections: &[Section], to: u32, body: &[Stmt], all: &BTreeMap<u32, Jumps>) -> Option<usize> {
    let inside: usize = sections.iter().map(|s| jumps(&s.body).get(&to).map_or(0, |j| j.count)).sum();
    let named = inside == all.get(&to).map_or(0, |j| j.count) && sections.iter().all(|s| !hidden(&s.body, to));
    (named && !breaks(body) && !body.is_empty()).then(|| bare(sections, to)).flatten()
}

/// The labels after a `switch` in its list, with the end of their statements.
fn parts(code: &[Stmt], switch: usize) -> Vec<(u32, usize, usize)> {
    let places: Vec<usize> = (switch + 1..code.len()).filter(|i| matches!(code[*i], Stmt::Label(_))).collect();
    places
        .iter()
        .enumerate()
        .map(|(n, i)| {
            let Stmt::Label(to) = code[*i] else { unreachable!() };
            (to, *i, places.get(n + 1).copied().unwrap_or(code.len()))
        })
        .collect()
}

/// Statements that nothing reaches without a jump, and that end.
fn separate(code: &mut Vec<Stmt>, switch: usize, all: &BTreeMap<u32, Jumps>) {
    for (to, start, end) in parts(code, switch).into_iter().rev() {
        let alone = start > switch + 1 && code[start - 1].ends() && ends(&code[start + 1..end]);
        let Stmt::Switch(_, sections) = &code[switch] else { return };
        let Some(section) = goes_inside(sections, to, &code[start + 1..end], all).filter(|_| alone) else { continue };
        let body: Vec<Stmt> = code.drain(start..end).collect();
        let Stmt::Switch(_, sections) = &mut code[switch] else { return };
        sections[section].body = body;
    }
}

/// Statements that run one part after the other, from where a section starts.
fn together(code: &mut Vec<Stmt>, switch: usize, all: &BTreeMap<u32, Jumps>) {
    let parts = parts(code, switch);
    let Some(((last, end, _), before)) = parts.split_last() else { return };
    let (last, end) = (*last, *end);
    if end == switch + 1 || code[end - 1].ends() {
        return;
    }
    let Stmt::Switch(_, sections) = &code[switch] else { return };
    let places: Option<Vec<usize>> = before.iter().map(|(to, start, end)| goes_inside(sections, *to, &code[start + 1..*end], all)).collect();
    let Some(places) = places else { return };
    let first = before.first().map_or(end, |p| p.1);
    let mut sections = sections.clone();
    let head = code[switch + 1..first].to_vec();
    if head.is_empty() || first == end && bare(&sections, last).is_none() {
        return;
    }
    let Some(host) = host(&mut sections, &head) else { return };
    let after = fresh();
    for (i, s) in sections.iter_mut().enumerate() {
        if Some(i) != host.exact {
            stop(&mut s.body, Some(last), after);
        }
    }
    // Each part goes on with the next one.
    let finish = |mut body: Vec<Stmt>, n: usize| {
        if !ends(&body) {
            body.push(before.get(n).map_or(Stmt::Break, |p| Stmt::Goto(p.0)));
        }
        stop_jumps(&mut body, last);
        body
    };
    host.fill(&mut sections, after, finish(head, 0));
    for (n, ((_, start, end), section)) in before.iter().zip(places).enumerate() {
        let body = finish(code[start + 1..*end].to_vec(), n + 1);
        sections[section].body = std::iter::once(code[*start].clone()).chain(body).collect();
    }
    let Stmt::Switch(_, old) = &mut code[switch] else { return };
    *old = sections;
    code.drain(switch + 1..end);
}

/// Number of `break` that leave the `switch` of this section.
fn stops(code: &[Stmt]) -> usize {
    code.iter()
        .map(|s| match s {
            Stmt::Break => 1,
            Stmt::If(..) | Stmt::Try { .. } | Stmt::Fixed(..) | Stmt::Using(..) | Stmt::Lock(..) => s.blocks().into_iter().map(|b| stops(b)).sum(),
            _ => 0,
        })
        .sum()
}

/// `break` now leads to `last`: those of before jump to `after`.
fn stop(code: &mut [Stmt], last: Option<u32>, after: u32) {
    for s in code {
        match s {
            Stmt::Break => *s = Stmt::Goto(after),
            Stmt::Goto(t) if Some(*t) == last => *s = Stmt::Break,
            Stmt::If(..) | Stmt::Try { .. } | Stmt::Fixed(..) | Stmt::Using(..) | Stmt::Lock(..) => s.blocks_mut().into_iter().for_each(|b| stop(b, last, after)),
            _ => {}
        }
    }
}

/// The jumps to what comes after a `switch` are `break`.
fn stop_jumps(code: &mut [Stmt], last: u32) {
    for s in code {
        match s {
            Stmt::Goto(t) if *t == last => *s = Stmt::Break,
            Stmt::If(..) | Stmt::Try { .. } | Stmt::Fixed(..) | Stmt::Using(..) | Stmt::Lock(..) => s.blocks_mut().into_iter().for_each(|b| stop_jumps(b, last)),
            _ => {}
        }
    }
}

/// A variable and what a `switch` takes away from it.
fn subject(e: &Expr) -> Option<(&Expr, i64)> {
    match &e.kind {
        Kind::Var(_) => Some((e, 0)),
        Kind::Binary { op: Op::Sub, checked: false, left, right, .. } => match (&left.kind, &right.kind) {
            (Kind::Var(_), Kind::Int(n)) => Some((left, *n)),
            _ => None,
        },
        _ => None,
    }
}

/// Compilers cut a `switch` in two when its values are far from each other:
/// the second one is then all that the other values lead to.
fn merge(code: &mut [Stmt]) {
    code.iter_mut().flat_map(Stmt::blocks_mut).for_each(|b| merge(b));
    for s in code {
        let Stmt::Switch(e, sections) = s else { continue };
        let Some(last) = sections.iter().position(|s| s.default && s.values.is_empty()) else { continue };
        let [Stmt::Switch(e2, others), rest @ ..] = &sections[last].body[..] else { continue };
        let (Some((v, n)), Some((v2, n2))) = (subject(e), subject(e2)) else { continue };
        if v.kind != v2.kind || !matches!(rest, [] | [Stmt::Break]) {
            continue;
        }
        let (v, mut others) = (v.clone(), others.clone());
        others.iter_mut().flat_map(|s| &mut s.values).for_each(|x| *x += n2);
        sections.iter_mut().flat_map(|s| &mut s.values).for_each(|x| *x += n);
        // The first one decides for the values that both have.
        let taken: BTreeSet<i64> = sections.iter().flat_map(|s| &s.values).copied().collect();
        others.iter_mut().for_each(|s| s.values.retain(|x| !taken.contains(x)));
        others.retain(|s| s.default || !s.values.is_empty());
        sections.remove(last);
        *e = v;
        for o in others {
            let to = if let [Stmt::Goto(to)] = o.body[..] { bare(sections, to) } else { None };
            let same = to.or_else(|| sections.iter().position(|s| matches!((&s.body[..], &o.body[..]), ([Stmt::Break], [Stmt::Break]))));
            match same {
                Some(i) => {
                    sections[i].values.extend(o.values);
                    sections[i].default |= o.default;
                }
                None => sections.push(o),
            }
        }
    }
}

/// Whether each jump is inside the list of statements that has its label, among
/// some of them.
fn reaches(code: &[Stmt], around: &mut Vec<u32>, all: &BTreeSet<u32>) -> bool {
    let before = around.len();
    let place = |s: &Stmt| if let Stmt::Label(l) = s { Some(*l) } else { None };
    around.extend(code.iter().filter_map(place));
    let fine = code.iter().all(|s| match s {
        Stmt::Goto(t) => !all.contains(t) || around.contains(t),
        // The sections of a `switch` are one list for the jumps.
        Stmt::Switch(_, sections) => {
            let inside = around.len();
            around.extend(sections.iter().flat_map(|s| &s.body).filter_map(place));
            let fine = sections.iter().all(|s| reaches(&s.body, around, all));
            around.truncate(inside);
            fine
        }
        _ => s.blocks().into_iter().all(|b| reaches(b, around, all)),
    });
    around.truncate(before);
    fine
}

#[cfg(test)]
mod tests {
    use super::super::runs::same;
    use super::super::signature::Type;
    use super::*;

    /// Writes code that no one would write, with jumps everywhere.
    struct Maker {
        seed: u64,
        /// The next place in the code. Each statement has its own.
        at: u32,
        /// Labels that a jump can reach here.
        around: Vec<u32>,
    }

    impl Maker {
        fn number(&mut self, below: u64) -> u64 {
            self.seed ^= self.seed << 13;
            self.seed ^= self.seed >> 7;
            self.seed ^= self.seed << 17;
            (self.seed >> 20) % below
        }

        fn place(&mut self) -> u32 {
            self.at += 1;
            self.at
        }

        fn value(&mut self) -> Expr {
            let at = self.place();
            Expr::new(Kind::Var(at as usize), Type::I4, at)
        }

        /// Some statements. The first ones of each list are its labels' places.
        fn list(&mut self, depth: u32, inside: bool, ends: bool) -> Vec<Stmt> {
            let size = 1 + self.number(5) as usize;
            let labels: Vec<Option<u32>> = (0..size).map(|_| (self.number(3) == 0).then(|| self.place())).collect();
            let before = self.around.len();
            self.around.extend(labels.iter().flatten());
            let mut out = Vec::new();
            for label in labels {
                // Nothing leads to what follows a jump without a label.
                if label.is_none() && super::ends(&out) {
                    continue;
                }
                out.extend(label.map(Stmt::Label));
                let s = self.stmt(depth, inside);
                out.push(s);
            }
            if ends && !super::ends(&out) {
                out.push(Stmt::Return(None, self.at + 1));
                self.place();
            }
            self.around.truncate(before);
            out
        }

        fn stmt(&mut self, depth: u32, inside: bool) -> Stmt {
            let most = if depth == 0 { 7 } else { 13 };
            match self.number(most) {
                0..3 => Stmt::Do(self.value()),
                3 if inside => if self.number(2) == 0 { Stmt::Break } else { Stmt::Continue },
                4 => Stmt::Return(None, self.place()),
                5 | 6 if !self.around.is_empty() => {
                    let n = self.number(self.around.len() as u64) as usize;
                    Stmt::Goto(self.around[n])
                }
                7..10 => {
                    let c = self.value();
                    let yes = self.list(depth - 1, inside, false);
                    let no = if self.number(2) == 0 { self.list(depth - 1, inside, false) } else { Vec::new() };
                    Stmt::If(c, yes, no)
                }
                10 => Stmt::Loop(self.list(depth - 1, true, false)),
                11 => {
                    let e = self.value();
                    let count = 2 + self.number(3) as i64;
                    let sections = (0..count).map(|n| Section { values: vec![n], default: n == count - 1, body: self.list(depth - 1, inside, true) });
                    Stmt::Switch(e, sections.collect())
                }
                12 => {
                    let body = self.list(depth - 1, inside, false);
                    let caught = Catch { ty: None, var: None, when: None, body: self.list(depth - 1, inside, false) };
                    Stmt::Try { body, catches: vec![caught], finally: None, fault: None }
                }
                _ => Stmt::Do(self.value()),
            }
        }
    }

    /// The code in a short form.
    fn text(code: &[Stmt]) -> String {
        let one = |s: &Stmt| match s {
            Stmt::Do(e) => format!("{}", e.at),
            Stmt::If(c, yes, no) => format!("if {} {{{}}} else {{{}}}", c.at, text(yes), text(no)),
            Stmt::Loop(b) => format!("loop {{{}}}", text(b)),
            Stmt::Switch(e, all) => format!("switch {} {{{}}}", e.at, all.iter().map(|s| format!("case {:?} {}: {}", s.values, s.default, text(&s.body))).collect::<Vec<_>>().join(" ")),
            Stmt::Try { body, catches, .. } => format!("try {{{}}} catch {{{}}}", text(body), text(&catches[0].body)),
            Stmt::Return(_, at) => format!("return {at}"),
            Stmt::Label(l) => format!("L{l}:"),
            s => format!("{s:?}"),
        };
        code.iter().map(one).collect::<Vec<_>>().join("; ")
    }

    #[test]
    fn fewer_jumps_do_the_same() {
        let (mut before, mut after) = (0, 0);
        let mut wrong: Vec<String> = Vec::new();
        for seed in 1..=20_000u64 {
            let mut m = Maker { seed: seed.wrapping_mul(0x9e37_79b9_7f4a_7c15), at: 0, around: Vec::new() };
            let first = m.list(3, false, true);
            let mut code = first.clone();
            remove(&mut code);
            let labels = labels(&code);
            if !same(&first, &code) || !reaches(&code, &mut Vec::new(), &labels) || !jumps(&code).keys().all(|t| labels.contains(t)) {
                wrong.push(format!("{}\nbecame\n{}", text(&first), text(&code)));
            }
            before += jumps(&first).values().map(|j| j.count).sum::<usize>();
            after += count(&code);
        }
        wrong.sort_by_key(String::len);
        assert!(wrong.is_empty(), "{} are wrong:\n{}", wrong.len(), wrong[..wrong.len().min(5)].join("\n\n"));
        assert!(after < before, "{after} jumps are left of {before}");
    }
}
