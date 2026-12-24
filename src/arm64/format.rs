//! Prints instructions the way assemblers write them.

use super::*;

pub const CONDITIONS: [&str; 16] =
    ["eq", "ne", "cs", "cc", "mi", "pl", "vs", "vc", "hi", "ls", "ge", "lt", "gt", "le", "al", "nv"];
const SHIFTS: [&str; 4] = ["lsl", "lsr", "asr", "ror"];

/// A general register. Number 31 reads as zero.
fn r(n: u8, size: u8) -> String {
    let letter = if size == 8 { 'x' } else { 'w' };
    if n == LAST { format!("{letter}zr") } else { format!("{letter}{n}") }
}

/// Same, but number 31 is the stack pointer.
fn sp(n: u8, size: u8) -> String {
    match (n, size) {
        (LAST, 8) => "sp".into(),
        (LAST, _) => "wsp".into(),
        _ => r(n, size),
    }
}

fn v(n: u8, size: u8) -> String {
    let letter = match size {
        1 => 'b',
        2 => 'h',
        4 => 's',
        8 => 'd',
        _ => 'q',
    };
    format!("{letter}{n}")
}

/// A vector register with its element type.
fn lanes(n: u8, lane: u8, full: bool) -> String {
    let (letter, size) = (letter(lane), if full { 16 } else { 8 });
    format!("v{n}.{}{letter}", size / lane.max(1))
}

fn letter(lane: u8) -> char {
    match lane {
        1 => 'b',
        2 => 'h',
        4 => 's',
        _ => 'd',
    }
}

fn number(value: i64) -> String {
    format!("#{value}")
}

fn hex(value: u64) -> String {
    format!("#0x{value:x}")
}

fn shift_name(s: Shift) -> &'static str {
    SHIFTS[s as usize]
}

fn source(b: Source, size: u8, stack: bool) -> String {
    match b {
        Source::Imm(v) if v >= 4096 && v & 0xfff == 0 => format!("{}, lsl #12", hex(v >> 12)),
        Source::Imm(v) => hex(v),
        Source::Shifted { m, by: 0, shift: Shift::Lsl } => r(m, size),
        Source::Shifted { m, by, shift } => format!("{}, {} #{by}", r(m, size), shift_name(shift)),
        Source::Extended { m, signed, size: from, by } => {
            let register = r(m, if from == 8 { 8 } else { 4 });
            if stack && !signed && from == size {
                return if by == 0 { register } else { format!("{register}, lsl #{by}") };
            }
            let kind = format!("{}xt{}", if signed { 's' } else { 'u' }, extension(from));
            if by == 0 { format!("{register}, {kind}") } else { format!("{register}, {kind} #{by}") }
        }
    }
}

fn extension(size: u8) -> char {
    match size {
        1 => 'b',
        2 => 'h',
        4 => 'w',
        _ => 'x',
    }
}

fn address(a: Address) -> String {
    match a {
        Address::Offset { n, by: 0 } => format!("[{}]", sp(n, 8)),
        Address::Offset { n, by } => format!("[{}, {}]", sp(n, 8), number(by)),
        Address::Before { n, by } => format!("[{}, {}]!", sp(n, 8), number(by)),
        Address::After { n, by } => format!("[{}], {}", sp(n, 8), number(by)),
        Address::Indexed { n, m, signed, size, shift } => {
            let kind = match (signed, size) {
                (false, 8) if shift == 0 => String::new(),
                (false, 8) => ", lsl".into(),
                _ => format!(", {}xt{}", if signed { 's' } else { 'u' }, extension(size)),
            };
            let by = if shift > 0 { format!(" #{shift}") } else { String::new() };
            format!("[{}, {}{kind}{by}]", sp(n, 8), r(m, size))
        }
        Address::Fixed(to) => format!("0x{to:x}"),
    }
}

fn access(a: Access) -> String {
    let registers = |t: u8| if a.vector { v(t, a.size) } else { r(t, a.signed.unwrap_or(if a.size == 8 { 8 } else { 4 })) };
    let sign = if a.signed.is_some() { "s" } else { "" };
    let verb = if a.load { "ld" } else { "st" };
    let small = match a.size {
        _ if a.vector => "",
        1 => "b",
        2 => "h",
        4 if a.signed.is_some() => "w",
        _ => "",
    };
    if let Some(t2) = a.second {
        return format!("{verb}p{sign}{small} {}, {}, {}", registers(a.t), registers(t2), address(a.address));
    }
    let kind = match a.order {
        Order::Ordered if a.load => "ar",
        Order::Ordered => "lr",
        Order::Unscaled => "ur",
        Order::None => "r",
    };
    format!("{verb}{kind}{sign}{small} {}, {}", registers(a.t), address(a.address))
}

