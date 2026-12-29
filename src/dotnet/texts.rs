//! `switch` on texts. The compiler looks at the length of the text, at one of
//! its characters or at a number computed from all of them, before it compares
//! the text with those that are left. Here each text of the program follows
//! these tests, to see where it leads.

use super::code::Body;
use super::lift::{regions, Block, End, Lifted};
use super::tree::*;
use std::collections::{BTreeMap, BTreeSet};

/// The expression of a `switch` on texts: the text, then the values that the
/// numbers of the sections stand for.
pub const TEXTS: &str = "switch";

/// More blocks than any `switch` needs.
const MOST: usize = 20_000;

/// What is known about the text that follows the tests.
#[derive(Clone, Copy)]
enum Given<'t> {
    Null,
    This(&'t [u16]),
    /// None of those that the code names.
    Other,
}

/// The tests that start at one block.
struct Tests<'a> {
    blocks: &'a BTreeMap<u32, Block>,
    /// The text that they look at.
    text: VarId,
    /// The blocks with tests.
    inside: BTreeSet<u32>,
    /// Variables with a part of the text, or a number made from it.
    parts: BTreeMap<VarId, &'a Expr>,
    texts: Vec<&'a [u16]>,
    /// Something else than comparisons with whole texts.
    is_divided: bool,
}

/// A property without the way that the program asks for it.
fn asked<'e>(e: &'e Expr, name: &str) -> Option<(&'e Expr, &'e [Expr])> {
    match &e.kind {
        Kind::Call(c) if c.method.name.strip_prefix("get_") == Some(name) => Some((c.object.as_ref()?, &c.args)),
        Kind::Property(p) if p.name == name => Some((p.object.as_ref()?, &p.args)),
        _ => None,
    }
}

/// The number that the compiler makes from a text.
fn hashed(e: &Expr) -> Option<&Expr> {
    match &e.kind {
        Kind::Call(c) if c.method.name == "ComputeStringHash" && c.args.len() == 1 => c.args.first(),
        _ => None,
    }
}

fn hash(text: &[u16]) -> u32 {
    text.iter().fold(2_166_136_261, |h, c| (h ^ u32::from(*c)).wrapping_mul(16_777_619))
}

fn assigned(e: &Expr) -> Option<(VarId, &Expr)> {
    match &e.kind {
        Kind::Assign(place, value) => if let Kind::Var(v) = place.kind { Some((v, value)) } else { None },
        _ => None,
    }
}

/// A comparison of a variable with a text of the program.
fn compared(e: &Expr) -> Option<(VarId, &[u16])> {
    let Kind::Call(c) = &e.kind else { return None };
    let (Kind::Var(v), Kind::Text(t)) = (&c.args.first()?.kind, &c.args.get(1)?.kind) else { return None };
    (c.method.name == "op_Equality" && c.args.len() == 2 && c.object.is_none()).then_some((*v, t))
}

impl<'a> Tests<'a> {
    fn is_text(&self, e: &Expr) -> bool {
        e.kind == Kind::Var(self.text)
    }

    /// Whether an expression only depends on the text.
    fn is_known(&self, e: &Expr) -> bool {
        match &e.kind {
            Kind::Int(_) => true,
            Kind::Var(v) => self.parts.contains_key(v),
            Kind::Truth(e) if self.is_text(e) => true,
            Kind::Compare { left, right, .. } if self.is_text(left) && right.kind == Kind::Null => true,
            Kind::Truth(e) | Kind::Not(e) | Kind::Convert { from: e, .. } => self.is_known(e),
            Kind::Compare { left, right, .. } | Kind::Binary { op: Op::Sub | Op::Add, left, right, .. } => self.is_known(left) && self.is_known(right),
            _ => {
                compared(e).is_some_and(|c| c.0 == self.text)
                    || hashed(e).is_some_and(|t| self.is_text(t))
                    || asked(e, "Length").is_some_and(|(o, _)| self.is_text(o))
                    || asked(e, "Chars").is_some_and(|(o, args)| self.is_text(o) && args.len() == 1 && self.is_known(&args[0]))
            }
        }
    }

