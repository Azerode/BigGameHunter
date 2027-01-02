//! The x87 floating-point unit of x86 programs. On x64, compilers only use it for
//! `long double`.
//!
//! Its eight registers form a stack. Each instruction names them from the top,
//! so the same value changes its name when another one is pushed. Compilers
//! always know the depth of that stack: it is found first, and each position
//! then becomes a location like any other register. Values are kept as `double`.

use super::Context;
use super::ir::*;
use super::lift::Lifter;
use crate::image::Abi;
use crate::model::Function;
use crate::x64::*;
use std::collections::{BTreeMap, BTreeSet};

/// Depth of the floating-point stack inside one function.
#[derive(Default)]
pub struct Depths {
    /// Depth before the instruction at each address.
    pub before: BTreeMap<u64, u8>,
    /// Calls that leave a result on the stack.
    pub results: BTreeSet<u64>,
    /// The function itself leaves a result.
    pub returns: bool,
    /// How the instructions that change the rounding set it.
    pub rounding: BTreeMap<u64, Un>,
}

/// Compilers put the control word in memory, change a copy of it, and load the
/// copy, then the first one again. The bits that they add say how it rounds.
fn rounding(source: &Function) -> BTreeMap<u64, Un> {
    let mut last = None;
    let mut copies: BTreeMap<(Option<u8>, i64), Un> = BTreeMap::new();
    let mut out = BTreeMap::new();
    for i in source.instructions() {
        match (i.name, &i.operands[..]) {
            ("or" | "mov", [Operand::Reg(to), Operand::Imm(bits)]) => {
                let bits = if to.class == RegClass::GpHigh { bits & 0xff } else { bits >> 8 & 0xff };
                last = match bits {
                    4 => Some(Un::FFloor),
                    8 => Some(Un::FCeil),
                    0xc => Some(Un::FTrunc),
                    _ => last,
                };
            }
            ("mov", [Operand::Mem(m), Operand::Reg(_)]) if m.size == 2 => {
                last.take().and_then(|l| copies.insert((m.base, m.disp), l));
            }
            _ => {}
        }
    }
    for i in source.instructions().filter(|i| i.name == "fldcw") {
        if let Some(Operand::Mem(m)) = i.operands.first() {
            out.extend(copies.get(&(m.base, m.disp)).map(|u| (i.addr, *u)));
        }
    }
    out
}

/// Register position named by an operand.
fn position(o: Option<&Operand>) -> Option<u8> {
    match o {
        Some(Operand::Reg(r)) if r.class == RegClass::X87 => Some(r.num),
        _ => None,
    }
}

/// Values an instruction needs on the stack, and by how much it changes the depth.
fn effect(i: &Insn) -> (u8, i8) {
    let deepest = i.operands.iter().filter_map(|o| position(Some(o))).max().map_or(1, |n| n + 1);
    match i.name {
        "fld" => (position(i.operands.first()).map_or(0, |n| n + 1), 1),
        "fild" | "fbld" | "fld1" | "fldl2t" | "fldl2e" | "fldpi" | "fldlg2" | "fldln2" | "fldz" => (0, 1),
        "fstp" | "fistp" | "fisttp" | "fbstp" | "fcomp" | "ficomp" | "fucomp" | "fcomip" | "fucomip" => (deepest, -1),
        "faddp" | "fmulp" | "fsubp" | "fsubrp" | "fdivp" | "fdivrp" => (deepest.max(2), -1),
        "fcompp" | "fucompp" => (2, -2),
        "fyl2x" | "fyl2xp1" | "fpatan" => (2, -1),
        "fscale" | "fprem" | "fprem1" => (2, 0),
        "fptan" | "fsincos" | "fxtract" => (1, 1),
        "fldcw" | "fnstcw" | "fnstsw" | "fldenv" | "fnstenv" | "frstor" | "fnsave" | "fnclex" | "fninit" | "fnop"
        | "fwait" | "fincstp" | "fdecstp" | "ffree" => (0, 0),
        name if name.starts_with('f') => (deepest, 0),
        _ => (0, 0),
    }
}

/// What the code after a call does with the top of the stack.
#[derive(PartialEq)]
enum After {
    /// It uses a value that the call must have left.
    Taken,
    /// The function ends, and can return it.
    Returned,
    Nothing,
}