fn bit_field(field: Field, size: u8, d: u8, n: u8, rotate: u8, top: u8) -> String {
    let width = size * 8;
    let (rd, rn) = (r(d, size), r(n, size));
    let sign = if field == Field::Signed { 's' } else { 'u' };
    if field == Field::Insert {
        return match (top < rotate, n) {
            (true, LAST) => format!("bfc {rd}, #{}, #{}", width - rotate, top + 1),
            (true, _) => format!("bfi {rd}, {rn}, #{}, #{}", width - rotate, top + 1),
            _ => format!("bfxil {rd}, {rn}, #{rotate}, #{}", top - rotate + 1),
        };
    }
    if top == width - 1 {
        return format!("{} {rd}, {rn}, #{rotate}", if sign == 's' { "asr" } else { "lsr" });
    }
    if sign == 'u' && top + 1 == rotate {
        return format!("lsl {rd}, {rn}, #{}", width - rotate);
    }
    if top < rotate {
        return format!("{sign}bfiz {rd}, {rn}, #{}, #{}", width - rotate, top + 1);
    }
    let whole = rotate == 0 && (sign == 's' || size == 4);
    match top {
        7 if whole => format!("{sign}xtb {rd}, {}", r(n, 4)),
        15 if whole => format!("{sign}xth {rd}, {}", r(n, 4)),
        31 if whole => format!("sxtw {rd}, {}", r(n, 4)),
        _ => format!("{sign}bfx {rd}, {rn}, #{rotate}, #{}", top - rotate + 1),
    }
}

fn rounding(r: Rounding) -> char {
    match r {
        Rounding::Nearest => 'n',
        Rounding::Up => 'p',
        Rounding::Down => 'm',
        Rounding::Zero => 'z',
        Rounding::Away => 'a',
        Rounding::Current => 'i',
        Rounding::Exact => 'x',
    }
}