    /// The value of an expression for one text, when it has one.
    fn eval(&self, e: &Expr, given: Given) -> Option<i64> {
        let text = if let Given::This(t) = given { Some(t) } else { None };
        match &e.kind {
            Kind::Int(n) => Some(*n),
            Kind::Var(v) => self.eval(self.parts.get(v)?, given),
            Kind::Truth(e) if self.is_text(e) => Some(i64::from(!matches!(given, Given::Null))),
            Kind::Compare { test, left, right, .. } if self.is_text(left) && right.kind == Kind::Null => {
                Some(i64::from(matches!(given, Given::Null) == (*test == Test::Eq)))
            }
            Kind::Truth(e) => Some(i64::from(self.eval(e, given)? != 0)),
            Kind::Not(e) => Some(i64::from(self.eval(e, given)? == 0)),
            Kind::Convert { from, .. } => self.eval(from, given),
            Kind::Binary { op, left, right, .. } => {
                let (a, b) = (self.eval(left, given)? as i32, self.eval(right, given)? as i32);
                Some(i64::from(if *op == Op::Sub { a.wrapping_sub(b) } else { a.wrapping_add(b) }))
            }
            Kind::Compare { test, unsigned, left, right } => {
                let (a, b) = (self.eval(left, given)? as i32, self.eval(right, given)? as i32);
                let order = if *unsigned { (a as u32).cmp(&(b as u32)) } else { a.cmp(&b) };
                Some(i64::from(match test {
                    Test::Eq => order.is_eq(),
                    Test::Ne => order.is_ne(),
                    Test::Lt => order.is_lt(),
                    Test::Le => order.is_le(),
                    Test::Gt => order.is_gt(),
                    Test::Ge => order.is_ge(),
                }))
            }
            _ => match compared(e) {
                Some((_, t)) => Some(i64::from(text == Some(t))),
                None if hashed(e).is_some() => Some(i64::from(hash(text?))),
                None => match asked(e, "Chars") {
                    Some((_, args)) => text?.get(usize::try_from(self.eval(&args[0], given)?).ok()?).map(|c| i64::from(*c)),
                    None => text.map(|t| t.len() as i64),
                },
            },
        }
    }

    /// Adds a block when it has nothing but tests on the text. Only the first
    /// one can do something before them.
    fn add(&mut self, at: u32, first: bool) -> bool {
        let Some(b) = self.blocks.get(&at) else { return false };
        let (End::Test(c, ..) | End::Switch(c, ..)) = &b.end else { return false };
        let before = self.parts.clone();
        for e in &b.stmts {
            match assigned(e) {
                Some((v, value)) if v != self.text && !matches!(value.kind, Kind::Int(_)) && self.is_known(value) => drop(self.parts.insert(v, value)),
                _ if first => {}
                _ => {
                    self.parts = before;
                    return false;
                }
            }
        }
        if !self.is_known(c) {
            self.parts = before;
            return false;
        }
        self.inside.insert(at);
        b.stmts.iter().filter_map(assigned).map(|a| a.1).chain([c]).for_each(|e| {
            e.walk(&mut |e| match compared(e) {
                Some((_, t)) if !self.texts.contains(&t) => self.texts.push(t),
                Some(_) => {}
                None => self.is_divided |= hashed(e).is_some() || asked(e, "Length").is_some() || asked(e, "Chars").is_some(),
            })
        });
        true
    }

    /// Where a text goes from a block, or the two ways when it is not known.
    fn next(&self, at: u32, given: Given) -> Vec<u32> {
        match &self.blocks[&at].end {
            End::Test(c, yes, no) => match self.eval(c, given) {
                Some(n) => vec![if n != 0 { *yes } else { *no }],
                None => vec![*yes, *no],
            },
            End::Switch(e, all, other) => match self.eval(e, given) {
                Some(n) => vec![usize::try_from(n).ok().and_then(|n| all.get(n)).copied().unwrap_or(*other)],
                None => all.iter().chain([other]).copied().collect(),
            },
            _ => Vec::new(),
        }
    }

    /// The only place where a text leads.
    fn leads(&self, start: u32, given: Given) -> Option<u32> {
        let mut out = BTreeSet::new();
        let mut seen = BTreeSet::new();
        let mut waiting = vec![start];
        while let Some(at) = waiting.pop() {
            if !self.inside.contains(&at) {
                out.insert(at);
            } else if seen.insert(at) {
                waiting.extend(self.next(at, given));
            }
        }
        (out.len() == 1).then(|| out.first().copied())?
    }
}

