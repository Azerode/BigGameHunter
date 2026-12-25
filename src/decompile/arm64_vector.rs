//! Translates ARM64 vector instructions into one operation per element, as
//! `vector.rs` does for x86.

use super::arm64::{select, to_int};
use super::ir::*;
use super::lift::Lifter;
use super::vector::{bits, float, mask_of, saturate};
use crate::arm64::{Rounding, Shape, Vector};

type Lanes = Vec<Expr>;

fn both(a: Lanes, b: Lanes, f: impl Fn(Expr, Expr) -> Expr) -> Lanes {
    a.into_iter().zip(b).map(|(a, b)| f(a, b)).collect()
}

/// The operation on one pair of elements of `size` bytes.
fn on_pair(name: &str, size: u8, a: Expr, b: Expr) -> Option<Expr> {
    let bin = |op| Expr::bin(op, size, a.clone(), b.clone());
    let test = |op| mask_of(bin(op), size);
    let reversed = |op| mask_of(Expr::bin(op, size, b.clone(), a.clone()), size);
    let pick = |c: Expr| select(c, a.clone(), b.clone(), size);
    let real = |op| bits(Expr::bin(op, size, float(a.clone(), size), float(b.clone(), size)), size);
    let real_test = |op, x: &Expr, y: &Expr| {
        mask_of(Expr::bin(op, size, float(x.clone(), size), float(y.clone(), size)), size)
    };
    let absolute = |op| {
        let less = Expr::bin(op, size, a.clone(), b.clone());
        select(less, Expr::bin(Bin::Sub, size, b.clone(), a.clone()), bin(Bin::Sub), size)
    };
    Some(match name {
        "add" | "addp" => bin(Bin::Add),
        "sub" => bin(Bin::Sub),
        "mul" => bin(Bin::Mul),
        "and" => bin(Bin::And),
        "orr" => bin(Bin::Or),
        "eor" => bin(Bin::Xor),
        "bic" => Expr::bin(Bin::And, size, a, Expr::un(Un::Not, size, b)),
        "orn" => Expr::bin(Bin::Or, size, a, Expr::un(Un::Not, size, b)),
        "cmeq" => test(Bin::Eq),
        "cmtst" => mask_of(Expr::bin(Bin::Ne, size, bin(Bin::And), Expr::int(0, size)), size),
        "cmgt" => reversed(Bin::SLt),
        "cmge" => reversed(Bin::SLe),
        "cmhi" => reversed(Bin::ULt),
        "cmhs" => reversed(Bin::ULe),
        "cmlt" => test(Bin::SLt),
        "cmle" => test(Bin::SLe),
        "smin" | "sminp" | "sminv" => pick(bin(Bin::SLt)),
        "umin" | "uminp" | "uminv" => pick(bin(Bin::ULt)),
        "smax" | "smaxp" | "smaxv" => pick(Expr::bin(Bin::SLt, size, b.clone(), a.clone())),
        "umax" | "umaxp" | "umaxv" => pick(Expr::bin(Bin::ULt, size, b.clone(), a.clone())),
        "sabd" => absolute(Bin::SLt),
        "uabd" => absolute(Bin::ULt),
        "uqsub" => select(Expr::bin(Bin::ULt, size, b.clone(), a.clone()), bin(Bin::Sub), Expr::int(0, size), size),
        "uqadd" => {
            let sum = bin(Bin::Add);
            select(Expr::bin(Bin::ULt, size, sum.clone(), a.clone()), Expr::int(u64::MAX, size), sum, size)
        }
        "sqadd" | "sqsub" | "shadd" | "uhadd" | "srhadd" | "urhadd" if size < 8 => {
            let signed = name.starts_with('s');
            let wide = |e: &Expr| Expr::cast(if signed { Cast::Sext } else { Cast::Zext }, size, 8, e.clone());
            let op = if name == "sqsub" { Bin::Sub } else { Bin::Add };
            let sum = Expr::bin(op, 8, wide(&a), wide(&b));
            if name.starts_with("sq") {
                return Some(saturate(sum, 8, size, true));
            }
            let sum = if name.contains("rh") { Expr::bin(Bin::Add, 8, sum, Expr::int(1, 8)) } else { sum };
            Expr::cast(Cast::Trunc, 8, size, Expr::bin(if signed { Bin::Sar } else { Bin::Shr }, 8, sum, Expr::int(1, 8)))
        }
        "fadd" | "faddp" => real(Bin::FAdd),
        "fsub" => real(Bin::FSub),
        "fmul" => real(Bin::FMul),
        "fdiv" => real(Bin::FDiv),
        "fmax" => real(Bin::FMax),
        "fmin" => real(Bin::FMin),
        "fmaxnm" => real(Bin::FMaxNumber),
        "fminnm" => real(Bin::FMinNumber),
        "fabd" => {
            let difference = Expr::bin(Bin::FSub, size, float(a, size), float(b, size));
            bits(Expr::un(Un::FAbs, size, difference), size)
        }
        "fcmeq" => real_test(Bin::FEq, &a, &b),
        "fcmgt" => real_test(Bin::FLt, &b, &a),
        "fcmge" => real_test(Bin::FLe, &b, &a),
        "fcmlt" => real_test(Bin::FLt, &a, &b),
        "fcmle" => real_test(Bin::FLe, &a, &b),
        _ => return None,
    })
}