fn vector(i: &Vector) -> String {
    let Vector { name, full, lane, d, n, m, imm, .. } = *i;
    let all = |x| lanes(x, lane, full);
    let half = |x| lanes(x, lane / 2, full);
    let wide = |x| lanes(x, lane, true);
    // Instructions that use the upper half of the short registers.
    let second = if full { "2" } else { "" };
    let element = |x: u8, lane: u8, at: u64| format!("v{x}.{}[{at}]", letter(lane));
    let general = r(n, if lane == 8 { 8 } else { 4 });
    match i.shape {
        Shape::Two => format!("{name} {}, {}", all(d), all(n)),
        Shape::Three if name == "orr" && n == m => format!("mov {}, {}", all(d), all(n)),
        Shape::Three => format!("{name} {}, {}, {}", all(d), all(n), all(m)),
        Shape::ScalarTwo => format!("{name} {}, {}", v(d, lane), v(n, lane)),
        Shape::ScalarThree => format!("{name} {}, {}, {}", v(d, lane), v(n, lane), v(m, lane)),
        Shape::Across => {
            let to = if name.ends_with("lv") { lane * 2 } else { lane };
            format!("{name} {}, {}", v(d, to), all(n))
        }
        Shape::Pair => format!("{name} {}, {}", v(d, lane), lanes(n, lane, lane == 8)),
        Shape::Shift => format!("{name} {}, {}, #{imm}", all(d), all(n)),
        Shape::ScalarShift => format!("{name} {}, {}, #{imm}", v(d, lane), v(n, lane)),
        Shape::Longer if name.ends_with("lp") => format!("{name} {}, {}", all(d), half(n)),
        Shape::Longer => format!("{name}{second} {}, {}", wide(d), half(n)),
        Shape::LongerThree => format!("{name}{second} {}, {}, {}", wide(d), half(n), half(m)),
        Shape::WiderThree => format!("{name}{second} {}, {}, {}", wide(d), wide(n), half(m)),
        Shape::Shorter => format!("{name}{second} {}, {}", all(d), lanes(n, lane * 2, true)),
        Shape::ShorterThree => {
            let from = |x| lanes(x, lane * 2, true);
            format!("{name}{second} {}, {}, {}", all(d), from(n), from(m))
        }
        Shape::LongerShift if imm == 0 => format!("{}xtl{second} {}, {}", &name[..1], wide(d), half(n)),
        Shape::LongerShift => format!("{name}{second} {}, {}, #{imm}", wide(d), half(n)),
        Shape::ShorterShift => format!("{name}{second} {}, {}, #{imm}", all(d), lanes(n, lane * 2, true)),
        Shape::Zero => format!("{name} {}, {}, #0{}", all(d), all(n), if name.starts_with('f') { ".0" } else { "" }),
        Shape::ScalarZero => format!("{name} {}, {}, #0{}", v(d, lane), v(n, lane), if name.starts_with('f') { ".0" } else { "" }),
        Shape::FromRegister => format!("{name} {}, {general}", all(d)),
        Shape::FromElement => format!("{name} {}, {}", all(d), element(n, lane, imm)),
        Shape::InsertRegister => format!("{name} {}, {general}", element(d, lane, imm)),
        Shape::InsertElement => format!("{name} {}, {}", element(d, lane, imm), element(n, lane, m.into())),
        Shape::Extract => {
            let name = if lane >= 4 { "mov" } else { name };
            format!("{name} {}, {}", r(d, if lane == 8 { 8 } else { 4 }), element(n, lane, imm))
        }
        Shape::ExtractSigned => format!("{name} {}, {}", r(d, if full { 8 } else { 4 }), element(n, lane, imm)),
        Shape::ScalarElement => format!("{name} {}, {}", v(d, lane), element(n, lane, imm)),
        Shape::Imm => {
            let value = if lane == 8 { imm } else { imm & ((1 << (lane * 8)) - 1) };
            let to = if lane == 8 && !full { v(d, 8) } else { all(d) };
            format!("{name} {to}, {}", hex(value))
        }
        Shape::ByElement => format!("{name} {}, {}, {}", all(d), all(n), element(m, lane, imm)),
        Shape::ScalarByElement => format!("{name} {}, {}, {}", v(d, lane), v(n, lane), element(m, lane, imm)),
        Shape::Position => format!("{name} {}, {}, {}, #{imm}", all(d), all(n), all(m)),
        Shape::Table => {
            let first = lanes(n, 1, true);
            let list = if imm == 1 { first } else { format!("{first}-{}", lanes((n + imm as u8 - 1) & 31, 1, true)) };
            format!("{name} {}, {{{list}}}, {}", all(d), all(m))
        }
        Shape::LoadElement | Shape::StoreElement | Shape::LoadElementAfter | Shape::StoreElementAfter => {
            let one = |x: u8| format!("v{}.{}", x & 31, letter(lane));
            let list = if m == 1 { one(d) } else { format!("{}-{}", one(d), one(d + m - 1)) };
            let after = matches!(i.shape, Shape::LoadElementAfter | Shape::StoreElementAfter);
            let moved = if after { format!(", #{}", m * lane) } else { String::new() };
            format!("{name} {{{list}}}[{imm}], [{}]{moved}", sp(n, 8))
        }
        Shape::Load | Shape::Store | Shape::LoadAfter | Shape::StoreAfter | Shape::LoadAll | Shape::LoadAllAfter => {
            let list: Vec<String> = (0..m).map(|k| all((d + k) & 31)).collect();
            let list = match &list[..] {
                [first, .., last] => format!("{first}-{last}"),
                _ => list.join(", "),
            };
            let moved = match i.shape {
                Shape::LoadAfter | Shape::StoreAfter => format!(", #{}", m * if full { 16 } else { 8 }),
                Shape::LoadAllAfter => format!(", #{}", m * lane),
                _ => String::new(),
            };
            format!("{name} {{{list}}}, [{}]{moved}", sp(n, 8))
        }
    }
}

fn add_sub(sub: bool, flags: bool, size: u8, d: u8, n: u8, b: Source) -> String {
    let name = match (sub, flags) {
        (false, false) => "add",
        (false, true) => "adds",
        (true, false) => "sub",
        (true, true) => "subs",
    };
    let compare = if sub { "cmp" } else { "cmn" };
    if let Source::Shifted { .. } = b {
        let b = source(b, size, false);
        return match (d, n) {
            (LAST, _) if flags => format!("{compare} {}, {b}", r(n, size)),
            (_, LAST) if sub => format!("neg{} {}, {b}", if flags { "s" } else { "" }, r(d, size)),
            _ => format!("{name} {}, {}, {b}", r(d, size), r(n, size)),
        };
    }
    let text = source(b, size, n == LAST || (d == LAST && !flags));
    match (d, n) {
        (LAST, _) if flags => format!("{compare} {}, {text}", sp(n, size)),
        (LAST, _) | (_, LAST) if !sub && !flags && b == Source::Imm(0) => format!("mov {}, {}", sp(d, size), sp(n, size)),
        _ => format!("{name} {}, {}, {text}", if flags { r(d, size) } else { sp(d, size) }, sp(n, size)),
    }
}