/// The variable that the condition of a block looks at, as a text.
fn looked_at(b: &Block) -> Option<VarId> {
    let (End::Test(c, ..) | End::Switch(c, ..)) = &b.end else { return None };
    let mut found = None;
    let is_text = |e: &Expr| if let (Kind::Var(v), super::signature::Type::Text) = (&e.kind, &e.ty) { Some(*v) } else { None };
    b.stmts.iter().chain([c]).for_each(|e| {
        e.walk(&mut |e| {
            let v = match &e.kind {
                Kind::Truth(e) => is_text(e),
                Kind::Compare { left, right, .. } if right.kind == Kind::Null => is_text(left),
                _ => compared(e).map(|c| c.0).or_else(|| is_text(hashed(e).or(asked(e, "Length").map(|a| a.0)).or(asked(e, "Chars").map(|a| a.0))?)),
            };
            found = v.or(found);
        });
    });
    found
}

fn names(e: &Expr, all: &BTreeMap<VarId, &Expr>) -> bool {
    let mut found = false;
    e.walk(&mut |e| found |= matches!(&e.kind, Kind::Var(v) if all.contains_key(v)));
    found
}

/// What replaces the tests of one block.
struct Found {
    at: u32,
    end: End,
    /// Variables that nothing needs any more.
    parts: BTreeSet<VarId>,
}

fn find(body: &Body, blocks: &BTreeMap<u32, Block>, at: u32) -> Option<Found> {
    let text = looked_at(&blocks[&at])?;
    let mut t = Tests { blocks, text, inside: BTreeSet::new(), parts: BTreeMap::new(), texts: Vec::new(), is_divided: false };
    if !t.add(at, true) {
        return None;
    }
    let place = regions(body, at);
    let mut waiting = blocks[&at].end.exits();
    while let Some(next) = waiting.pop() {
        if t.inside.len() < MOST && !t.inside.contains(&next) && regions(body, next) == place && t.add(next, false) {
            waiting.extend(blocks[&next].end.exits());
        }
    }
    if t.texts.len() < 2 {
        return None;
    }
    let other = t.leads(at, Given::Other)?;
    let mut cases: Vec<(u32, Expr)> = Vec::new();
    let string = super::signature::Type::Text;
    if let Some(to) = t.leads(at, Given::Null).filter(|to| *to != other) {
        cases.push((to, Expr::new(Kind::Null, string.clone(), 0)));
    }
    for known in &t.texts {
        let to = t.leads(at, Given::This(known))?;
        if to != other {
            cases.push((to, Expr::new(Kind::Text(known.to_vec()), string.clone(), 0)));
        }
    }
    let targets: BTreeSet<u32> = cases.iter().map(|c| c.0).collect();
    // Tests that the author wrote one by one have what they lead to between
    // them.
    let last = t.inside.last()?;
    if cases.len() < 2 || !t.is_divided && (targets.len() < 2 || targets.iter().any(|to| to < last)) {
        return None;
    }
    // Other code can still need a part of the text.
    let needed = blocks.iter().filter(|(at, _)| !t.inside.contains(at)).any(|(_, b)| b.stmts.iter().chain(b.end.expr()).any(|e| names(e, &t.parts)));
    if needed {
        return None;
    }
    cases.sort_by_key(|c| c.0);
    let (to, values): (Vec<u32>, Vec<Expr>) = cases.into_iter().unzip();
    let place = blocks[&at].end.expr()?.at;
    let what = Expr::new(Kind::Var(text), string.clone(), place);
    let e = Expr::new(Kind::Helper(TEXTS, std::iter::once(what).chain(values).collect()), string, place);
    Some(Found { at, end: End::Switch(e, to, other), parts: t.parts.keys().copied().collect() })
}

/// Puts back each `switch` on texts. Whether there was one.
pub fn restore(body: &Body, lifted: &mut Lifted) -> bool {
    let mut changed = false;
    let places: Vec<u32> = lifted.blocks.keys().copied().collect();
    let mut done: BTreeSet<u32> = BTreeSet::new();
    for at in places {
        if done.contains(&at) {
            continue;
        }
        let Some(found) = find(body, &lifted.blocks, at) else { continue };
        let b = lifted.blocks.get_mut(&found.at).unwrap();
        b.end = found.end;
        b.stmts.retain(|e| assigned(e).is_none_or(|(v, _)| !found.parts.contains(&v)));
        let mut waiting: Vec<u32> = lifted.starts.iter().copied().collect();
        done = lifted.blocks.keys().copied().collect();
        while let Some(at) = waiting.pop() {
            if done.remove(&at) {
                waiting.extend(lifted.blocks[&at].end.exits());
            }
        }
        changed = true;
    }
    changed
}
