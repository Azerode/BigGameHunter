//! Translates the instructions of x64 that came after SSE3: those of AVX, and
//! the ones on ordinary numbers that came with them.
//!
//! Most instructions of AVX do on 32 bytes what an instruction of SSE does on
//! 16, so they become one or two of them. The upper half of a register of 32
//! bytes is the vector register whose number is 16 higher.

use super::ir::*;
use super::lift::Lifter;
use super::pairs::high_half;
use super::vector::{bits, float, join, register, saturate};
use crate::image::Arch;
use crate::x64::*;

/// Distance to the number of the register with the upper half.
pub(super) const UPPER: usize = 16;

/// Number given to what a register held before the instruction changes it.
pub(super) const BEFORE: usize = 200;

/// Whether only a processor with AVX or BMI has this instruction.
pub(super) fn is_recent(i: &Insn) -> bool {
    i.vex.is_some() || matches!(i.name, "andn" | "blsr" | "blsmsk" | "blsi" | "bzhi" | "pext" | "pdep" | "mulx" | "bextr" | "shlx" | "sarx" | "shrx" | "rorx")
}

/// Conditions of SSE are between 0 and 7, and there are 16 with AVX.
pub(super) fn float_test(by: u64, size: u8, a: Expr, b: Expr) -> Expr {
    let test = |op, a: &Expr, b: &Expr| Expr::bin(op, size, a.clone(), b.clone());
    let either = || Expr::bin(Bin::LogOr, 1, test(Bin::FEq, &a, &b), test(Bin::FUnordered, &a, &b));
    let not = |e| Expr::un(Un::LogNot, 1, e);
    match by & 15 {
        0 => test(Bin::FEq, &a, &b),
        1 => test(Bin::FLt, &a, &b),
        2 => test(Bin::FLe, &a, &b),
        3 => test(Bin::FUnordered, &a, &b),
        4 => not(test(Bin::FEq, &a, &b)),
        5 => not(test(Bin::FLt, &a, &b)),
        6 => not(test(Bin::FLe, &a, &b)),
        7 => not(test(Bin::FUnordered, &a, &b)),
        8 => either(),
        9 => not(test(Bin::FLe, &b, &a)),
        10 => not(test(Bin::FLt, &b, &a)),
        11 => Expr::int(0, 1),
        12 => not(either()),
        13 => test(Bin::FLe, &b, &a),
        14 => test(Bin::FLt, &b, &a),
        _ => Expr::int(1, 1),
    }
}

/// A calculation that C has no operator for.
pub(super) fn value(name: &'static str, args: Vec<Expr>, size: u8, float: bool) -> Expr {
    let guessed_from = args.len();
    let call = Call { site: 0, callee: Callee::Value(name), args, types: Vec::new(), guessed_from, size, float, result: None };
    Expr::Call(Box::new(call))
}

/// Eight bytes chosen among 16, given as two halves, when the choice is known.
fn shuffled(halves: [&Expr; 2], choice: u64) -> Expr {
    let choice = choice.to_le_bytes();
    let part = |from: u8, size: u8| {
        let half = halves[usize::from(from / 8 & 1)].clone();
        let shift = u64::from(from % 8) * 8;
        Expr::cast(Cast::Trunc, 8, size, if shift == 0 { half } else { Expr::bin(Bin::Shr, 8, half, Expr::int(shift, 8)) })
    };
    // Bytes that stay together are one number, which can have them reversed.
    let whole = |wanted: &[u8]| -> Option<Expr> {
        let size = wanted.len() as u8;
        if wanted.iter().all(|b| b & 0x80 != 0) {
            return Some(Expr::int(0, size));
        }
        let low = wanted.iter().map(|b| b & 15).min()?;
        let follows = |reversed: bool| {
            let place = |i: u8| low + if reversed { size - 1 - i } else { i };
            low % size == 0 && wanted.iter().zip(0..).all(|(b, i)| b & 0x80 == 0 && b & 15 == place(i))
        };
        if follows(false) {
            return Some(part(low, size));
        }
        follows(true).then(|| match size {
            2 => Expr::bin(Bin::Rol, 2, part(low, 2), Expr::int(8, 2)),
            _ => Expr::un(Un::Bswap, size, part(low, size)),
        })
    };
    let units = [8usize, 4, 2, 1].into_iter().find_map(|size| {
        let parts: Option<Vec<Expr>> = choice.chunks(size).map(whole).collect();
        Some((parts?, size as u8))
    });
    units.map_or(Expr::int(0, 8), |(parts, size)| join(&parts, size))
}

/// What a calculation gives when the values that decide its form are known.
pub(super) fn known_value(c: &Call) -> Option<Expr> {
    let Callee::Value(name) = c.callee else { return None };
    match (name, &c.args[..]) {
        ("bgh_shuffle", [low, high, choice]) => Some(shuffled([low, high], choice.as_const()?)),
        ("bgh_extract", [x, control]) => {
            let control = control.as_const()?;
            let (start, count, all) = (control & 0xff, control >> 8 & 0xff, u64::from(c.size) * 8);
            if start >= all || count == 0 {
                return Some(Expr::int(0, c.size));
            }
            let moved = Expr::bin(Bin::Shr, c.size, x.clone(), Expr::int(start, c.size));
            Some(if count >= all { moved } else { Expr::bin(Bin::And, c.size, moved, Expr::int((1 << count) - 1, c.size)) })
        }
        _ => None,
    }
}

