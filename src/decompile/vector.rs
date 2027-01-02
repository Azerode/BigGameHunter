//! Translates packed vector instructions into one operation per lane.
//!
//! A vector register is two 64-bit halves. Lanes are cut out of the halves and
//! joined again; simplification removes the cutting and joining between two
//! instructions.

use super::ir::*;
use super::lift::Lifter;
use super::recent::float_test;
use crate::x64::{Insn, Mem, Operand, RegClass};

pub(super) fn register(o: &Operand) -> Option<usize> {
    match o {
        Operand::Reg(r) if r.class == RegClass::Vector => Some(r.num as usize),
        _ => None,
    }
}

/// All bits set when the condition holds, as vector comparisons give.
pub(super) fn mask_of(condition: Expr, size: u8) -> Expr {
    Expr::un(Un::Neg, size, Expr::cast(Cast::Zext, 1, size, condition))
}

pub(super) fn float(bits: Expr, size: u8) -> Expr {
    Expr::cast(Cast::BitsToFloat, size, size, bits)
}

pub(super) fn bits(value: Expr, size: u8) -> Expr {
    Expr::cast(Cast::FloatToBits, size, size, value)
}

/// Joins lanes of `size` bytes into one 64-bit value, first lane lowest.
pub fn join(lanes: &[Expr], size: u8) -> Expr {
    let mut parts = lanes.iter().enumerate().map(|(i, lane)| {
        let wide = Expr::cast(Cast::Zext, size, 8, lane.clone());
        if i == 0 { wide } else { Expr::bin(Bin::Shl, 8, wide, Expr::int(i as u64 * u64::from(size) * 8, 8)) }
    });
    let first = parts.next().unwrap_or(Expr::int(0, 8));
    parts.fold(first, |a, b| Expr::bin(Bin::Or, 8, a, b))
}

/// Limits a signed value to the range of a smaller integer.
pub(super) fn saturate(value: Expr, from: u8, to: u8, signed: bool) -> Expr {
    let (low, high) = if signed { (!(mask(to) >> 1), mask(to) >> 1) } else { (0, mask(to)) };
    let below = Expr::bin(Bin::SLt, from, value.clone(), Expr::int(low, from));
    let above = Expr::bin(Bin::SLt, from, Expr::int(high, from), value.clone());
    let select = |c, a, b| Expr::Select(Box::new(c), Box::new(a), Box::new(b), to);
    let inner = select(above, Expr::int(high, to), Expr::cast(Cast::Trunc, from, to, value));
    select(below, Expr::int(low, to), inner)
}

/// Lane size named by the end of an instruction such as `paddd`.
fn lane_size(name: &str) -> Option<u8> {
    match name.as_bytes().last()? {
        b'b' => Some(1),
        b'w' => Some(2),
        b'd' => Some(4),
        b'q' => Some(8),
        _ => None,
    }
}