fn on_one(name: &str, size: u8, a: Expr) -> Option<Expr> {
    let real = |op| bits(Expr::un(op, size, float(a.clone(), size)), size);
    let whole = |mode, signed| to_int(mode, signed, size, size, float(a.clone(), size));
    Some(match name {
        "neg" => Expr::un(Un::Neg, size, a),
        "mvn" => Expr::un(Un::Not, size, a),
        "abs" => {
            let negative = Expr::bin(Bin::SLt, size, a.clone(), Expr::int(0, size));
            select(negative, Expr::un(Un::Neg, size, a.clone()), a, size)
        }
        "cnt" => Expr::un(Un::Popcount, size, a),
        "clz" if size >= 4 => Expr::un(Un::LeadingZeros, size, a),
        "clz" => {
            let zeros = Expr::un(Un::LeadingZeros, 4, Expr::cast(Cast::Zext, size, 4, a));
            Expr::cast(Cast::Trunc, 4, size, Expr::bin(Bin::Sub, 4, zeros, Expr::int(32 - 8 * u64::from(size), 4)))
        }
        "fabs" => real(Un::FAbs),
        "fneg" => real(Un::FNeg),
        "fsqrt" => real(Un::FSqrt),
        "scvtf" => bits(Expr::cast(Cast::SIntToFloat, size, size, a), size),
        "ucvtf" => bits(Expr::cast(Cast::UIntToFloat, size, size, a), size),
        "fcvtzs" => whole(Rounding::Zero, true),
        "fcvtzu" => whole(Rounding::Zero, false),
        _ => return None,
    })
}

