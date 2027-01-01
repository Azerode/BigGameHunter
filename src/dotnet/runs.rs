//! Runs statements without knowing their values, to check in tests that two
//! forms of the same code do the same things in the same order.

use super::tree::*;
use std::collections::BTreeMap;

/// Longest run.
const STEPS: usize = 400;

enum Went {
    On,
    Break,
    Continue,
    Goto(u32),
    /// What is returned was computed before, but a `finally` still runs.
    Return(u32),
    Stopped,
}

struct Run {
    seed: u64,
    /// The places of what ran, in order.
    trace: Vec<u32>,
    times: BTreeMap<u32, u64>,
    tries: u32,
}

/// What the code does when its conditions have the values that a number gives.
fn run(code: &[Stmt], seed: u64) -> Vec<u32> {
    let mut r = Run { seed, trace: Vec::new(), times: BTreeMap::new(), tries: 0 };
    match r.list(code, 0) {
        Went::Goto(t) => r.trace.extend([u32::MAX, t]),
        Went::Return(at) => r.trace.push(at),
        _ => {}
    }
    r.trace
}

/// A condition without what turns it over, and whether it was turned over.
fn plain(e: &Expr) -> (u32, bool) {
    match &e.kind {
        Kind::Not(x) => {
            let (at, over) = plain(x);
            (at, !over)
        }
        Kind::Compare { test: Test::Ne, .. } => (e.at, true),
        _ => (e.at, false),
    }
}

impl Run {
    /// A number for an expression, another one each time it is computed.
    fn value(&mut self, at: u32) -> u64 {
        self.trace.push(at);
        let times = self.times.entry(at).or_default();
        *times += 1;
        let mut x = self.seed ^ u64::from(at) << 20 ^ *times << 50;
        for _ in 0..3 {
            x = (x ^ x >> 31).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        }
        x >> 40
    }

    fn is_true(&mut self, e: &Expr) -> bool {
        let (at, over) = plain(e);
        (self.value(at) % 2 == 1) != over
    }

    fn list(&mut self, code: &[Stmt], start: usize) -> Went {
        let mut i = start;
        while i < code.len() {
            if self.trace.len() > STEPS {
                return Went::Stopped;
            }
            match self.stmt(&code[i]) {
                Went::On => i += 1,
                Went::Goto(t) => match code.iter().position(|s| matches!(s, Stmt::Label(l) if *l == t)) {
                    Some(place) => {
                        self.trace.push(0);
                        i = place;
                    }
                    None => return Went::Goto(t),
                },
                went => return went,
            }
        }
        Went::On
    }

    /// Runs the body of a loop, and tells how to go on when it must stop.
    fn turn(&mut self, body: &[Stmt]) -> Option<Went> {
        self.trace.push(0);
        match self.list(body, 0) {
            Went::On | Went::Continue => None,
            Went::Break => Some(Went::On),
            went => Some(went),
        }
    }

    fn stmt(&mut self, s: &Stmt) -> Went {
        match s {
            Stmt::Label(_) | Stmt::Local(_) | Stmt::Declare(_, None) => {}
            Stmt::Do(e) | Stmt::Declare(_, Some(e)) => self.trace.push(plain(e).0),
            Stmt::Return(_, at) => return Went::Return(*at),
            Stmt::Throw(_, at) => {
                self.trace.push(*at);
                return Went::Stopped;
            }
            Stmt::Break => return Went::Break,
            Stmt::Continue => return Went::Continue,
            Stmt::Goto(t) => return Went::Goto(*t),
            Stmt::If(c, yes, no) => return if self.is_true(c) { self.list(yes, 0) } else { self.list(no, 0) },
            Stmt::Loop(b) => loop {
                if let Some(went) = self.turn(b) {
                    return went;
                }
                if self.trace.len() > STEPS {
                    return Went::Stopped;
                }
            },
            Stmt::While(c, b) | Stmt::For(_, Some(c), _, b) => {
                let (start, step) = if let Stmt::For(a, _, s, _) = s { (&a[..], &s[..]) } else { (&[][..], &[][..]) };
                self.trace.extend(start.iter().map(|e| e.at));
                while self.is_true(c) {
                    if let Some(went) = self.turn(b) {
                        return went;
                    }
                    self.trace.extend(step.iter().map(|e| e.at));
                    if self.trace.len() > STEPS {
                        return Went::Stopped;
                    }
                }
            }
            Stmt::DoWhile(b, c) => loop {
                if let Some(went) = self.turn(b) {
                    return went;
                }
                if !self.is_true(c) || self.trace.len() > STEPS {
                    return Went::On;
                }
            },
            Stmt::Switch(e, sections) => return self.switch(e, sections),
            Stmt::Try { body, catches, finally, .. } => {
                self.tries += 1;
                // Each answer runs sometimes, instead of the body.
                let which = (self.seed >> (self.tries % 40)) as usize % (catches.len() + 1);
                let went = if which == 0 { self.list(body, 0) } else { self.list(&catches[which - 1].body, 0) };
                if let (Some(f), false) = (finally, matches!(went, Went::Stopped) && self.trace.len() > STEPS) {
                    self.list(f, 0);
                }
                return went;
            }
            s => {
                self.trace.extend(s.exprs().iter().map(|e| e.at));
                for b in s.blocks() {
                    match self.list(b, 0) {
                        Went::On => {}
                        went => return went,
                    }
                }
            }
        }
        Went::On
    }

    fn switch(&mut self, e: &Expr, sections: &[Section]) -> Went {
        let n = (self.value(e.at) % 12) as i64;
        let Some(mut at) = sections.iter().position(|s| s.values.contains(&n)).or_else(|| sections.iter().position(|s| s.default)) else { return Went::On };
        let mut start = 0;
        loop {
            match self.list(&sections[at].body, start) {
                Went::Break => return Went::On,
                Went::On => {
                    self.trace.push(u32::MAX - 1);
                    return Went::Stopped;
                }
                Went::Goto(t) => {
                    let place = |s: &Section| s.body.iter().position(|s| matches!(s, Stmt::Label(l) if *l == t));
                    let Some(i) = sections.iter().position(|s| place(s).is_some()) else { return Went::Goto(t) };
                    self.trace.push(0);
                    (at, start) = (i, place(&sections[i]).unwrap_or(0));
                }
                went => return went,
            }
            if self.trace.len() > STEPS {
                return Went::Stopped;
            }
        }
    }
}

/// Whether two forms of the same code do the same.
pub fn same(a: &[Stmt], b: &[Stmt]) -> bool {
    (1..=40u64).all(|seed| {
        let seed = seed.wrapping_mul(0x1234_5678_9abc_def1);
        let (a, b) = (run(a, seed), run(b, seed));
        let cut = a.len().max(b.len()) > STEPS;
        // A jump or a turn of a loop leaves a zero, so that endless ones stop.
        let clean = |t: Vec<u32>| t.into_iter().filter(|p| *p != 0).collect::<Vec<u32>>();
        let (a, b) = (clean(a), clean(b));
        let n = if cut { a.len().min(b.len()) } else { usize::MAX };
        a.iter().take(n).eq(b.iter().take(n))
    })
}