fn logic(op: Logic, not: bool, flags: bool, size: u8, registers: (u8, u8), b: Source) -> String {
    let (d, n) = registers;
    let name = match (op, not, flags) {
        (Logic::And, false, false) => "and",
        (Logic::And, false, true) => "ands",
        (Logic::And, true, false) => "bic",
        (Logic::And, true, true) => "bics",
        (Logic::Or, false, _) => "orr",
        (Logic::Or, true, _) => "orn",
        (Logic::Xor, false, _) => "eor",
        (Logic::Xor, true, _) => "eon",
    };
    let to = if matches!(b, Source::Imm(_)) && !flags { sp(d, size) } else { r(d, size) };
    let text = match b {
        Source::Imm(v) => hex(v),
        _ => source(b, size, false),
    };
    let plain = matches!(b, Source::Imm(_) | Source::Shifted { by: 0, shift: Shift::Lsl, .. });
    match op {
        Logic::And if flags && !not && d == LAST => format!("tst {}, {text}", r(n, size)),
        Logic::Or if n == LAST && !not && plain => format!("mov {to}, {text}"),
        Logic::Or if n == LAST && not => format!("mvn {to}, {text}"),
        _ => format!("{name} {to}, {}, {text}", r(n, size)),
    }
}

pub fn text(op: Op) -> String {
    match op {
        Op::Address { d, to, page } => format!("{} {}, 0x{to:x}", if page { "adrp" } else { "adr" }, r(d, 8)),
        Op::AddSub { sub, flags, size, d, n, b } => add_sub(sub, flags, size, d, n, b),
        Op::Logic { op, not, flags, size, d, n, b } => logic(op, not, flags, size, (d, n), b),
        Op::Move { size, d, value } => format!("mov {}, {}", r(d, size), hex(value)),
        Op::MoveKeep { size, d, value, by } => {
            let shift = if by > 0 { format!(", lsl #{by}") } else { String::new() };
            format!("movk {}, {}{shift}", r(d, size), hex(value.into()))
        }
        Op::Bits { field, size, d, n, rotate, top } => bit_field(field, size, d, n, rotate, top),
        Op::Extract { size, d, n, m, by } if n == m => format!("ror {}, {}, #{by}", r(d, size), r(n, size)),
        Op::Extract { size, d, n, m, by } => format!("extr {}, {}, {}, #{by}", r(d, size), r(n, size), r(m, size)),
        Op::AddCarry { sub, flags, size, d, n, m } => {
            let s = if flags { "s" } else { "" };
            match (sub, n) {
                (true, LAST) => format!("ngc{s} {}, {}", r(d, size), r(m, size)),
                _ => {
                    let name = if sub { "sbc" } else { "adc" };
                    format!("{name}{s} {}, {}, {}", r(d, size), r(n, size), r(m, size))
                }
            }
        }
        Op::Select { op, size, d, n, m, cond } => {
            let opposite = CONDITIONS[usize::from(cond ^ 1)];
            let same = n == m && cond < 14;
            match op {
                Select::Increment if same && n == LAST => format!("cset {}, {opposite}", r(d, size)),
                Select::Invert if same && n == LAST => format!("csetm {}, {opposite}", r(d, size)),
                Select::Increment if same => format!("cinc {}, {}, {opposite}", r(d, size), r(n, size)),
                Select::Invert if same => format!("cinv {}, {}, {opposite}", r(d, size), r(n, size)),
                Select::Negate if same => format!("cneg {}, {}, {opposite}", r(d, size), r(n, size)),
                _ => {
                    let name = ["csel", "csinc", "csinv", "csneg"][op as usize];
                    let cond = CONDITIONS[usize::from(cond)];
                    format!("{name} {}, {}, {}, {cond}", r(d, size), r(n, size), r(m, size))
                }
            }
        }
        Op::CompareIf { add, size, n, b, otherwise, cond } => {
            let name = if add { "ccmn" } else { "ccmp" };
            let cond = CONDITIONS[usize::from(cond)];
            format!("{name} {}, {}, {}, {cond}", r(n, size), source(b, size, false), hex(otherwise.into()))
        }
        Op::Unary { op, size, d, n } => {
            let name = match op {
                Unary::ReverseBits => "rbit",
                Unary::ReverseBytes(2) => "rev16",
                Unary::ReverseBytes(4) if size == 8 => "rev32",
                Unary::ReverseBytes(_) => "rev",
                Unary::LeadingZeros => "clz",
                Unary::LeadingSigns => "cls",
            };
            format!("{name} {}, {}", r(d, size), r(n, size))
        }
        Op::Binary { op, size, d, n, m } => {
            let name = match op {
                Binary::UDiv => "udiv",
                Binary::SDiv => "sdiv",
                Binary::Shift(s) => shift_name(s),
            };
            format!("{name} {}, {}, {}", r(d, size), r(n, size), r(m, size))
        }
        Op::MulAdd { sub, size, d, n, m, a } => {
            let registers = format!("{}, {}, {}", r(d, size), r(n, size), r(m, size));
            match (sub, a) {
                (false, LAST) => format!("mul {registers}"),
                (true, LAST) => format!("mneg {registers}"),
                (false, _) => format!("madd {registers}, {}", r(a, size)),
                (true, _) => format!("msub {registers}, {}", r(a, size)),
            }
        }
        Op::MulAddLong { sub, signed, d, n, m, a } => {
            let sign = if signed { 's' } else { 'u' };
            let registers = format!("{}, {}, {}", r(d, 8), r(n, 4), r(m, 4));
            match (sub, a) {
                (false, LAST) => format!("{sign}mull {registers}"),
                (true, LAST) => format!("{sign}mnegl {registers}"),
                (false, _) => format!("{sign}maddl {registers}, {}", r(a, 8)),
                (true, _) => format!("{sign}msubl {registers}, {}", r(a, 8)),
            }
        }
        Op::MulHigh { signed, d, n, m } => {
            format!("{}mulh {}, {}, {}", if signed { 's' } else { 'u' }, r(d, 8), r(n, 8), r(m, 8))
        }
        Op::Access(a) => access(a),
        Op::StoreExclusive { size, s, t, second, n, order } => {
            let kind = if order == Order::Ordered { "l" } else { "" };
            let pair = if second.is_some() { "p" } else { "r" };
            let registers = second.map_or(r(t, size), |u| format!("{}, {}", r(t, size), r(u, size)));
            format!("st{kind}x{pair}{} {}, {registers}, [{}]", suffix(size), r(s, 4), sp(n, 8))
        }
        Op::LoadExclusive { size, t, second, n, order } => {
            let kind = if order == Order::Ordered { "a" } else { "" };
            let pair = if second.is_some() { "p" } else { "r" };
            let registers = second.map_or(r(t, size), |u| format!("{}, {}", r(t, size), r(u, size)));
            format!("ld{kind}x{pair}{} {registers}, [{}]", suffix(size), sp(n, 8))
        }
        Op::Atomic { op, size, s, t, n, acquire, release } => {
            let name = match op {
                Atomic::Add => "ldadd",
                Atomic::Clear => "ldclr",
                Atomic::Xor => "ldeor",
                Atomic::Set => "ldset",
                Atomic::SMax => "ldsmax",
                Atomic::SMin => "ldsmin",
                Atomic::UMax => "ldumax",
                Atomic::UMin => "ldumin",
                Atomic::Swap => "swp",
                Atomic::Compare => "cas",
            };
            let order = format!("{}{}", if acquire { "a" } else { "" }, if release { "l" } else { "" });
            if t == LAST && !acquire && name.starts_with("ld") {
                return format!("st{}{order}{} {}, [{}]", &name[2..], suffix(size), r(s, size), sp(n, 8));
            }
            format!("{name}{order}{} {}, {}, [{}]", suffix(size), r(s, size), r(t, size), sp(n, 8))
        }
        Op::Jump(to) => format!("b 0x{to:x}"),
        Op::JumpIf { cond, to } => format!("b.{} 0x{to:x}", CONDITIONS[usize::from(cond)]),
        Op::JumpZero { size, t, zero, to } => format!("cb{}z {}, 0x{to:x}", if zero { "" } else { "n" }, r(t, size)),
        Op::JumpBit { t, bit, set, to } => {
            let register = r(t, if bit > 31 { 8 } else { 4 });
            format!("tb{}z {register}, #{bit}, 0x{to:x}", if set { "n" } else { "" })
        }
        Op::Call(to) => format!("bl 0x{to:x}"),
        Op::CallRegister(n) => format!("blr {}", r(n, 8)),
        Op::JumpRegister(n) => format!("br {}", r(n, 8)),
        Op::Return(LINK) => "ret".into(),
        Op::Return(n) => format!("ret {}", r(n, 8)),
        Op::FloatUnary { op, size, d, n } => {
            let (name, to) = match op {
                FloatUnary::Move => ("fmov".to_string(), size),
                FloatUnary::Abs => ("fabs".into(), size),
                FloatUnary::Neg => ("fneg".into(), size),
                FloatUnary::Sqrt => ("fsqrt".into(), size),
                FloatUnary::Convert(to) => ("fcvt".into(), to),
                FloatUnary::Round(how) => (format!("frint{}", rounding(how)), size),
            };
            format!("{name} {}, {}", v(d, to), v(n, size))
        }
        Op::FloatBinary { op, size, d, n, m } => {
            let name = ["fmul", "fdiv", "fadd", "fsub", "fmax", "fmin", "fmaxnm", "fminnm", "fnmul"][op as usize];
            format!("{name} {}, {}, {}", v(d, size), v(n, size), v(m, size))
        }
        Op::FloatMulAdd { size, d, n, m, a, negate_product, negate_a } => {
            let name = match (negate_product, negate_a) {
                (false, false) => "fmadd",
                (true, false) => "fmsub",
                (true, true) => "fnmadd",
                (false, true) => "fnmsub",
            };
            format!("{name} {}, {}, {}, {}", v(d, size), v(n, size), v(m, size), v(a, size))
        }
        Op::FloatCompare { size, n, m, signals } => {
            let second = m.map_or("#0.0".to_string(), |m| v(m, size));
            format!("fcmp{} {}, {second}", if signals { "e" } else { "" }, v(n, size))
        }
        Op::FloatCompareIf { size, n, m, otherwise, cond, signals } => {
            let name = if signals { "fccmpe" } else { "fccmp" };
            let cond = CONDITIONS[usize::from(cond)];
            format!("{name} {}, {}, {}, {cond}", v(n, size), v(m, size), hex(otherwise.into()))
        }
        Op::FloatSelect { size, d, n, m, cond } => {
            let cond = CONDITIONS[usize::from(cond)];
            format!("fcsel {}, {}, {}, {cond}", v(d, size), v(n, size), v(m, size))
        }
        Op::FloatImm { size, d, bits } => format!("fmov {}, #{:.18e}", v(d, size), f64::from_bits(bits)),
        Op::ToInt { signed, round, int, float, d, n, fraction } => {
            let sign = if signed { 's' } else { 'u' };
            let last = if fraction > 0 { format!(", #{fraction}") } else { String::new() };
            format!("fcvt{}{sign} {}, {}{last}", rounding(round), r(d, int), v(n, float))
        }
        Op::ToFloat { signed, int, float, d, n, fraction } => {
            let sign = if signed { 's' } else { 'u' };
            let last = if fraction > 0 { format!(", #{fraction}") } else { String::new() };
            format!("{sign}cvtf {}, {}{last}", v(d, float), r(n, int))
        }
        Op::FloatBits { to_float, d, n, upper: true, .. } => {
            if to_float { format!("fmov v{d}.d[1], {}", r(n, 8)) } else { format!("fmov {}, v{n}.d[1]", r(d, 8)) }
        }
        Op::FloatBits { to_float: true, size, d, n, .. } => format!("fmov {}, {}", v(d, size), r(n, size)),
        Op::FloatBits { size, d, n, .. } => format!("fmov {}, {}", r(d, size), v(n, size)),
        Op::Vector(i) => vector(&i),
        Op::ThreadPointer { d } => format!("mrs {}, tpidr_el0", r(d, 8)),
        Op::Hint(name) => name.into(),
        Op::System("svc", n) => format!("svc {}", hex(n.into())),
        Op::System(name, word) => format!("{name} {}", hex(word.into())),
        Op::Trap(name, n) => format!("{name} {}", hex(n.into())),
        Op::Unknown(word) => format!(".inst 0x{word:08x}"),
    }
}

fn suffix(size: u8) -> &'static str {
    match size {
        1 => "b",
        2 => "h",
        _ => "",
    }
}
