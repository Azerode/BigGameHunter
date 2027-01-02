//! What programs ask Linux without going through the C library: the number of
//! the request and its values go in registers.

use super::ir::*;
use super::lift::Lifter;
use super::recent::value;
use crate::image::{Arch, Format, Image};
use crate::x64::{RAX, RBP, RBX, RCX, RDI, RDX, RSI};
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// The function of the C that asks.
pub(super) const REQUEST: &str = "bgh_syscall";

/// Names of the requests, and how many values they receive when it is known.
type Requests = BTreeMap<u64, (&'static str, Option<usize>)>;

const ARCHES: [(&str, Arch); 3] = [("[x64]", Arch::X64), ("[x86]", Arch::X86), ("[arm64]", Arch::Arm64)];

fn requests(arch: Arch) -> Option<&'static Requests> {
    static ALL: OnceLock<Vec<(Arch, Requests)>> = OnceLock::new();
    let all = ALL.get_or_init(|| {
        let mut all: Vec<(Arch, Requests)> = Vec::new();
        for line in include_str!("syscalls.txt").lines() {
            if let Some((_, arch)) = ARCHES.iter().find(|a| a.0 == line) {
                all.push((*arch, Requests::new()));
            }
            let mut words = line.split(' ');
            let (number, name) = (words.next().and_then(|n| n.parse().ok()), words.next());
            if let (Some(number), Some(name), Some((_, list))) = (number, name, all.last_mut()) {
                list.insert(number, (name, words.next().and_then(|n| n.parse().ok())));
            }
        }
        all
    });
    all.iter().find(|a| a.0 == arch).map(|a| &a.1)
}

/// The name of a request and how many values it receives.
pub(super) fn request(image: &Image, number: u64) -> Option<(&'static str, Option<usize>)> {
    requests(image.arch).filter(|_| image.format == Format::Elf)?.get(&number).copied()
}

/// Leaves out the values that a request does not read, once its number is known.
pub(super) fn fix(func: &mut Func, image: &Image) -> bool {
    let mut changed = false;
    func.for_each_expr_mut(&mut |e| {
        e.visit_mut(&mut |e| {
            let Expr::Call(c) = e else { return };
            if c.callee != Callee::Value(REQUEST) {
                return;
            }
            let number = c.args.first().and_then(Expr::as_const);
            if let Some(count) = number.and_then(|n| request(image, n)?.1).filter(|n| n + 1 < c.args.len()) {
                c.args.truncate(count + 1);
                c.guessed_from = c.args.len();
                changed = true;
            }
        })
    });
    changed
}

impl Lifter<'_> {
    /// Asks Linux for something, with the number of the request in a register.
    pub(super) fn ask_system(&mut self, arch: Arch) {
        let (number, values): (u8, &[u8]) = match arch {
            Arch::X64 => (RAX, &[RDI, RSI, RDX, 10, 8, 9]),
            Arch::X86 => (RAX, &[RBX, RCX, RDX, RSI, RDI, RBP]),
            _ => (8, &[0, 1, 2, 3, crate::arm64::location(4), 5]),
        };
        let word = self.func.word;
        let known = self.number_in(number.into());
        let count = known.zip(self.program).and_then(|(n, image)| request(image, n)?.1).unwrap_or(values.len());
        let number = known.map_or(Expr::Var(number.into()), |n| Expr::int(n, word));
        let args = [number].into_iter().chain(values[..count].iter().map(|r| Expr::Var((*r).into()))).collect();
        let result = self.temp(value(REQUEST, args, word, false));
        self.set(if arch == Arch::Arm64 { 0 } else { RAX.into() }, result);
        if arch == Arch::X64 {
            // The processor keeps the address to return to, and the flags, there.
            for r in [RCX.into(), 11] {
                self.set(r, Expr::Unknown(word, 0));
            }
        }
    }

    /// The number that the code just put in a register.
    fn number_in(&self, register: VarId) -> Option<u64> {
        let last = self.stmts.iter().rev().find_map(|s| if let Stmt::Assign(v, e, _) = s { Some(e).filter(|_| *v == register) } else { None })?;
        match last {
            Expr::Const(n, _) => Some(*n),
            Expr::Cast(Cast::Zext, _, _, e) => e.as_const(),
            _ => None,
        }
    }
}