/// Jumps followed after a call.
const JUMPS: usize = 8;

fn after_call(source: &Function, call: &Insn, depth: u8) -> After {
    let mut depth = depth as i8;
    let mut at = call.end();
    let mut jumps = 0;
    while let Some(i) = source.code.get(&at) {
        let (needs, change) = effect(i);
        if needs as i8 > depth {
            return After::Taken;
        }
        depth += change;
        at = match i.target() {
            Some(to) if i.name == "jmp" && source.code.contains_key(&to) && jumps < JUMPS => {
                jumps += 1;
                to
            }
            _ if i.name == "ret" && depth == 0 => return After::Returned,
            _ if i.name == "call" || i.stops() => return After::Nothing,
            _ => i.end(),
        };
    }
    After::Nothing
}

pub fn depths(source: &Function, cx: &Context) -> Depths {
    let mut returned = BTreeSet::new();
    let (out, uneven) = depths_with(source, cx, &mut returned);
    // Another way out gives back a number, so these calls do too.
    if cx.program.image.abi == Abi::X86 && (out.returns || uneven) && !returned.is_empty() {
        return depths_with(source, cx, &mut returned).0;
    }
    out
}

/// `returned` has the calls that leave the result of the function, and receives
/// those that could. Also tells whether two ways to the same place do not leave
/// the same number of values.
fn depths_with(source: &Function, cx: &Context, returned: &mut BTreeSet<u64>) -> (Depths, bool) {
    let known = std::mem::take(returned);
    let mut out = Depths::default();
    let mut uneven = false;
    if cx.program.image.abi.is_arm64() {
        return (out, false);
    }
    out.rounding = rounding(source);
    let mut queue = vec![(source.addr, 0u8)];
    while let Some((mut at, mut depth)) = queue.pop() {
        while let Some(i) = source.code.get(&at) {
            if let Some(before) = out.before.get(&at) {
                uneven |= *before != depth;
                break;
            }
            out.before.insert(at, depth);
            let (_, change) = effect(i);
            depth = depth.saturating_add_signed(change).min(8);
            let target = cx.reached(i);
            let leaves = i.name == "jmp" && !target.is_some_and(|t| source.code.contains_key(&t));
            if i.name == "call" || leaves && !source.switches.contains_key(&i.addr) {
                if cx.takes_float(i, target) {
                    depth = depth.saturating_sub(1);
                }
                let result = cx.float_result(i, target).unwrap_or_else(|| {
                    let after = match leaves {
                        true if depth == 0 => After::Returned,
                        true => After::Nothing,
                        false => after_call(source, i, depth),
                    };
                    if after == After::Returned && target.is_none() {
                        returned.insert(at);
                    }
                    after == After::Taken || known.contains(&at)
                });
                if result {
                    out.results.insert(at);
                    depth = (depth + 1).min(8);
                }
                out.returns |= leaves && result;
            }
            if let Some(&t) = source.detours.get(&at).or_else(|| source.handlers.get(&at)) {
                queue.push((t, depth));
            } else if i.name == "ret" {
                out.returns |= depth > 0;
            }
            queue.extend(source.ways.get(&at).into_iter().flatten().map(|w| (w.start, 0)));
            if let Some(table) = source.switches.get(&i.addr) {
                queue.extend(table.targets.iter().map(|&t| (t, depth)));
            }
            if matches!(i.name, "j" | "jmp") {
                queue.extend(target.map(|t| (t, depth)));
            }
            if i.stops() || i.name == "call" && !super::build::returns(cx, i, target) {
                break;
            }
            at = i.end();
        }
    }
    (out, uneven)
}