impl Lifter<'_> {
    /// Half of the 16 bytes of a vector register.
    pub(super) fn half(&self, n: usize, high: bool) -> Expr {
        match n.checked_sub(BEFORE) {
            Some(n) => self.before.get(n / UPPER * 2 + usize::from(high)).cloned().unwrap_or(Expr::Unknown(8, 0)),
            None => Expr::Var(n + if high { VECTOR_HIGH } else { VECTOR }),
        }
    }

    /// The first values of `size` bytes of an operand, from one or two registers
    /// or from memory.
    fn values(&mut self, o: &Operand, size: u8, count: u8) -> Option<Vec<Expr>> {
        if let Some(n) = register(o) {
            return Some((0..count).map(|i| {
                let offset = i * size;
                self.lane(n + usize::from(offset / 16) * UPPER, offset % 16 / size, size)
            }).collect());
        }
        let Operand::Mem(m) = o else { return None };
        if m.segment.is_some() {
            return None;
        }
        let addr = self.address(m);
        let at = |i: u8| if i == 0 { addr.clone() } else { self.after(addr.clone(), self.word(u64::from(i * size))) };
        let places: Vec<Expr> = (0..count).map(at).collect();
        Some(places.into_iter().map(|a| self.temp(Expr::load(a, size))).collect())
    }

    /// Sets a register, one or two times 16 bytes. AVX clears what follows.
    fn set_values(&mut self, n: usize, size: u8, values: Vec<Expr>, clears: bool) {
        let each = usize::from(16 / size);
        let values: Vec<Expr> = values.into_iter().map(|v| self.temp(v)).collect();
        let mut parts: Vec<Vec<Expr>> = values.chunks(each).map(<[Expr]>::to_vec).collect();
        parts[0].resize(each, Expr::int(0, size));
        let more = parts.len() > 1;
        for (part, values) in parts.into_iter().enumerate() {
            self.set_lanes(n + part * UPPER, size, values);
        }
        if clears && !more {
            self.clear_upper(n);
        }
    }

    fn clear_upper(&mut self, n: usize) {
        self.set(VECTOR + UPPER + n, Expr::int(0, 8));
        self.set(VECTOR_HIGH + UPPER + n, Expr::int(0, 8));
    }

    /// Returns false when the instruction is not supported.
    pub(super) fn recent(&mut self, i: &Insn) -> bool {
        let start = self.stmts.len();
        let mut done = self.on_numbers(i).or_else(|| self.across(i));
        if done.is_none() {
            self.stmts.truncate(start);
            done = if i.vex.is_some() { self.by_halves(i) } else { self.on_half(i) };
        }
        self.before.clear();
        if done.is_none() {
            self.stmts.truncate(start);
        }
        done.is_some()
    }

    /// Does an instruction of AVX as one or two instructions of SSE.
    fn by_halves(&mut self, i: &Insn) -> Option<()> {
        let vex = i.vex?;
        let to = register(i.operands.first()?);
        let (first, rest) = if vex.three { (Some(i.operands[1]), &i.operands[2..]) } else { (None, &i.operands[1..]) };
        let mut rest = rest.to_vec();
        let first = first.as_ref().and_then(register);
        // The usual ways to fill a register with ones or zeros do not read any.
        let fills = ["pxor", "xorp", "pcmpeq", "pcmpgt", "psub"].iter().any(|n| i.name.starts_with(n)) && !i.name.starts_with("psubs") && !i.name.starts_with("psubus");
        let fills = fills && first.is_some() && rest.first().and_then(register) == first;
        let same = |o: &Operand| register(o).is_some() && register(o) == to;
        if fills {
            rest[0] = i.operands[0];
        } else if first.is_some() && first != to && rest.iter().any(same) {
            // The first value takes the place of the other one.
            let n = to?;
            let count = if vex.wide { 4 } else { 2 };
            self.before = (0..count).map(|q| self.half(n + q / 2 * UPPER, q % 2 == 1)).collect();
            self.before = std::mem::take(&mut self.before).into_iter().map(|e| self.temp(e)).collect();
            for o in rest.iter_mut().filter(|o| same(o)) {
                if let Operand::Reg(r) = o {
                    r.num = BEFORE as u8;
                }
            }
        }
        // What only writes the lowest number keeps the rest of the first value.
        let only_low = ["sqrts", "rcps", "rsqrts", "rounds", "cvts", "movs"].iter().any(|n| i.name.starts_with(n));
        for part in 0..if vex.wide { 2 } else { 1 } {
            let within = |o: &Operand| match *o {
                Operand::Reg(r) if r.class == RegClass::Vector && r.size == 32 => {
                    Operand::Reg(Reg { num: r.num + (part * UPPER) as u8, size: 16, ..r })
                }
                Operand::Mem(m) if m.size == 32 => Operand::Mem(Mem { size: 16, disp: m.disp + 16 * part as i64, ..m }),
                Operand::Imm(v) => Operand::Imm(match i.name {
                    "blendps" | "pblendd" => v >> (4 * part) & 15,
                    "blendpd" | "shufpd" | "permilpd" => v >> (2 * part) & 3,
                    _ => v,
                }),
                other => other,
            };
            if let (Some(n), Some(first), false) = (to, first, fills || first == to) {
                let (n, first) = (n + part * UPPER, first + part * UPPER);
                if !only_low {
                    let low = self.half(first, false);
                    self.set(VECTOR + n, low);
                }
                let high = self.half(first, true);
                self.set(VECTOR_HIGH + n, high);
            }
            let operands = [within(&i.operands[0])].into_iter().chain(rest.iter().map(within)).collect();
            let half = Insn { operands, vex: None, ..i.clone() };
            if !self.vector(&half) && !self.packed(&half) {
                self.on_half(&half)?;
            }
        }
        if let (Some(n), false) = (to, vex.wide) {
            self.clear_upper(n);
        }
        Some(())
    }

    /// Instructions whose result mixes the two halves of 32 bytes, or that have
    /// operands of different sizes.
    fn across(&mut self, i: &Insn) -> Option<()> {
        if matches!(i.name, "vzeroupper" | "vzeroall") {
            for n in 0..if self.func.word == 8 { 16 } else { 8 } {
                if i.name == "vzeroall" {
                    self.set(VECTOR + n, Expr::int(0, 8));
                    self.set(VECTOR_HIGH + n, Expr::int(0, 8));
                }
                self.clear_upper(n);
            }
            return Some(());
        }
        let (wide, clears) = (i.vex.is_some_and(|v| v.wide), i.vex.is_some());
        let bytes: u8 = if wide { 32 } else { 16 };
        let (x, y) = (*i.operands.first()?, *i.operands.get(1)?);
        let imm = match i.operands.last() {
            Some(Operand::Imm(v)) => *v as u64 & 0xff,
            _ => 0,
        };
        if i.name == "ptest" {
            let (a, b) = (self.values(&x, 8, bytes / 8)?, self.values(&y, 8, bytes / 8)?);
            let b: Vec<Expr> = b.into_iter().map(|e| self.temp(e)).collect();
            let all = |parts: Vec<Expr>| parts.into_iter().reduce(|a, b| Expr::bin(Bin::Or, 8, a, b));
            let common = if x == y { b.clone() } else { a.iter().zip(&b).map(|(a, b)| Expr::bin(Bin::And, 8, a.clone(), b.clone())).collect() };
            let missing = a.into_iter().zip(b).map(|(a, b)| Expr::bin(Bin::And, 8, Expr::un(Un::Not, 8, a), b)).collect();
            let (common, missing) = (all(common)?, if x == y { Expr::int(0, 8) } else { all(missing)? });
            let common = self.temp(common);
            self.flags(FlagOp::Zeros, 8, common, missing, Expr::int(0, 8));
            return Some(());
        }
        if wide && matches!(i.name, "pmovmskb" | "movmskps" | "movmskpd") {
            let (Operand::Reg(to), Operand::Reg(from)) = (x, y) else { return None };
            let count = match i.name {
                "pmovmskb" => 16,
                "movmskps" => 4,
                _ => 2,
            };
            let word = self.func.word;
            let mut parts = Vec::new();
            for part in 0..2 {
                let from = Reg { num: from.num + part * UPPER as u8, size: 16, ..from };
                let half = Insn { operands: vec![x, Operand::Reg(from)], vex: None, ..i.clone() };
                self.packed(&half).then_some(())?;
                parts.push(self.temp(Expr::cast(Cast::Trunc, word, 4, Expr::Var(to.num.into()))));
            }
            let high = Expr::bin(Bin::Shl, 4, parts.pop()?, Expr::int(count, 4));
            self.write(&x, Expr::bin(Bin::Or, 4, parts.pop()?, high));
            return Some(());
        }
        if let Some(high) = i.name.strip_prefix("extract").filter(|n| n.ends_with("128")).map(|_| imm as usize & 1) {
            let n = register(&y)? + high * UPPER;
            let parts = vec![self.half(n, false), self.half(n, true)];
            if let Some(to) = register(&x) {
                self.set_values(to, 8, parts, true);
            } else if let Operand::Mem(m) = x {
                let a = self.address(&m);
                let second = self.after(a.clone(), self.word(8));
                for (addr, value) in [a, second].into_iter().zip(parts) {
                    self.stmts.push(Stmt::Store { addr, size: 8, float: false, value, from: Origins::default() });
                }
            }
            return Some(());
        }
        let n = register(&x)?;
        let (size, out): (u8, Vec<Expr>) = match i.name {
            name if name.starts_with("pmovsx") || name.starts_with("pmovzx") => {
                let of = |letter: u8| 1u8 << b"bwdq".iter().position(|l| *l == letter).unwrap_or(0);
                let (from, to) = (of(name.as_bytes()[6]), of(name.as_bytes()[7]));
                let kind = if name.as_bytes()[4] == b's' { Cast::Sext } else { Cast::Zext };
                (to, self.values(&y, from, bytes / to)?.into_iter().map(|e| Expr::cast(kind, from, to, e)).collect())
            }
            "cvtdq2pd" | "cvtps2pd" if wide => {
                let convert = |e: Expr| match i.name {
                    "cvtdq2pd" => Expr::cast(Cast::SIntToFloat, 4, 8, e),
                    _ => Expr::cast(Cast::FloatToFloat, 4, 8, float(e, 4)),
                };
                (8, self.values(&y, 4, 4)?.into_iter().map(|e| bits(convert(e), 8)).collect())
            }
            "cvtpd2ps" | "cvttpd2dq" | "cvtpd2dq" if wide => {
                let convert = |e: Expr| match i.name {
                    "cvtpd2ps" => bits(Expr::cast(Cast::FloatToFloat, 8, 4, e), 4),
                    "cvttpd2dq" => Expr::cast(Cast::FloatToInt, 8, 4, e),
                    _ => Expr::cast(Cast::FloatRound, 8, 4, e),
                };
                (4, self.values(&y, 8, 4)?.into_iter().map(|e| convert(float(e, 8))).collect())
            }
            "broadcastf128" | "broadcasti128" => {
                let half = self.values(&y, 8, 2)?;
                (8, half.iter().chain(&half).cloned().collect())
            }
            "broadcastss" | "broadcastsd" | "pbroadcastb" | "pbroadcastw" | "pbroadcastd" | "pbroadcastq" => {
                let size = match i.name {
                    "pbroadcastb" => 1,
                    "pbroadcastw" => 2,
                    "broadcastss" | "pbroadcastd" => 4,
                    _ => 8,
                };
                let one = self.values(&y, size, 1)?.pop()?;
                let one = self.temp(one);
                (size, vec![one; usize::from(bytes / size)])
            }
            "insertf128" | "inserti128" => {
                let (mut all, part) = (self.values(&y, 8, 4)?, self.values(i.operands.get(2)?, 8, 2)?);
                let at = (imm as usize & 1) * 2;
                all.splice(at..at + 2, part);
                (8, all)
            }
            "perm2f128" | "perm2i128" => {
                let mut all = self.values(&y, 8, 4)?;
                all.extend(self.values(i.operands.get(2)?, 8, 4)?);
                let pick = |by: u64| {
                    let at = (by & 3) as usize * 2;
                    if by & 8 != 0 { vec![Expr::int(0, 8); 2] } else { all[at..at + 2].to_vec() }
                };
                (8, [pick(imm & 15), pick(imm >> 4)].concat())
            }
            "permq" | "permpd" => {
                let all = self.values(&y, 8, 4)?;
                (8, (0..4).map(|k| all[(imm >> (2 * k)) as usize & 3].clone()).collect())
            }
            "permd" | "permps" => {
                let choice = self.values(&y, 4, 8)?;
                let all = self.values(i.operands.get(2)?, 8, 4)?;
                let all: Vec<Expr> = all.into_iter().map(|e| self.temp(e)).collect();
                let pick = |by: Expr| value("bgh_permute", all.iter().cloned().chain([by]).collect(), 4, false);
                (4, choice.into_iter().map(pick).collect())
            }
            "psllvd" | "psllvq" | "psrlvd" | "psrlvq" | "psravd" => {
                let size = if i.name.ends_with('d') { 4 } else { 8 };
                let (a, by) = (self.values(&y, size, bytes / size)?, self.values(i.operands.get(2)?, size, bytes / size)?);
                let width = u64::from(size) * 8;
                let mut out = Vec::new();
                for (a, by) in a.into_iter().zip(by) {
                    let by = self.temp(by);
                    let small = Expr::bin(Bin::ULt, size, by.clone(), Expr::int(width, size));
                    let select = |a, b| Expr::Select(Box::new(small.clone()), Box::new(a), Box::new(b), size);
                    out.push(match &i.name[..4] {
                        "psll" => select(Expr::bin(Bin::Shl, size, a, by), Expr::int(0, size)),
                        "psrl" => select(Expr::bin(Bin::Shr, size, a, by), Expr::int(0, size)),
                        _ => Expr::bin(Bin::Sar, size, a, select(by, Expr::int(width - 1, size))),
                    });
                }
                (size, out)
            }
            name if name.starts_with("fm") || name.starts_with("fn") => return self.fused(i, n, bytes),
            _ => return None,
        };
        self.set_values(n, size, out, clears);
        Some(())
    }

    /// `a * b + c`, rounded once.
    fn fused(&mut self, i: &Insn, n: usize, bytes: u8) -> Option<()> {
        let digits = i.name.find(|c: char| c.is_ascii_digit())?;
        let (kind, order, types) = (&i.name[..digits], &i.name[digits..digits + 3], &i.name[digits + 3..]);
        let size = if types.ends_with('s') { 4 } else { 8 };
        let single = types.starts_with('s');
        let count = if single { 1 } else { bytes / size };
        let mut all = Vec::new();
        for o in i.operands.get(..3)? {
            all.push(self.values(o, size, count)?);
        }
        // The digits are the places of the operands in the calculation.
        let place = |k: usize| usize::from(order.as_bytes()[k] - b'1');
        let (a, b, c) = (&all[place(0)], &all[place(1)], &all[place(2)]);
        let less = |e: Expr, yes: bool| if yes { Expr::un(Un::FNeg, size, e) } else { e };
        let name = if size == 4 { "fmaf" } else { "fma" };
        let out: Vec<Expr> = (0..usize::from(count))
            .map(|k| {
                let subtracts = match kind {
                    "fmaddsub" => k % 2 == 0,
                    "fmsubadd" => k % 2 == 1,
                    _ => kind.ends_with("sub"),
                };
                let of = |v: &[Expr]| float(v[k].clone(), size);
                let args = vec![less(of(a), kind.starts_with("fn")), of(b), less(of(c), subtracts)];
                bits(value(name, args, size, true), size)
            })
            .collect();
        if single {
            let low = self.temp(out.into_iter().next()?);
            self.set(VECTOR + n, Expr::cast(Cast::Zext, size, 8, low));
            self.clear_upper(n);
        } else {
            self.set_values(n, size, out, true);
        }
        Some(())
    }

    /// The bytes of an operand that nothing changes while the program runs.
    fn fixed(&self, o: &Operand) -> Option<[u64; 2]> {
        let Operand::Mem(m) = o else { return None };
        let image = self.program.filter(|i| m.rip && m.segment.is_none() && i.is_kept(m.disp as u64))?;
        Some([image.read_uint(m.disp as u64, 8)?, image.read_uint(m.disp as u64 + 8, 8)?])
    }

    /// Two vectors of 16 bytes as four numbers, for the calculations that have a
    /// function of their own.
    fn four(&mut self, x: &Operand, y: &Operand) -> Option<Vec<Expr>> {
        let mut all = self.values(x, 8, 2)?;
        all.extend(self.values(y, 8, 2)?);
        Some(all.into_iter().map(|e| self.temp(e)).collect())
    }

    /// Instructions on 16 bytes, where the result replaces the first value.
    fn on_half(&mut self, i: &Insn) -> Option<()> {
        let (x, y) = (*i.operands.first()?, *i.operands.get(1)?);
        let imm = match i.operands.last() {
            Some(Operand::Imm(v)) => *v as u64 & 0xff,
            _ => 0,
        };
        let name = i.name;
        // Parts of a vector that go to memory or to a general register.
        if let Some(size) = match name {
            "pextrb" => Some(1u8),
            "pextrw" => Some(2),
            "pextrd" | "extractps" => Some(4),
            "pextrq" => Some(8),
            _ => None,
        } {
            let lane = self.lane(register(&y)?, imm as u8 & (16 / size - 1), size);
            let value = if let Operand::Reg(r) = x { Expr::cast(Cast::Zext, size, r.size, lane) } else { lane };
            self.write(&x, value);
            return Some(());
        }
        let n = register(&x)?;
        if let Some(size) = match name {
            "pinsrb" => Some(1u8),
            "pinsrd" => Some(4),
            "pinsrq" => Some(8),
            _ => None,
        } {
            let mut lanes = self.values(&x, size, 16 / size)?;
            let value = self.read(&y, if let Operand::Mem(m) = y { m.size } else { size.max(4) });
            let from = self.func.size_of(&value);
            lanes[imm as usize & (usize::from(16 / size) - 1)] = Expr::cast(Cast::Trunc, from, size, value);
            self.set_lanes(n, size, lanes);
            return Some(());
        }
        if matches!(name, "roundss" | "roundsd" | "roundps" | "roundpd") {
            let size = if name.ends_with('s') { 4 } else { 8 };
            let how = match imm & 7 {
                1 => Un::FFloor,
                2 => Un::FCeil,
                3 => Un::FTrunc,
                _ => Un::FNearest,
            };
            let round = |e| bits(Expr::un(how, size, float(e, size)), size);
            if name.starts_with("rounds") {
                let low = self.vector_bits(&y, size);
                self.set(VECTOR + n, Expr::cast(Cast::Zext, size, 8, round(low)));
            } else {
                let out = self.values(&y, size, 16 / size)?.into_iter().map(round).collect();
                self.set_lanes(n, size, out);
            }
            return Some(());
        }
        if let Some((size, out)) = self.rearranged(name, &x, &y, i.operands.get(2), imm).or_else(|| self.combined(name, &x, &y)) {
            self.set_lanes(n, size, out);
            return Some(());
        }
        // Calculations with a function of their own, that gives one half.
        let third = i.operands.get(2).filter(|o| register(o).is_some());
        let (function, args) = match name {
            "aesenc" => ("bgh_aes_encrypt", self.four(&x, &y)?),
            "aesenclast" => ("bgh_aes_encrypt_last", self.four(&x, &y)?),
            "aesdec" => ("bgh_aes_decrypt", self.four(&x, &y)?),
            "aesdeclast" => ("bgh_aes_decrypt_last", self.four(&x, &y)?),
            "aesimc" => ("bgh_aes_invert_key", self.values(&y, 8, 2)?),
            "aeskeygenassist" => {
                let mut all = self.values(&y, 8, 2)?;
                all.push(Expr::int(imm, 4));
                ("bgh_aes_key", all)
            }
            "sha256msg1" => ("bgh_sha256_message1", self.four(&x, &y)?),
            "sha256msg2" => ("bgh_sha256_message2", self.four(&x, &y)?),
            "sha1msg1" => ("bgh_sha1_message1", self.four(&x, &y)?),
            "sha1msg2" => ("bgh_sha1_message2", self.four(&x, &y)?),
            "sha1nexte" => ("bgh_sha1_next", self.four(&x, &y)?),
            "sha1rnds4" => {
                let mut all = self.four(&x, &y)?;
                all.push(Expr::int(imm & 3, 4));
                ("bgh_sha1_rounds", all)
            }
            "sha256rnds2" => {
                let mut all = self.four(&x, &y)?;
                let low = self.half(register(third?)?, false);
                all.push(self.temp(low));
                ("bgh_sha256_rounds", all)
            }
            "pclmulqdq" => {
                let (a, b) = (self.values(&x, 8, 2)?, self.values(&y, 8, 2)?);
                ("bgh_carryless", vec![a[imm as usize & 1].clone(), b[imm as usize >> 4 & 1].clone()])
            }
            _ => return None,
        };
        let args: Vec<Expr> = args.into_iter().map(|e| self.temp(e)).collect();
        let out = [0, 1].map(|half| value(function, args.iter().cloned().chain([Expr::int(half, 4)]).collect(), 8, false));
        self.set_lanes(n, 8, out.to_vec());
        Some(())
    }

    /// Instructions that move values, or that choose between two of them.
    fn rearranged(&mut self, name: &str, x: &Operand, y: &Operand, z: Option<&Operand>, imm: u64) -> Option<(u8, Vec<Expr>)> {
        Some(match name {
            "pshufb" => {
                let from = self.values(x, 8, 2)?;
                let from: Vec<Expr> = from.into_iter().map(|e| self.temp(e)).collect();
                if let Some(choice) = self.fixed(y) {
                    return Some((8, choice.map(|c| shuffled([&from[0], &from[1]], c)).to_vec()));
                }
                let choice = self.values(y, 8, 2)?;
                (8, choice.into_iter().map(|c| value("bgh_shuffle", vec![from[0].clone(), from[1].clone(), c], 8, false)).collect())
            }
            "palignr" => {
                // Whole values stay whole when the distance allows it.
                let size = [8u8, 4, 2].into_iter().find(|s| imm % u64::from(*s) == 0).unwrap_or(1);
                let mut all = self.values(y, size, 16 / size)?;
                all.extend(self.values(x, size, 16 / size)?);
                let count = usize::from(16 / size);
                let zeros = std::iter::repeat_n(Expr::int(0, size), count);
                (size, all.into_iter().skip(imm as usize / usize::from(size)).chain(zeros).take(count).collect())
            }
            "permilps" if z.is_some() => {
                let from = self.values(y, 4, 4)?;
                (4, (0..4).map(|k| from[(imm >> (2 * k)) as usize & 3].clone()).collect())
            }
            "permilpd" if z.is_some() => {
                let from = self.values(y, 8, 2)?;
                (8, (0..2).map(|k| from[(imm >> k) as usize & 1].clone()).collect())
            }
            "blendps" | "blendpd" | "pblendw" | "pblendd" => {
                let size = match name {
                    "pblendw" => 2,
                    "blendpd" => 8,
                    _ => 4,
                };
                let (a, b) = (self.values(x, size, 16 / size)?, self.values(y, size, 16 / size)?);
                (size, a.into_iter().zip(b).enumerate().map(|(k, (a, b))| if imm >> k & 1 == 1 { b } else { a }).collect())
            }
            "blendvps" | "blendvpd" | "pblendvb" => {
                let size = match name {
                    "pblendvb" => 1,
                    "blendvpd" => 8,
                    _ => 4,
                };
                let count = 16 / size;
                let (a, b, by) = (self.values(x, size, count)?, self.values(y, size, count)?, self.values(z?, size, count)?);
                let pick = |((a, b), by)| {
                    let set = Expr::bin(Bin::SLt, size, by, Expr::int(0, size));
                    Expr::Select(Box::new(set), Box::new(b), Box::new(a), size)
                };
                (size, a.into_iter().zip(b).zip(by).map(pick).collect())
            }
            "insertps" => {
                let mut out = self.values(x, 4, 4)?;
                let one = match register(y) {
                    Some(r) => self.lane(r, (imm >> 6) as u8, 4),
                    None => self.vector_bits(y, 4),
                };
                out[(imm >> 4) as usize & 3] = one;
                let cleared = out.iter_mut().enumerate().filter(|(k, _)| imm >> k & 1 == 1);
                cleared.for_each(|(_, e)| *e = Expr::int(0, 4));
                (4, out)
            }
            _ => return None,
        })
    }

    /// Instructions that calculate each value of the result from several ones.
    fn combined(&mut self, name: &str, x: &Operand, y: &Operand) -> Option<(u8, Vec<Expr>)> {
        let select = |c: Expr, a: Expr, b: Expr, size| Expr::Select(Box::new(c), Box::new(a), Box::new(b), size);
        Some(match name {
            "pabsb" | "pabsw" | "pabsd" => {
                let size = match name {
                    "pabsb" => 1,
                    "pabsw" => 2,
                    _ => 4,
                };
                let of = self.values(y, size, 16 / size)?;
                let of: Vec<Expr> = of.into_iter().map(|e| self.temp(e)).collect();
                let positive = |e: Expr| select(Expr::bin(Bin::SLt, size, e.clone(), Expr::int(0, size)), Expr::un(Un::Neg, size, e.clone()), e, size);
                (size, of.into_iter().map(positive).collect())
            }
            "psignb" | "psignw" | "psignd" => {
                let size = match name {
                    "psignb" => 1,
                    "psignw" => 2,
                    _ => 4,
                };
                let (a, by) = (self.values(x, size, 16 / size)?, self.values(y, size, 16 / size)?);
                let mut out = Vec::new();
                for (a, by) in a.into_iter().zip(by) {
                    let (a, by) = (self.temp(a), self.temp(by));
                    let zero = Expr::int(0, size);
                    let same = select(Expr::bin(Bin::Eq, size, by.clone(), zero.clone()), zero.clone(), a.clone(), size);
                    out.push(select(Expr::bin(Bin::SLt, size, by, zero), Expr::un(Un::Neg, size, a), same, size));
                }
                (size, out)
            }
            "phaddw" | "phaddd" | "phsubw" | "phsubd" | "phaddsw" | "phsubsw" => {
                let size = if name.ends_with('d') { 4 } else { 2 };
                let op = if name.starts_with("phadd") { Bin::Add } else { Bin::Sub };
                let mut all = self.values(x, size, 16 / size)?;
                all.extend(self.values(y, size, 16 / size)?);
                let limited = name.ends_with("sw");
                let mut out = Vec::new();
                for pair in all.chunks(2) {
                    out.push(if limited {
                        let wide = |e: &Expr| Expr::cast(Cast::Sext, 2, 4, e.clone());
                        let sum = self.temp(Expr::bin(op, 4, wide(&pair[0]), wide(&pair[1])));
                        saturate(sum, 4, 2, true)
                    } else {
                        Expr::bin(op, size, pair[0].clone(), pair[1].clone())
                    });
                }
                (size, out)
            }
            "pmaddubsw" => {
                let (a, b) = (self.values(x, 1, 16)?, self.values(y, 1, 16)?);
                let product = |k: usize| {
                    let (a, b) = (Expr::cast(Cast::Zext, 1, 4, a[k].clone()), Expr::cast(Cast::Sext, 1, 4, b[k].clone()));
                    Expr::bin(Bin::Mul, 4, a, b)
                };
                let sums: Vec<Expr> = (0..8).map(|k| Expr::bin(Bin::Add, 4, product(2 * k), product(2 * k + 1))).collect();
                (2, sums.into_iter().map(|s| saturate(self.temp(s), 4, 2, true)).collect())
            }
            "pmulhrsw" => {
                let (a, b) = (self.values(x, 2, 8)?, self.values(y, 2, 8)?);
                let wide = |e: Expr| Expr::cast(Cast::Sext, 2, 4, e);
                let round = |(a, b)| {
                    let product = Expr::bin(Bin::Sar, 4, Expr::bin(Bin::Mul, 4, wide(a), wide(b)), Expr::int(14, 4));
                    let half = Expr::bin(Bin::Add, 4, product, Expr::int(1, 4));
                    Expr::cast(Cast::Trunc, 4, 2, Expr::bin(Bin::Sar, 4, half, Expr::int(1, 4)))
                };
                (2, a.into_iter().zip(b).map(round).collect())
            }
            "pmuldq" => {
                let (a, b) = (self.values(x, 4, 4)?, self.values(y, 4, 4)?);
                let wide = |e: &Expr| Expr::cast(Cast::Sext, 4, 8, e.clone());
                (8, [0, 2].map(|k| Expr::bin(Bin::Mul, 8, wide(&a[k]), wide(&b[k]))).to_vec())
            }
            "psadbw" => {
                let (a, b) = (self.values(x, 8, 2)?, self.values(y, 8, 2)?);
                (8, a.into_iter().zip(b).map(|(a, b)| value("bgh_distance", vec![a, b], 8, false)).collect())
            }
            "paddsb" | "paddsw" | "psubsb" | "psubsw" | "paddusb" | "paddusw" | "pavgb" | "pavgw" => {
                let size = if name.ends_with('b') { 1 } else { 2 };
                let signed = matches!(name, "paddsb" | "paddsw" | "psubsb" | "psubsw");
                let wide = |e| Expr::cast(if signed { Cast::Sext } else { Cast::Zext }, size, 4, e);
                let (a, b) = (self.values(x, size, 16 / size)?, self.values(y, size, 16 / size)?);
                let op = if name.starts_with("psub") { Bin::Sub } else { Bin::Add };
                let mut out = Vec::new();
                for (a, b) in a.into_iter().zip(b) {
                    let sum = Expr::bin(op, 4, wide(a), wide(b));
                    out.push(if name.starts_with("pavg") {
                        let more = Expr::bin(Bin::Add, 4, sum, Expr::int(1, 4));
                        Expr::cast(Cast::Trunc, 4, size, Expr::bin(Bin::Shr, 4, more, Expr::int(1, 4)))
                    } else {
                        let sum = self.temp(sum);
                        saturate(sum, 4, size, signed)
                    });
                }
                (size, out)
            }
            // The processor only gives the first digits of these two.
            "rcpps" | "rsqrtps" => {
                let of = self.values(y, 4, 4)?;
                (4, of.into_iter().map(|e| inverse(name, e)).collect())
            }
            "rcpss" | "rsqrtss" => {
                let low = self.vector_bits(y, 4);
                let mut out = self.values(x, 4, 4)?;
                out[0] = inverse(name, low);
                (4, out)
            }
            _ => return None,
        })
    }

    /// Instructions on general registers.
    fn on_numbers(&mut self, i: &Insn) -> Option<()> {
        let size = i.size;
        let word = self.func.word;
        match i.name {
            "cpuid" => {
                let of = |r: u8| Expr::cast(Cast::Trunc, word, 4, Expr::Var(r.into()));
                let (leaf, part) = (self.temp(of(RAX)), self.temp(of(RCX)));
                for (n, r) in [RAX, RBX, RCX, RDX].into_iter().enumerate() {
                    let one = value("bgh_cpuid", vec![leaf.clone(), part.clone(), Expr::int(n as u64, 4)], 4, false);
                    self.set(r.into(), Expr::cast(Cast::Zext, 4, word, one));
                }
                return Some(());
            }
            "syscall" => {
                self.ask_system(Arch::X64);
                return Some(());
            }
            "int" if matches!(i.operands[..], [Operand::Imm(n)] if n & 0xff == 0x80) && word == 4 => {
                self.ask_system(Arch::X86);
                return Some(());
            }
            "xgetbv" | "rdtsc" | "rdtscp" => {
                let all = if i.name == "xgetbv" {
                    value("bgh_xgetbv", vec![Expr::cast(Cast::Trunc, word, 4, Expr::Var(RCX.into()))], 8, false)
                } else {
                    value("bgh_clock", Vec::new(), 8, false)
                };
                let all = self.temp(all);
                let high = Expr::bin(Bin::Shr, 8, all.clone(), Expr::int(32, 8));
                self.set(RAX.into(), Expr::cast(Cast::Zext, 4, word, Expr::cast(Cast::Trunc, 8, 4, all)));
                self.set(RDX.into(), Expr::cast(Cast::Zext, 4, word, Expr::cast(Cast::Trunc, 8, 4, high)));
                if i.name == "rdtscp" {
                    self.set(RCX.into(), Expr::Unknown(word, 0));
                }
                return Some(());
            }
            "rdrand" | "rdseed" => {
                let one = self.temp(value("bgh_random", Vec::new(), 8, false));
                self.write(&i.operands[0], Expr::cast(Cast::Trunc, 8, size, one));
                // It can fail, and says so in the carry.
                self.flags(FlagOp::Bit, 1, Expr::int(1, 1), Expr::int(0, 1), Expr::int(1, 1));
                return Some(());
            }
            "crc32" | "movbe" | "lzcnt" | "andn" | "blsr" | "blsmsk" | "blsi" | "bzhi" | "pext" | "pdep" | "mulx" | "bextr" | "shlx" | "sarx" | "shrx" | "rorx" => {}
            _ => return None,
        }
        let to = *i.operands.first()?;
        let a = self.read(i.operands.get(1)?, size);
        let a = self.temp(a);
        let b = match i.operands.get(2) {
            Some(o) => self.read(o, size),
            None => Expr::int(0, size),
        };
        let b = self.temp(b);
        let bin = |op, a: &Expr, b: &Expr| Expr::bin(op, size, a.clone(), b.clone());
        let one = Expr::int(1, size);
        let bits = u64::from(size) * 8;
        let count = || bin(Bin::And, &b, &Expr::int(bits - 1, size));
        let mut flags = None;
        let result = match i.name {
            "crc32" => {
                let Operand::Reg(r) = to else { return None };
                let old = self.read(&Operand::Reg(Reg { size: 4, ..r }), 4);
                let wide = Expr::cast(Cast::Zext, size, 8, a);
                let sum = value("bgh_crc32", vec![old, wide, Expr::int(size.into(), 4)], 4, false);
                Expr::cast(Cast::Zext, 4, r.size, sum)
            }
            "movbe" if size == 2 => bin(Bin::Rol, &a, &Expr::int(8, 2)),
            "movbe" => Expr::un(Un::Bswap, size, a),
            "lzcnt" => {
                let r = self.temp(Expr::un(Un::LeadingZeros, size, a.clone()));
                flags = Some((FlagOp::Zeros, r.clone(), a));
                r
            }
            "andn" => {
                let r = self.temp(bin(Bin::And, &Expr::un(Un::Not, size, a), &b));
                flags = Some((FlagOp::Logic, r.clone(), r.clone()));
                r
            }
            "blsr" | "blsmsk" => {
                let less = bin(Bin::Sub, &a, &one);
                let r = self.temp(bin(if i.name == "blsr" { Bin::And } else { Bin::Xor }, &a, &less));
                flags = Some((FlagOp::Zeros, r.clone(), a));
                r
            }
            "blsi" => {
                let r = self.temp(bin(Bin::And, &a, &Expr::un(Un::Neg, size, a.clone())));
                flags = Some((FlagOp::Result, r.clone(), r.clone()));
                r
            }
            "bzhi" => {
                let by = self.temp(bin(Bin::And, &b, &Expr::int(0xff, size)));
                let low = bin(Bin::Sub, &bin(Bin::Shl, &one, &by), &one);
                let small = bin(Bin::ULt, &by, &Expr::int(bits, size));
                let r = Expr::Select(Box::new(small), Box::new(bin(Bin::And, &a, &low)), Box::new(a.clone()), size);
                let r = self.temp(r);
                flags = Some((FlagOp::Result, r.clone(), r.clone()));
                r
            }
            "bextr" => {
                let r = self.temp(value("bgh_extract", vec![a, b], size, false));
                flags = Some((FlagOp::Logic, r.clone(), r.clone()));
                r
            }
            "pext" | "pdep" => {
                let name = if i.name == "pext" { "bgh_gather_bits" } else { "bgh_spread_bits" };
                let wide = |e| Expr::cast(Cast::Zext, size, 8, e);
                Expr::cast(Cast::Trunc, 8, size, value(name, vec![wide(a), wide(b)], 8, false))
            }
            "mulx" => {
                let with = Expr::cast(Cast::Trunc, word, size, Expr::Var(RDX.into()));
                let with = self.temp(with);
                let (low, high) = if size == 4 && word == 4 {
                    let wide = |e: &Expr| Expr::cast(Cast::Zext, 4, 8, e.clone());
                    let all = self.temp(Expr::bin(Bin::Mul, 8, wide(&with), wide(&b)));
                    (Expr::cast(Cast::Trunc, 8, 4, all.clone()), high_half(all))
                } else {
                    (bin(Bin::Mul, &with, &b), bin(Bin::UMulHigh, &with, &b))
                };
                // The high part wins when both go to the same register.
                let high = self.temp(high);
                self.write(&i.operands[1], low);
                high
            }
            "shlx" => bin(Bin::Shl, &a, &count()),
            "sarx" => bin(Bin::Sar, &a, &count()),
            "shrx" => bin(Bin::Shr, &a, &count()),
            _ => bin(Bin::Ror, &a, &count()),
        };
        self.write(&to, result);
        if let Some((op, a, b)) = flags {
            let (b, r) = if op == FlagOp::Zeros { (b, Expr::int(0, size)) } else { (Expr::int(0, size), a.clone()) };
            self.flags(op, size, a, b, r);
        }
        Some(())
    }
}

/// `1 / x`, or `1 / sqrt(x)`.
fn inverse(name: &str, e: Expr) -> Expr {
    let of = float(e, 4);
    let of = if name.starts_with("rsqrt") { Expr::un(Un::FSqrt, 4, of) } else { of };
    bits(Expr::bin(Bin::FDiv, 4, Expr::Float(1.0, 4), of), 4)
}