impl Lifter<'_> {
    /// The lanes of a 128-bit operand, first lane lowest.
    fn lanes(&mut self, o: &Operand, size: u8) -> Option<Vec<Expr>> {
        let count = 16 / size;
        if let Some(n) = register(o) {
            return Some((0..count).map(|i| self.lane(n, i, size)).collect());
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

    pub(super) fn lane(&self, n: usize, i: u8, size: u8) -> Expr {
        let offset = i * size;
        let half = self.half(n, offset >= 8);
        let shift = u64::from(offset % 8) * 8;
        let shifted = if shift == 0 { half } else { Expr::bin(Bin::Shr, 8, half, Expr::int(shift, 8)) };
        Expr::cast(Cast::Trunc, 8, size, shifted)
    }

    pub(super) fn set_lanes(&mut self, n: usize, size: u8, lanes: Vec<Expr>) {
        let lanes: Vec<Expr> = lanes.into_iter().map(|l| self.temp(l)).collect();
        let (low, high) = lanes.split_at(usize::from(8 / size));
        self.set(VECTOR + n, join(low, size));
        self.set(VECTOR_HIGH + n, join(high, size));
    }

    /// Returns false when the instruction is not supported.
    pub(super) fn packed(&mut self, i: &Insn) -> bool {
        self.try_packed(i).is_some()
    }

    fn try_packed(&mut self, i: &Insn) -> Option<()> {
        let (x, y) = (*i.operands.first()?, *i.operands.get(1)?);
        let imm = match i.operands.last() {
            Some(Operand::Imm(v)) => Some(*v as u64 & 0xff),
            _ => None,
        };
        let name = i.name;
        // Results in general registers.
        if matches!(name, "pmovmskb" | "movmskps" | "movmskpd") {
            let size = match name {
                "pmovmskb" => 1,
                "movmskps" => 4,
                _ => 8,
            };
            register(&y)?;
            let lanes = self.lanes(&y, size)?;
            let bit = |(i, lane): (usize, Expr)| {
                let set = Expr::cast(Cast::Zext, 1, 4, Expr::bin(Bin::SLt, size, lane, Expr::int(0, size)));
                Expr::bin(Bin::Shl, 4, set, Expr::int(i as u64, 4))
            };
            let all = lanes.into_iter().enumerate().map(bit).reduce(|a, b| Expr::bin(Bin::Or, 4, a, b))?;
            self.write(&x, all);
            return Some(());
        }
        if name == "pextrw" {
            let lane = self.lane(register(&y)?, imm? as u8 & 7, 2);
            self.write(&x, Expr::cast(Cast::Zext, 2, 4, lane));
            return Some(());
        }
        let n = register(&x)?;
        if name == "pinsrw" {
            let mut lanes = self.lanes(&x, 2)?;
            let source = if let Operand::Mem(m) = y { Operand::Mem(Mem { size: 2, ..m }) } else { y };
            let value = self.read(&source, 4);
            let from = self.func.size_of(&value);
            lanes[imm? as usize & 7] = Expr::cast(Cast::Trunc, from, 2, value);
            self.set_lanes(n, 2, lanes);
            return Some(());
        }
        // Shifts by a constant, or by the low half of a register.
        if let Some(rest) = name.strip_prefix("ps").filter(|r| r.starts_with("ll") || r.starts_with("rl") || r.starts_with("ra")) {
            if let "lldq" | "rldq" = rest {
                let old = self.lanes(&x, 1)?;
                let by = (imm? as usize).min(16);
                let zeros = vec![Expr::int(0, 1); by];
                let moved: Vec<Expr> = if rest == "lldq" {
                    zeros.into_iter().chain(old).take(16).collect()
                } else {
                    old.into_iter().skip(by).chain(zeros).collect()
                };
                // Whole lanes stay whole when the distance allows it.
                let size = [8, 4, 2].into_iter().find(|s| by % s == 0);
                if let Some(size) = size {
                    let old = self.lanes(&x, size as u8)?;
                    let by = by / size;
                    let zeros = vec![Expr::int(0, size as u8); by];
                    let moved = if rest == "lldq" {
                        zeros.into_iter().chain(old).take(16 / size).collect()
                    } else {
                        old.into_iter().skip(by).chain(zeros).collect()
                    };
                    self.set_lanes(n, size as u8, moved);
                } else {
                    self.set_lanes(n, 1, moved);
                }
                return Some(());
            }
            let size = lane_size(name)?;
            let width = u64::from(size) * 8;
            let op = match &rest[..2] {
                "ll" => Bin::Shl,
                "rl" => Bin::Shr,
                _ => Bin::Sar,
            };
            let old = self.lanes(&x, size)?;
            let new = match imm {
                Some(by) if by >= width && op != Bin::Sar => vec![Expr::int(0, size); old.len()],
                Some(by) => old.into_iter().map(|e| Expr::bin(op, size, e, Expr::int(by.min(width - 1), size))).collect(),
                // The usual counts are below the lane size; others give zero.
                None if op != Bin::Sar => {
                    let count = self.vector_bits(&y, 8);
                    let count = self.temp(count);
                    let small = Expr::bin(Bin::ULt, 8, count.clone(), Expr::int(width, 8));
                    let by = Expr::cast(Cast::Trunc, 8, size, count);
                    let shifted = |e| Expr::bin(op, size, e, by.clone());
                    let zero = || Box::new(Expr::int(0, size));
                    old.into_iter()
                        .map(|e| Expr::Select(Box::new(small.clone()), Box::new(shifted(e)), zero(), size))
                        .collect()
                }
                // And others repeat the sign.
                None => {
                    let count = self.vector_bits(&y, 8);
                    let count = self.temp(count);
                    let small = Expr::bin(Bin::ULt, 8, count.clone(), Expr::int(width, 8));
                    let by = Expr::Select(Box::new(small), Box::new(Expr::cast(Cast::Trunc, 8, size, count)), Box::new(Expr::int(width - 1, size)), size);
                    let by = self.temp(by);
                    old.into_iter().map(|e| Expr::bin(op, size, e, by.clone())).collect()
                }
            };
            self.set_lanes(n, size, new);
            return Some(());
        }
        // Rearrangements.
        let shuffle = |by: u64, i: usize| (by >> (2 * i)) as usize & 3;
        let moved: Option<(u8, Vec<Expr>)> = match name {
            "pshufd" => {
                let b = self.lanes(&y, 4)?;
                Some((4, (0..4).map(|i| b[shuffle(imm.unwrap_or(0), i)].clone()).collect()))
            }
            "pshuflw" | "pshufhw" => {
                let mut b = self.lanes(&y, 2)?;
                let first = if name == "pshuflw" { 0 } else { 4 };
                let old = b.clone();
                for i in 0..4 {
                    b[first + i] = old[first + shuffle(imm?, i)].clone();
                }
                Some((2, b))
            }
            "shufps" => {
                let (a, b) = (self.lanes(&x, 4)?, self.lanes(&y, 4)?);
                let by = imm?;
                Some((4, (0..4).map(|i| if i < 2 { &a } else { &b }[shuffle(by, i)].clone()).collect()))
            }
            "shufpd" => {
                let (a, b) = (self.lanes(&x, 8)?, self.lanes(&y, 8)?);
                let by = imm? as usize;
                Some((8, vec![a[by & 1].clone(), b[by >> 1 & 1].clone()]))
            }
            "movddup" => {
                let low = self.vector_bits(&y, 8);
                let low = self.temp(low);
                Some((8, vec![low.clone(), low]))
            }
            "movsldup" | "movshdup" => {
                let b = self.lanes(&y, 4)?;
                let first = usize::from(name == "movshdup");
                Some((4, [0, 0, 2, 2].map(|i| b[i + first].clone()).to_vec()))
            }
            "movhlps" => {
                let (a, b) = (self.lanes(&x, 8)?, self.lanes(&y, 8)?);
                Some((8, vec![b[1].clone(), a[1].clone()]))
            }
            "punpcklbw" | "punpcklwd" | "punpckldq" | "unpcklps" | "punpckhbw" | "punpckhwd" | "punpckhdq"
            | "unpckhps" | "punpckhqdq" | "unpckhpd" => {
                let size = match &name[name.len() - 2..] {
                    "bw" => 1,
                    "wd" => 2,
                    "ps" => 4,
                    "pd" => 8,
                    _ if name.ends_with("qdq") => 8,
                    _ => 4,
                };
                let (a, b) = (self.lanes(&x, size)?, self.lanes(&y, size)?);
                let half = a.len() / 2;
                let first = if name.contains("pckh") { half } else { 0 };
                let pairs = (first..first + half).flat_map(|i| [a[i].clone(), b[i].clone()]);
                Some((size, pairs.collect()))
            }
            "packsswb" | "packssdw" | "packuswb" | "packusdw" => {
                let from = if name.ends_with("dw") { 4 } else { 2 };
                let mut all = self.lanes(&x, from)?;
                all.extend(self.lanes(&y, from)?);
                let signed = name.starts_with("packss");
                let all: Vec<Expr> = all.into_iter().map(|e| self.temp(e)).collect();
                Some((from / 2, all.into_iter().map(|e| saturate(e, from, from / 2, signed)).collect()))
            }
            "addsubps" | "addsubpd" | "haddps" | "haddpd" | "hsubps" | "hsubpd" => {
                let size = if name.ends_with('s') { 4 } else { 8 };
                let (a, b) = (self.lanes(&x, size)?, self.lanes(&y, size)?);
                let apply = |op, a: &Expr, b: &Expr| bits(Expr::bin(op, size, float(a.clone(), size), float(b.clone(), size)), size);
                let lanes = if name.starts_with("addsub") {
                    let op = |i| if i % 2 == 0 { Bin::FSub } else { Bin::FAdd };
                    a.iter().zip(&b).enumerate().map(|(i, (a, b))| apply(op(i), a, b)).collect()
                } else {
                    // The sums, or differences, of neighbours: those of the first operand come first.
                    let op = if name.starts_with("hadd") { Bin::FAdd } else { Bin::FSub };
                    a.chunks(2).chain(b.chunks(2)).map(|pair| apply(op, &pair[0], &pair[1])).collect()
                };
                Some((size, lanes))
            }
            "pandn" | "andnps" | "andnpd" => {
                let (a, b) = (self.lanes(&x, 8)?, self.lanes(&y, 8)?);
                Some((8, a.into_iter().zip(b).map(|(a, b)| Expr::bin(Bin::And, 8, Expr::un(Un::Not, 8, a), b)).collect()))
            }
            _ => None,
        };
        if let Some((size, lanes)) = moved {
            self.set_lanes(n, size, lanes);
            return Some(());
        }
        self.conversions(n, i, &y).or_else(|| self.lane_by_lane(n, i, &x, &y, imm))
    }

    fn conversions(&mut self, n: usize, i: &Insn, y: &Operand) -> Option<()> {
        // Instructions that widen only read the low half.
        let low = |s: &mut Self, size: u8| -> Option<Vec<Expr>> {
            match (register(y), y) {
                (Some(r), _) => Some((0..8 / size).map(|i| s.lane(r, i, size)).collect()),
                (None, Operand::Mem(m)) => {
                    let addr = s.address(m);
                    let at = |i: u8| s.after(addr.clone(), s.word(u64::from(i * size)));
                    let places: Vec<Expr> = (0..8 / size).map(at).collect();
                    Some(places.into_iter().map(|a| s.temp(Expr::load(a, size))).collect())
                }
                _ => None,
            }
        };
        let zero = || Expr::int(0, 4);
        let (size, lanes) = match i.name {
            "cvtdq2ps" => {
                let b = self.lanes(y, 4)?;
                (4, b.into_iter().map(|e| bits(Expr::cast(Cast::SIntToFloat, 4, 4, e), 4)).collect())
            }
            "cvtdq2pd" => {
                let b = low(self, 4)?;
                (8, b.into_iter().map(|e| bits(Expr::cast(Cast::SIntToFloat, 4, 8, e), 8)).collect())
            }
            "cvtps2pd" => {
                let b = low(self, 4)?;
                (8, b.into_iter().map(|e| bits(Expr::cast(Cast::FloatToFloat, 4, 8, float(e, 4)), 8)).collect())
            }
            "cvttps2dq" | "cvtps2dq" => {
                let kind = if i.name == "cvttps2dq" { Cast::FloatToInt } else { Cast::FloatRound };
                let b = self.lanes(y, 4)?;
                (4, b.into_iter().map(|e| Expr::cast(kind, 4, 4, float(e, 4))).collect())
            }
            "cvttpd2dq" | "cvtpd2dq" | "cvtpd2ps" => {
                let convert = |e: Expr| match i.name {
                    "cvtpd2ps" => bits(Expr::cast(Cast::FloatToFloat, 8, 4, float(e, 8)), 4),
                    "cvttpd2dq" => Expr::cast(Cast::FloatToInt, 8, 4, float(e, 8)),
                    _ => Expr::cast(Cast::FloatRound, 8, 4, float(e, 8)),
                };
                let b = self.lanes(y, 8)?;
                (4, b.into_iter().map(convert).chain([zero(), zero()]).collect::<Vec<_>>())
            }
            _ => return None,
        };
        self.set_lanes(n, size, lanes);
        Some(())
    }

    fn lane_by_lane(&mut self, n: usize, i: &Insn, x: &Operand, y: &Operand, imm: Option<u64>) -> Option<()> {
        let name = i.name;
        let real = Some(name).filter(|n| !n.starts_with('p'));
        let end = |letters: &str| real.and_then(|n| n.strip_suffix(letters));
        if let Some(op) = end("ps").or(end("pd")).or(end("ss")).or(end("sd")) {
            let size = if name.ends_with('s') { 4 } else { 8 };
            let scalar = name.as_bytes()[name.len() - 2] == b's';
            let kind = match op {
                "add" => Some(Bin::FAdd),
                "sub" => Some(Bin::FSub),
                "mul" => Some(Bin::FMul),
                "div" => Some(Bin::FDiv),
                "min" => Some(Bin::FMin),
                "max" => Some(Bin::FMax),
                "sqrt" | "cmp" => None,
                _ => return None,
            };
            let a = self.lanes(x, size)?;
            let b = if scalar { vec![self.vector_bits(y, size)] } else { self.lanes(y, size)? };
            let mut out: Vec<Expr> = Vec::new();
            for (a, b) in a.iter().zip(b) {
                let (a, b) = (float(a.clone(), size), float(b, size));
                out.push(match kind {
                    Some(kind) => bits(Expr::bin(kind, size, a, b), size),
                    None if op == "sqrt" => bits(Expr::un(Un::FSqrt, size, b), size),
                    None => {
                        mask_of(float_test(imm?, size, a, b), size)
                    }
                });
            }
            out.extend(a.into_iter().skip(out.len()));
            self.set_lanes(n, size, out);
            return Some(());
        }
        if name == "pmuludq" {
            let (a, b) = (self.lanes(x, 4)?, self.lanes(y, 4)?);
            let wide = |e: &Expr| Expr::cast(Cast::Zext, 4, 8, e.clone());
            let out = [0, 2].map(|i| Expr::bin(Bin::Mul, 8, wide(&a[i]), wide(&b[i])));
            self.set_lanes(n, 8, out.to_vec());
            return Some(());
        }
        if name == "pmaddwd" {
            let (a, b) = (self.lanes(x, 2)?, self.lanes(y, 2)?);
            let wide = |e: &Expr| Expr::cast(Cast::Sext, 2, 4, e.clone());
            let product = |i: usize| Expr::bin(Bin::Mul, 4, wide(&a[i]), wide(&b[i]));
            let out = (0..4).map(|i| Expr::bin(Bin::Add, 4, product(2 * i), product(2 * i + 1))).collect();
            self.set_lanes(n, 4, out);
            return Some(());
        }
        let size = lane_size(name)?;
        // The usual ways to fill a register with ones or zeros do not read it.
        if x == y && matches!(&name[..name.len() - 1], "pcmpeq" | "pcmpgt" | "psub") {
            let value = if name.starts_with("pcmpeq") { mask(size) } else { 0 };
            self.set_lanes(n, size, vec![Expr::int(value, size); 16 / usize::from(size)]);
            return Some(());
        }
        let select = |c: Expr, a: Expr, b: Expr| Expr::Select(Box::new(c), Box::new(a), Box::new(b), size);
        let operation: Box<dyn Fn(Expr, Expr) -> Expr> = match &name[..name.len() - 1] {
            "padd" => Box::new(|a, b| Expr::bin(Bin::Add, size, a, b)),
            "psub" => Box::new(|a, b| Expr::bin(Bin::Sub, size, a, b)),
            "pmull" => Box::new(|a, b| Expr::bin(Bin::Mul, size, a, b)),
            "pcmpeq" => Box::new(|a, b| mask_of(Expr::bin(Bin::Eq, size, a, b), size)),
            "pcmpgt" => Box::new(|a, b| mask_of(Expr::bin(Bin::SLt, size, b, a), size)),
            "pminu" => Box::new(|a, b| select(Expr::bin(Bin::ULt, size, a.clone(), b.clone()), a, b)),
            "pmaxu" => Box::new(|a, b| select(Expr::bin(Bin::ULt, size, b.clone(), a.clone()), a, b)),
            "pmins" => Box::new(|a, b| select(Expr::bin(Bin::SLt, size, a.clone(), b.clone()), a, b)),
            "pmaxs" => Box::new(|a, b| select(Expr::bin(Bin::SLt, size, b.clone(), a.clone()), a, b)),
            "psubus" => Box::new(|a, b| {
                let difference = Expr::bin(Bin::Sub, size, a.clone(), b.clone());
                select(Expr::bin(Bin::ULt, size, b, a), difference, Expr::int(0, size))
            }),
            "pmulh" | "pmulhu" => Box::new(|a, b| {
                let kind = if name == "pmulhw" { Cast::Sext } else { Cast::Zext };
                let wide = |e| Expr::cast(kind, 2, 4, e);
                let product = Expr::bin(Bin::Mul, 4, wide(a), wide(b));
                Expr::cast(Cast::Trunc, 4, 2, Expr::bin(Bin::Shr, 4, product, Expr::int(16, 4)))
            }),
            _ => return None,
        };
        let (a, b) = (self.lanes(x, size)?, self.lanes(y, size)?);
        // Both operands may be used twice.
        let a: Vec<Expr> = a.into_iter().map(|e| self.temp(e)).collect();
        let b: Vec<Expr> = b.into_iter().map(|e| self.temp(e)).collect();
        let out = a.into_iter().zip(b).map(|(a, b)| operation(a, b)).collect();
        self.set_lanes(n, size, out);
        Some(())
    }
}