impl Lifter<'_> {
    /// Removes the top, and gives its place.
    pub fn take_st(&mut self) -> Option<usize> {
        let top = self.place(0);
        self.pop_st();
        top
    }

    /// Location of the register `n` places below the top.
    fn place(&self, n: u8) -> Option<usize> {
        self.depth.checked_sub(n + 1).map(|p| FP_STACK + p as usize)
    }

    fn st(&self, n: u8) -> Expr {
        let bits = self.place(n).map_or(Expr::Unknown(8, 0), Expr::Var);
        Expr::cast(Cast::BitsToFloat, 8, 8, bits)
    }

    pub fn set_st(&mut self, n: u8, value: Expr) {
        if let Some(p) = self.place(n) {
            self.set(p, Expr::cast(Cast::FloatToBits, 8, 8, value));
        }
    }

    pub fn push_st(&mut self, value: Expr) {
        self.depth = (self.depth + 1).min(8);
        self.set_st(0, value);
    }

    fn pop_st(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    /// The memory operand as a `double`.
    fn memory_float(&mut self, m: &Mem) -> Expr {
        if m.size == 10 {
            // Extended values keep their place, with the precision of a `double`.
            if let Some(value) = self.extended_constant(m) {
                return Expr::Float(value, 8);
            }
            let bits = self.read(&Operand::Mem(Mem { size: 8, ..*m }), 8);
            return Expr::cast(Cast::BitsToFloat, 8, 8, bits);
        }
        let bits = self.read(&Operand::Mem(*m), m.size);
        let value = Expr::cast(Cast::BitsToFloat, m.size, m.size, bits);
        Expr::cast(Cast::FloatToFloat, m.size, 8, value)
    }

    /// The constant that an 80-bit operand names. Position independent x86 code
    /// reaches it from the register that holds the address of its tables.
    fn extended_constant(&self, m: &Mem) -> Option<f64> {
        let image = self.program?;
        let address = match image.got {
            _ if m.index.is_some() => return None,
            _ if m.rip || m.base.is_none() => m.disp as u64,
            // Places near `ebp` are those of the function's own variables.
            Some(got) if m.disp < if m.base == Some(5) { -0x1000 } else { 0 } => got.wrapping_add(m.disp as u64) & 0xffff_ffff,
            _ => return None,
        };
        image.section_at(address).filter(|s| m.rip || !s.write && !s.exec)?;
        image.bytes_at(address).get(..10).map(extended)
    }

    fn memory_int(&mut self, m: &Mem) -> Expr {
        let mut value = self.read(&Operand::Mem(*m), m.size);
        let mut size = m.size;
        if size == 2 {
            value = Expr::cast(Cast::Sext, 2, 4, value);
            size = 4;
        }
        Expr::cast(Cast::SIntToFloat, size, 8, value)
    }

    fn math(&self, name: &str, args: Vec<Expr>) -> Expr {
        let guessed_from = args.len();
        let types = vec![crate::ctype::CType::Float(8); args.len()];
        let callee = Callee::Import(name.to_string());
        Expr::Call(Box::new(Call { site: self.at, callee, args, types, guessed_from, size: 8, float: true, result: None }))
    }

    /// Returns false when the instruction is not supported.
    pub(super) fn x87(&mut self, i: &Insn) -> bool {
        let first = i.operands.first().copied();
        let memory = match first {
            Some(Operand::Mem(m)) => Some(m),
            _ => None,
        };
        let pops = |i: &Insn| effect(i).1.min(0).unsigned_abs();
        match i.name {
            "fld" => {
                let v = match memory {
                    Some(m) => self.memory_float(&m),
                    None => self.st(position(first.as_ref()).unwrap_or(0)),
                };
                self.push_st(v);
            }
            "fild" => {
                let Some(m) = memory else { return false };
                let v = self.memory_int(&m);
                self.push_st(v);
            }
            "fld1" | "fldl2t" | "fldl2e" | "fldpi" | "fldlg2" | "fldln2" | "fldz" => {
                use std::f64::consts::*;
                let v = match i.name {
                    "fld1" => 1.0,
                    "fldl2t" => LOG2_10,
                    "fldl2e" => LOG2_E,
                    "fldpi" => PI,
                    "fldlg2" => LOG10_2,
                    "fldln2" => LN_2,
                    _ => 0.0,
                };
                self.push_st(Expr::Float(v, 8));
            }
            "fst" | "fstp" => {
                let v = self.st(0);
                match memory {
                    Some(m) => {
                        let size = m.size.min(8);
                        let bits = Expr::cast(Cast::FloatToBits, size, size, Expr::cast(Cast::FloatToFloat, 8, size, v));
                        self.write(&Operand::Mem(Mem { size, ..m }), bits);
                    }
                    None => {
                        let n = position(first.as_ref()).unwrap_or(0);
                        if n > 0 {
                            self.set_st(n, v);
                        }
                    }
                }
                if i.name == "fstp" {
                    self.pop_st();
                }
            }
            "fist" | "fistp" | "fisttp" => {
                let Some(m) = memory else { return false };
                let (kind, value) = match self.rounds {
                    _ if i.name == "fisttp" => (Cast::FloatToInt, self.st(0)),
                    None => (Cast::FloatRound, self.st(0)),
                    Some(Un::FTrunc) => (Cast::FloatToInt, self.st(0)),
                    Some(op) => (Cast::FloatToInt, Expr::un(op, 8, self.st(0))),
                };
                let v = Expr::cast(kind, 8, m.size.max(4), value);
                self.write(&Operand::Mem(m), Expr::cast(Cast::Trunc, m.size.max(4), m.size, v));
                if i.name != "fist" {
                    self.pop_st();
                }
            }
            "fxch" => {
                let n = position(first.as_ref()).unwrap_or(1);
                let (a, b) = (self.st(0), self.st(n));
                let (a, b) = (self.temp(a), self.temp(b));
                self.set_st(0, b);
                self.set_st(n, a);
            }
            "fchs" | "fabs" | "fsqrt" => {
                let op = match i.name {
                    "fchs" => Un::FNeg,
                    "fabs" => Un::FAbs,
                    _ => Un::FSqrt,
                };
                self.set_st(0, Expr::un(op, 8, self.st(0)));
            }
            "frndint" => self.set_st(0, Expr::un(self.rounds.unwrap_or(Un::FNearest), 8, self.st(0))),
            "fsin" | "fcos" => {
                self.set_st(0, self.math(&i.name[1..], vec![self.st(0)]));
                self.set_status(Expr::int(0, 2));
            }
            "fptan" | "fsincos" => {
                let x = self.st(0);
                let x = self.temp(x);
                let first = self.math(if i.name == "fptan" { "tan" } else { "sin" }, vec![x.clone()]);
                self.set_st(0, first);
                self.push_st(if i.name == "fptan" { Expr::Float(1.0, 8) } else { self.math("cos", vec![x]) });
                self.set_status(Expr::int(0, 2));
            }
            "fpatan" | "fyl2x" | "fyl2xp1" => {
                let (x, y) = (self.st(0), self.st(1));
                let v = match i.name {
                    "fpatan" => self.math("atan2", vec![y, x]),
                    name => {
                        let x = if name == "fyl2x" { x } else { Expr::bin(Bin::FAdd, 8, x, Expr::Float(1.0, 8)) };
                        let log = self.math("log2", vec![x]);
                        let log = self.temp(log);
                        Expr::bin(Bin::FMul, 8, y, log)
                    }
                };
                self.set_st(1, v);
                self.pop_st();
            }
            "f2xm1" | "fscale" => {
                let x = if i.name == "f2xm1" { self.st(0) } else { self.math("trunc", vec![self.st(1)]) };
                let x = self.temp(x);
                let power = self.math("exp2", vec![x]);
                let power = self.temp(power);
                let v = if i.name == "f2xm1" {
                    Expr::bin(Bin::FSub, 8, power, Expr::Float(1.0, 8))
                } else {
                    Expr::bin(Bin::FMul, 8, self.st(0), power)
                };
                self.set_st(0, v);
            }
            "fprem" | "fprem1" => {
                let name = if i.name == "fprem" { "fmod" } else { "remainder" };
                self.set_st(0, self.math(name, vec![self.st(0), self.st(1)]));
                // The instruction is repeated until a flag says it is done.
                self.compared = None;
                self.set_status(Expr::int(0, 2));
            }
            "fcom" | "fcomp" | "fcompp" | "fucom" | "fucomp" | "fucompp" | "ficom" | "ficomp" | "ftst" | "fcomi"
            | "fcomip" | "fucomi" | "fucomip" => {
                let b = match memory {
                    Some(m) if i.name.starts_with("fi") => self.memory_int(&m),
                    Some(m) => self.memory_float(&m),
                    None if i.name == "ftst" => Expr::Float(0.0, 8),
                    None => self.st(position(i.operands.get(1)).unwrap_or(1)),
                };
                let a = self.st(0);
                let (a, b) = (self.temp(a), self.temp(b));
                if i.name.contains("comi") && !i.name.starts_with("fi") {
                    self.flags(FlagOp::Float, 8, a, b, Expr::int(0, 1));
                } else {
                    self.compared = Some((a.clone(), b.clone()));
                    self.set_status(Expr::cast(Cast::Trunc, 8, 2, Expr::bin(Bin::FStatus, 8, a, b)));
                }
                (0..pops(i)).for_each(|_| self.pop_st());
            }
            "fnstsw" => {
                let compared = self.compared.clone();
                if let Some(o) = first {
                    self.write(&o, Expr::Var(FP_STATUS));
                }
                self.compared = compared;
            }
            "fcmov" => {
                let c = self.cond(i.cond.unwrap_or(0));
                let n = position(i.operands.get(1)).unwrap_or(1);
                let (yes, no) = (Expr::Var(self.place(n).unwrap_or(FP_STACK)), Expr::Var(self.place(0).unwrap_or(FP_STACK)));
                let v = Expr::Select(Box::new(c), Box::new(yes), Box::new(no), 8);
                self.set_st(0, Expr::cast(Cast::BitsToFloat, 8, 8, v));
            }
            // Compilers change the rounding for one operation, and put it back.
            "fldcw" => {
                let changed = self.rounding.get(&i.addr).copied();
                self.rounds = changed.or(if self.rounds.is_none() && self.rounding.is_empty() { Some(Un::FTrunc) } else { None });
            }
            "fnstcw" => {
                if let Some(m) = memory {
                    self.write(&Operand::Mem(m), Expr::Unknown(2, 0));
                }
            }
            "fnop" | "fnclex" | "ffree" | "fninit" => {}
            name => {
                let base = name.strip_suffix('p').unwrap_or(name);
                let integer = base.starts_with("fi");
                let plain = if integer { &base[2..] } else { &base[1..] };
                let (op, reversed) = match plain {
                    "add" => (Bin::FAdd, false),
                    "mul" => (Bin::FMul, false),
                    "sub" => (Bin::FSub, false),
                    "subr" => (Bin::FSub, true),
                    "div" => (Bin::FDiv, false),
                    "divr" => (Bin::FDiv, true),
                    _ => return false,
                };
                let (to, a, b) = match memory {
                    Some(m) => {
                        let b = if integer { self.memory_int(&m) } else { self.memory_float(&m) };
                        (0, self.st(0), b)
                    }
                    None => {
                        let to = position(i.operands.first()).unwrap_or(0);
                        let from = position(i.operands.get(1)).unwrap_or(0);
                        (to, self.st(to), self.st(from))
                    }
                };
                let (a, b) = if reversed { (b, a) } else { (a, b) };
                self.set_st(to, Expr::bin(op, 8, a, b));
                (0..pops(i)).for_each(|_| self.pop_st());
            }
        }
        true
    }

    fn set_status(&mut self, value: Expr) {
        self.set(FP_STATUS, value);
    }
}