impl Lifter<'_> {
    /// Elements of a register, from the bottom. A register used as 8 bytes
    /// gives half of them.
    fn elements(&self, n: u8, size: u8, full: bool) -> Lanes {
        (0..if full { 16 } else { 8 } / size).map(|i| self.lane(n.into(), i, size)).collect()
    }

    /// Writes elements from the bottom, and clears the rest.
    fn set_elements(&mut self, n: u8, size: u8, mut lanes: Lanes) {
        let half = usize::from(8 / size);
        if lanes.len() <= half {
            lanes.resize(half, Expr::int(0, size));
            let lanes: Lanes = lanes.into_iter().map(|l| self.temp(l)).collect();
            self.set(VECTOR + usize::from(n), super::vector::join(&lanes, size));
            self.set(VECTOR_HIGH + usize::from(n), Expr::int(0, 8));
            return;
        }
        lanes.resize(half * 2, Expr::int(0, size));
        self.set_lanes(n.into(), size, lanes);
    }

    /// Keeps each element in a variable, because it is used several times.
    fn keep(&mut self, lanes: Lanes) -> Lanes {
        lanes.into_iter().map(|l| self.temp(l)).collect()
    }

    /// ARM64 counts the bits of a number by counting those of each byte, then
    /// adding the counts.
    pub(super) fn count_bits(&mut self, v: &Vector, counted: Option<(u8, Expr, Expr)>) -> Option<()> {
        let half = |place, n: u8| Expr::Var(place + usize::from(n));
        match (v.name, counted) {
            ("cnt", _) if v.lane == 1 => {
                let high = if v.full { half(VECTOR_HIGH, v.n) } else { Expr::int(0, 8) };
                let (low, high) = (self.temp(half(VECTOR, v.n)), self.temp(high));
                self.arm64_vector(v)?;
                self.counted = Some((v.d, low, high));
                Some(())
            }
            ("addv" | "uaddlv", Some((n, low, high))) if n == v.n && v.lane == 1 => {
                let count = |e| Expr::un(Un::Popcount, 8, e);
                let sum = if high.is_const(0) { count(low) } else { Expr::bin(Bin::Add, 8, count(low), count(high)) };
                self.set(VECTOR + usize::from(v.d), sum);
                self.set(VECTOR_HIGH + usize::from(v.d), Expr::int(0, 8));
                Some(())
            }
            _ => None,
        }
    }

    /// `None` when the instruction is not supported.
    pub(super) fn arm64_vector(&mut self, v: &Vector) -> Option<()> {
        let Vector { name, shape, full, lane: size, d, n, m, imm } = *v;
        if size == 0 || size > 8 {
            return None;
        }
        let half = size / 2;
        let extend = |from: u8, to: u8, e: Expr| Expr::cast(if name.starts_with('s') { Cast::Sext } else { Cast::Zext }, from, to, e);
        // Instructions that change the size read the upper half with a `2` in their name.
        let part = |s: &Self, n: u8, size: u8| -> Lanes {
            let all = s.elements(n, size, true);
            let middle = all.len() / 2;
            if full { all[middle..].to_vec() } else { all[..middle].to_vec() }
        };
        match shape {
            Shape::Three if matches!(name, "and" | "orr" | "eor" | "bic" | "orn" | "bsl" | "bit" | "bif") => {
                let (a, b) = (self.elements(n, 8, full), self.elements(m, 8, full));
                let old = self.elements(d, 8, full);
                let out = match name {
                    "orr" if n == m => a,
                    "eor" if n == m => vec![Expr::int(0, 8); a.len()],
                    "bsl" | "bit" | "bif" => {
                        let mut out = Vec::new();
                        for ((a, b), old) in a.into_iter().zip(b).zip(old) {
                            // Bits of `a` where the mask is set, of `b` elsewhere.
                            let (mask, a, b) = match name {
                                "bsl" => (old, a, b),
                                "bit" => (b, a, old),
                                _ => (b, old, a),
                            };
                            let mask = self.temp(mask);
                            let kept = Expr::bin(Bin::And, 8, mask.clone(), a);
                            let other = Expr::bin(Bin::And, 8, Expr::un(Un::Not, 8, mask), b);
                            out.push(Expr::bin(Bin::Or, 8, kept, other));
                        }
                        out
                    }
                    _ => both(a, b, |a, b| on_pair(name, 8, a.clone(), b).unwrap_or(a)),
                };
                self.set_elements(d, 8, out);
            }
            Shape::Three | Shape::ScalarThree | Shape::ByElement | Shape::ScalarByElement | Shape::Zero | Shape::ScalarZero => {
                let mut a = self.elements(n, size, full);
                let mut b = match shape {
                    Shape::Zero | Shape::ScalarZero => vec![Expr::int(0, size); a.len()],
                    Shape::ByElement | Shape::ScalarByElement => {
                        let one = self.lane(m.into(), imm as u8, size);
                        vec![self.temp(one); a.len()]
                    }
                    _ => self.elements(m, size, full),
                };
                if matches!(shape, Shape::ScalarThree | Shape::ScalarByElement | Shape::ScalarZero) {
                    a.truncate(1);
                    b.truncate(1);
                }
                let (a, b) = (self.keep(a), self.keep(b));
                let middle = a.len() / 2;
                let pairs = |x: &Lanes, y: &Lanes| -> (Lanes, Lanes) {
                    let all: Lanes = x.iter().chain(y).cloned().collect();
                    all.chunks(2).map(|p| (p[0].clone(), p[1].clone())).unzip()
                };
                let choose = |first: usize, step: usize| -> Lanes {
                    a.iter().chain(&b).skip(first).step_by(step).cloned().collect()
                };
                let mix = |at: &dyn Fn(usize) -> usize| -> Lanes {
                    (0..middle).flat_map(|i| [a[at(i)].clone(), b[at(i)].clone()]).collect()
                };
                let out = match name {
                    "zip1" => mix(&|i| i),
                    "zip2" => mix(&|i| i + middle),
                    "trn1" => mix(&|i| 2 * i),
                    "trn2" => mix(&|i| 2 * i + 1),
                    "uzp1" => choose(0, 2),
                    "uzp2" => choose(1, 2),
                    "addp" | "faddp" | "smaxp" | "umaxp" | "sminp" | "uminp" => {
                        let (x, y) = pairs(&a, &b);
                        x.into_iter().zip(y).map(|(x, y)| on_pair(name, size, x, y)).collect::<Option<Lanes>>()?
                    }
                    "mla" | "mls" | "fmla" | "fmls" | "saba" | "uaba" => {
                        let (inner, outer) = match name {
                            "mla" => ("mul", "add"),
                            "mls" => ("mul", "sub"),
                            "fmla" => ("fmul", "fadd"),
                            "fmls" => ("fmul", "fsub"),
                            "saba" => ("sabd", "add"),
                            _ => ("uabd", "add"),
                        };
                        let old = self.elements(d, size, full);
                        let all = old.into_iter().zip(a.into_iter().zip(b));
                        all.map(|(o, (a, b))| on_pair(outer, size, o, on_pair(inner, size, a, b)?)).collect::<Option<Lanes>>()?
                    }
                    "sshl" | "ushl" => {
                        let mut out = Vec::new();
                        for (a, b) in a.into_iter().zip(b) {
                            // The low byte is a signed count: negative ones shift right.
                            let count = self.temp(Expr::cast(Cast::Trunc, size, 1, b));
                            let width = Expr::int(u64::from(size) * 8, 1);
                            let wide = |e: Expr| Expr::cast(Cast::Zext, 1, size, e);
                            let back = Expr::un(Un::Neg, 1, count.clone());
                            let small = |e: &Expr| Expr::bin(Bin::ULt, 1, e.clone(), width.clone());
                            let left = Expr::bin(Bin::Shl, size, a.clone(), wide(count.clone()));
                            let left = select(small(&count), left, Expr::int(0, size), size);
                            let right = |op, by| Expr::bin(op, size, a.clone(), by);
                            let last = Expr::int(u64::from(size) * 8 - 1, size);
                            let right = if name == "sshl" {
                                select(small(&back), right(Bin::Sar, wide(back.clone())), right(Bin::Sar, last), size)
                            } else {
                                select(small(&back), right(Bin::Shr, wide(back.clone())), Expr::int(0, size), size)
                            };
                            out.push(select(Expr::bin(Bin::SLt, 1, count, Expr::int(0, 1)), right, left, size));
                        }
                        out
                    }
                    _ => a.into_iter().zip(b).map(|(a, b)| on_pair(name, size, a, b)).collect::<Option<Lanes>>()?,
                };
                self.set_elements(d, size, out);
            }
            Shape::Two | Shape::ScalarTwo => {
                let group = match name {
                    "rev64" => 8,
                    "rev32" => 4,
                    "rev16" => 2,
                    _ => 0,
                };
                let mut a = self.elements(n, size, full);
                if group > 0 {
                    let out = a.chunks(usize::from(group / size).max(1)).flat_map(|c| c.iter().rev().cloned()).collect();
                    self.set_elements(d, size, out);
                    return Some(());
                }
                if shape == Shape::ScalarTwo {
                    a.truncate(1);
                }
                let a = self.keep(a);
                let out = a.into_iter().map(|a| on_one(name, size, a)).collect::<Option<Lanes>>()?;
                self.set_elements(d, size, out);
            }
            Shape::Across | Shape::Pair => {
                let mut lanes = self.elements(n, size, full || shape == Shape::Pair);
                let (operation, to) = match name {
                    "addv" => ("add", size),
                    "saddlv" | "uaddlv" => ("add", size * 2),
                    _ => (name, size),
                };
                if to != size {
                    lanes = lanes.into_iter().map(|e| extend(size, to, e)).collect();
                }
                let mut lanes = lanes.into_iter();
                let mut all = lanes.next()?;
                for e in lanes {
                    // Minimum and maximum use both values twice.
                    if operation != "add" {
                        all = self.temp(all);
                    }
                    let e = if operation == "add" { e } else { self.temp(e) };
                    all = on_pair(operation, to, all, e)?;
                }
                self.set_elements(d, to, vec![all]);
            }
            Shape::Shift | Shape::ScalarShift => {
                let scalar = shape == Shape::ScalarShift;
                let width = u64::from(size) * 8;
                let mut a = self.elements(n, size, full);
                let mut old = self.elements(d, size, full);
                if scalar {
                    a.truncate(1);
                    old.truncate(1);
                }
                let shifted = |a: Expr| match name {
                    "shl" | "sli" => Expr::bin(Bin::Shl, size, a, Expr::int(imm, size)),
                    "sshr" | "ssra" => Expr::bin(Bin::Sar, size, a, Expr::int(imm.min(width - 1), size)),
                    _ if imm >= width => Expr::int(0, size),
                    _ => Expr::bin(Bin::Shr, size, a, Expr::int(imm, size)),
                };
                let out = both(old, a, |old, a| {
                    let new = shifted(a);
                    let all = mask(size);
                    let kept = match name {
                        "ssra" | "usra" => return Expr::bin(Bin::Add, size, old, new),
                        "sli" => all & !(all << imm),
                        "sri" if imm < width => all & !(all >> imm),
                        "sri" => all,
                        _ => return new,
                    };
                    Expr::bin(Bin::Or, size, Expr::bin(Bin::And, size, old, Expr::int(kept, size)), new)
                });
                self.set_elements(d, size, out);
            }
            Shape::LongerShift => {
                let a = part(self, n, half);
                let shift = |e| if imm == 0 { e } else { Expr::bin(Bin::Shl, size, e, Expr::int(imm, size)) };
                let out = a.into_iter().map(|a| shift(extend(half, size, a))).collect();
                self.set_elements(d, size, out);
            }
            Shape::Shorter | Shape::ShorterShift => {
                let wide = size * 2;
                let a = self.elements(n, wide, true);
                let short = |a: Expr| match name {
                    "fcvtn" => bits(Expr::cast(Cast::FloatToFloat, wide, size, float(a, wide)), size),
                    "shrn" => Expr::cast(Cast::Trunc, wide, size, Expr::bin(Bin::Shr, wide, a, Expr::int(imm, wide))),
                    _ => Expr::cast(Cast::Trunc, wide, size, a),
                };
                let new: Lanes = a.into_iter().map(short).collect();
                // The form with a `2` fills the upper half and keeps the lower one.
                let out = if full { self.elements(d, size, false).into_iter().chain(new).collect() } else { new };
                self.set_elements(d, size, out);
            }
            Shape::ShorterThree => {
                let wide = size * 2;
                let width = u64::from(size) * 8;
                let op = if name.contains("add") { Bin::Add } else { Bin::Sub };
                let pairs = self.elements(n, wide, true).into_iter().zip(self.elements(m, wide, true));
                let new = pairs.map(|(a, b)| {
                    let mut all = Expr::bin(op, wide, a, b);
                    if name.starts_with('r') {
                        all = Expr::bin(Bin::Add, wide, all, Expr::int(1 << (width - 1), wide));
                    }
                    Expr::cast(Cast::Trunc, wide, size, Expr::bin(Bin::Shr, wide, all, Expr::int(width, wide)))
                });
                let new: Lanes = new.collect();
                let out = if full { self.elements(d, size, false).into_iter().chain(new).collect() } else { new };
                self.set_elements(d, size, out);
            }
            Shape::Longer => {
                let out: Lanes = match name {
                    "fcvtl" => {
                        let convert = |a| bits(Expr::cast(Cast::FloatToFloat, half, size, float(a, half)), size);
                        part(self, n, half).into_iter().map(convert).collect()
                    }
                    "saddlp" | "uaddlp" => {
                        let a = self.elements(n, half, full);
                        let wide = |e: &Expr| extend(half, size, e.clone());
                        a.chunks(2).map(|p| Expr::bin(Bin::Add, size, wide(&p[0]), wide(&p[1]))).collect()
                    }
                    _ => return None,
                };
                self.set_elements(d, size, out);
            }
            Shape::LongerThree | Shape::WiderThree => {
                let a: Lanes = match shape {
                    Shape::WiderThree => self.elements(n, size, true),
                    _ => part(self, n, half).into_iter().map(|e| extend(half, size, e)).collect(),
                };
                let b: Lanes = part(self, m, half).into_iter().map(|e| extend(half, size, e)).collect();
                let op = match &name[1..4] {
                    "add" => Bin::Add,
                    "sub" => Bin::Sub,
                    _ => Bin::Mul,
                };
                let mut out = both(a, b, |a, b| Expr::bin(op, size, a, b));
                if op == Bin::Mul && !name.ends_with("mull") {
                    let outer = if name.ends_with("mlal") { Bin::Add } else { Bin::Sub };
                    out = both(self.elements(d, size, true), out, |old, new| Expr::bin(outer, size, old, new));
                }
                self.set_elements(d, size, out);
            }
            Shape::FromRegister | Shape::FromElement => {
                let one = if shape == Shape::FromRegister { self.general(n, size) } else { self.lane(n.into(), imm as u8, size) };
                let one = self.temp(one);
                self.set_elements(d, size, vec![one; usize::from(if full { 16 } else { 8 } / size)]);
            }
            Shape::InsertRegister | Shape::InsertElement => {
                let new = if shape == Shape::InsertRegister { self.general(n, size) } else { self.lane(n.into(), m, size) };
                let mut out = self.elements(d, size, true);
                *out.get_mut(imm as usize)? = new;
                self.set_elements(d, size, out);
            }
            Shape::Extract | Shape::ExtractSigned => {
                let value = self.lane(n.into(), imm as u8, size);
                let to = if full { 8 } else { 4 };
                if shape == Shape::Extract {
                    self.set_general(d, size, value);
                } else {
                    self.set_general(d, to, Expr::cast(Cast::Sext, size, to, value));
                }
            }
            Shape::ScalarElement => {
                let value = self.lane(n.into(), imm as u8, size);
                self.set_elements(d, size, vec![value]);
            }
            Shape::Imm => {
                let count = if full { 2 } else { 1 };
                let constant = Expr::int(if name == "mvni" { !imm } else { imm }, 8);
                let out = match name {
                    "bic" | "orr" => {
                        let (op, constant) = if name == "bic" { (Bin::And, Expr::int(!imm, 8)) } else { (Bin::Or, constant) };
                        self.elements(d, 8, full).into_iter().map(|e| Expr::bin(op, 8, e, constant.clone())).collect()
                    }
                    _ => vec![constant; count],
                };
                self.set_elements(d, 8, out);
            }
            Shape::Position => {
                // Whole elements stay whole when the distance allows it.
                let unit = [8u8, 4, 2].into_iter().find(|s| imm % u64::from(*s) == 0).unwrap_or(1);
                let (a, b) = (self.elements(n, unit, full), self.elements(m, unit, full));
                let count = a.len();
                let out = a.into_iter().chain(b).skip(imm as usize / usize::from(unit)).take(count).collect();
                self.set_elements(d, unit, out);
            }
            Shape::Table => {
                let halves: Vec<Expr> = (0..imm as usize)
                    .flat_map(|i| [VECTOR, VECTOR_HIGH].map(|place| Expr::Var(place + (usize::from(n) + i) % 32)))
                    .collect();
                let halves = self.keep(halves);
                let chosen = self.elements(m, 1, full);
                let mut out = Vec::new();
                for at in chosen {
                    let at = self.temp(Expr::cast(Cast::Zext, 1, 8, at));
                    let shift = Expr::bin(Bin::Shl, 8, Expr::bin(Bin::And, 8, at.clone(), Expr::int(7, 8)), Expr::int(3, 8));
                    let shift = self.temp(shift);
                    // Bytes chosen outside the table are zero.
                    let mut value = Expr::int(0, 1);
                    for (i, half) in halves.iter().enumerate().rev() {
                        let byte = Expr::cast(Cast::Trunc, 8, 1, Expr::bin(Bin::Shr, 8, half.clone(), shift.clone()));
                        let here = Expr::bin(Bin::ULt, 8, at.clone(), Expr::int(i as u64 * 8 + 8, 8));
                        value = Expr::Select(Box::new(here), Box::new(byte), Box::new(value), 1);
                    }
                    out.push(value);
                }
                self.set_elements(d, 1, out);
            }
            Shape::Load | Shape::LoadAfter | Shape::Store | Shape::StoreAfter => {
                let addr = Expr::Var(usize::from(crate::arm64::location(n)));
                let addr = self.temp(addr);
                let step: u64 = if full { 16 } else { 8 };
                let load = matches!(shape, Shape::Load | Shape::LoadAfter);
                // `ld2` and the like deal the elements out to the registers in turn.
                let dealt = !name.ends_with('1');
                if dealt {
                    let registers: Vec<Lanes> = (0..m).map(|i| self.elements((d + i) & 31, size, full)).collect();
                    let mut loaded: Vec<Lanes> = vec![Vec::new(); usize::from(m)];
                    for at in 0..step / u64::from(size) * u64::from(m) {
                        let (i, element) = ((at % u64::from(m)) as usize, (at / u64::from(m)) as usize);
                        let place = self.after(addr.clone(), Expr::int(at * u64::from(size), 8));
                        if load {
                            let value = self.temp(Expr::load(place, size));
                            loaded[i].push(value);
                        } else {
                            let value = registers[i][element].clone();
                            self.stmts.push(Stmt::Store { addr: place, size, float: false, value, from: Origins::default() });
                        }
                    }
                    for (i, lanes) in loaded.into_iter().enumerate().filter(|_| load) {
                        self.set_elements((d + i as u8) & 31, size, lanes);
                    }
                }
                for i in 0..if dealt { 0 } else { u64::from(m) } {
                    let register = usize::from((d + i as u8) & 31);
                    for (by, place) in [(0, VECTOR), (8, VECTOR_HIGH)] {
                        let at = self.after(addr.clone(), Expr::int(i * step + by, 8));
                        if load {
                            let value = if by < step { Expr::load(at, 8) } else { Expr::int(0, 8) };
                            self.set(place + register, value);
                        } else if by < step {
                            let value = Expr::Var(place + register);
                            self.stmts.push(Stmt::Store { addr: at, size: 8, float: false, value, from: Origins::default() });
                        }
                    }
                }
                if matches!(shape, Shape::LoadAfter | Shape::StoreAfter) {
                    let to = self.after(addr, Expr::int(u64::from(m) * step, 8));
                    self.set(usize::from(crate::arm64::location(n)), to);
                }
            }
            Shape::LoadAll
            | Shape::LoadAllAfter
            | Shape::LoadElement
            | Shape::LoadElementAfter
            | Shape::StoreElement
            | Shape::StoreElementAfter => {
                let base = usize::from(crate::arm64::location(n));
                let addr = self.temp(Expr::Var(base));
                for i in 0..m {
                    let register = (d + i) & 31;
                    let at = self.after(addr.clone(), Expr::int(u64::from(i * size), 8));
                    match shape {
                        Shape::LoadAll | Shape::LoadAllAfter => {
                            let one = self.temp(Expr::load(at, size));
                            self.set_elements(register, size, vec![one; usize::from(if full { 16 } else { 8 } / size)]);
                        }
                        Shape::LoadElement | Shape::LoadElementAfter => {
                            let mut lanes = self.elements(register, size, true);
                            lanes[imm as usize] = Expr::load(at, size);
                            self.set_elements(register, size, lanes);
                        }
                        _ => {
                            let value = self.lane(register.into(), imm as u8, size);
                            self.stmts.push(Stmt::Store { addr: at, size, float: false, value, from: Origins::default() });
                        }
                    }
                }
                if matches!(shape, Shape::LoadAllAfter | Shape::LoadElementAfter | Shape::StoreElementAfter) {
                    let to = self.after(addr, Expr::int(u64::from(m * size), 8));
                    self.set(base, to);
                }
            }
        }
        Some(())
    }
}