/// An 80-bit value from memory.
fn extended(bytes: &[u8]) -> f64 {
    let mantissa = bytes[..8].iter().rev().fold(0u64, |n, &b| n << 8 | u64::from(b));
    let top = u16::from_le_bytes([bytes[8], bytes[9]]);
    let exponent = i32::from(top & 0x7fff);
    let scale = exponent - 16383 - 63;
    let value = match exponent {
        0x7fff if mantissa << 1 == 0 => f64::INFINITY,
        0x7fff => f64::NAN,
        // In two steps, since the scale alone may be too small.
        _ => mantissa as f64 * 2f64.powi(scale / 2) * 2f64.powi(scale - scale / 2),
    };
    if top >> 15 == 1 { -value } else { value }
}

/// A test on the status word of a comparison, as a plain comparison.
pub fn status_test(e: &Expr) -> Option<Expr> {
    let mut found: Option<(Expr, Expr)> = None;
    let mut several = false;
    e.visit(&mut |e| {
        if let Expr::Bin(Bin::FStatus, _, a, b) = e {
            let pair = ((**a).clone(), (**b).clone());
            several |= found.as_ref().is_some_and(|f| *f != pair);
            found = Some(pair);
        }
    });
    let (a, b) = found.filter(|_| !several)?;
    let test = |status: u64| evaluate(e, status).map(|v| v != 0);
    let (less, greater, equal, unordered) = (test(0x100)?, test(0)?, test(0x4000)?, test(0x4500)?);
    let compare = |op, x: &Expr, y: &Expr| Expr::bin(op, 8, x.clone(), y.clone());
    let not = |e: Expr| Expr::un(Un::LogNot, 1, e);
    let positive = |less, greater, equal| match (less, greater, equal) {
        (false, false, false) => Expr::int(0, 1),
        (true, false, false) => compare(Bin::FLt, &a, &b),
        (false, true, false) => compare(Bin::FLt, &b, &a),
        (false, false, true) => compare(Bin::FEq, &a, &b),
        (true, false, true) => compare(Bin::FLe, &a, &b),
        (false, true, true) => compare(Bin::FLe, &b, &a),
        (true, true, false) => {
            Expr::bin(Bin::LogAnd, 1, compare(Bin::FNe, &a, &b), not(compare(Bin::FUnordered, &a, &b)))
        }
        (true, true, true) => not(compare(Bin::FUnordered, &a, &b)),
    };
    Some(match (less, greater, equal, unordered) {
        (true, true, true, true) => Expr::int(1, 1),
        (true, true, false, true) => compare(Bin::FNe, &a, &b),
        // True for values that are not numbers: the opposite test is not.
        (.., true) => not(positive(!less, !greater, !equal)),
        _ => positive(less, greater, equal),
    })
}

/// Value of an expression for one status word.
fn evaluate(e: &Expr, status: u64) -> Option<u64> {
    Some(match e {
        Expr::Const(v, _) => *v,
        Expr::Bin(Bin::FStatus, ..) => status,
        Expr::Cast(Cast::Zext, _, _, x) => evaluate(x, status)?,
        Expr::Cast(Cast::Trunc, _, to, x) => evaluate(x, status)? & mask(*to),
        Expr::Un(Un::LogNot, _, x) => u64::from(evaluate(x, status)? == 0),
        // The rest of a register that receives the status is not used.
        Expr::Bin(Bin::Or, _, a, b) if evaluate(a, status).is_none() => evaluate(b, status)?,
        Expr::Bin(op, size, a, b) => {
            let b = evaluate(b, status)?;
            let a = evaluate(a, status)?;
            let v = match op {
                Bin::Add => a.wrapping_add(b),
                Bin::Sub => a.wrapping_sub(b),
                Bin::And => a & b,
                Bin::Or => a | b,
                Bin::Xor => a ^ b,
                Bin::Shr if b < 64 => a >> b,
                Bin::Shl if b < 64 => a << b,
                Bin::Eq => u64::from(a == b),
                Bin::Ne => u64::from(a != b),
                Bin::ULt => u64::from(a < b),
                Bin::ULe => u64::from(a <= b),
                Bin::SLt => u64::from(sign_extend(a, *size) < sign_extend(b, *size)),
                Bin::SLe => u64::from(sign_extend(a, *size) <= sign_extend(b, *size)),
                _ => return None,
            };
            if op.is_compare() { v } else { v & mask(*size) }
        }
        // Even parity of the low byte.
        Expr::Cond(code @ (10 | 11), flags) => {
            let Expr::Flags { result, .. } = &**flags else { return None };
            let even = (evaluate(result, status)? as u8).count_ones() % 2 == 0;
            u64::from(even == (*code == 10))
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extended_values() {
        assert_eq!(extended(&[0, 0, 0, 0, 0, 0, 0, 0x80, 0xff, 0x3f]), 1.0);
        assert_eq!(extended(&[0, 0, 0, 0, 0, 0, 0, 0xa0, 0x00, 0xc0]), -2.5);
        assert_eq!(extended(&[0; 10]), 0.0);
    }

    #[test]
    fn status_tests() {
        let (a, b) = (Expr::Var(100), Expr::Var(101));
        let high = Expr::bin(Bin::Shr, 8, Expr::bin(Bin::FStatus, 8, a.clone(), b.clone()), Expr::int(8, 8));
        let test = |bits| Expr::bin(Bin::Eq, 8, Expr::bin(Bin::And, 8, high.clone(), Expr::int(bits, 8)), Expr::int(0, 8));
        // test ah, 0x45; je: greater
        assert_eq!(status_test(&test(0x45)), Some(Expr::bin(Bin::FLt, 8, b.clone(), a.clone())));
        // test ah, 5; je: greater or equal
        assert_eq!(status_test(&test(5)), Some(Expr::bin(Bin::FLe, 8, b, a)));
    }
}
