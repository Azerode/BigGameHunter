//! Reads one instruction word. The layout follows the "Top-level encodings"
//! chapter of the ARM architecture manual.

use super::*;

/// `count` bits of a word, from bit `low`.
fn bits(w: u32, low: u32, count: u32) -> u32 {
    (w >> low) & ((1u64 << count) - 1) as u32
}

fn bit(w: u32, n: u32) -> bool {
    w >> n & 1 == 1
}

fn signed(value: u32, count: u32) -> i64 {
    (i64::from(value) << (64 - count)) >> (64 - count)
}

fn reg(w: u32, low: u32) -> u8 {
    bits(w, low, 5) as u8
}

fn shift(kind: u32) -> Shift {
    [Shift::Lsl, Shift::Lsr, Shift::Asr, Shift::Ror][kind as usize & 3]
}

pub fn decode(w: u32, addr: u64) -> Op {
    let op = match bits(w, 25, 4) {
        0b1000 | 0b1001 => immediate(w, addr),
        0b1010 | 0b1011 => branch(w, addr),
        0b0100 | 0b0110 | 0b1100 | 0b1110 => memory(w, addr),
        0b0101 | 0b1101 => register(w),
        0b0111 | 0b1111 => float(w).or_else(|| vector(w).map(Op::Vector)),
        0 if w >> 16 == 0 => Some(Op::Trap("udf", w as u16)),
        _ => None,
    };
    op.unwrap_or(Op::Unknown(w))
}

/// The repeated bit patterns that logical instructions accept.
fn bit_mask(n: u32, rotate: u32, ones: u32, size: u8) -> Option<u64> {
    let length = 31u32.checked_sub((n << 6 | (!ones & 63)).leading_zeros())?;
    if length == 0 || (size == 4 && n == 1) {
        return None;
    }
    let width = 1u32 << length;
    let (s, r) = (ones & (width - 1), rotate & (width - 1));
    if s == width - 1 {
        return None;
    }
    let element = (1u64 << (s + 1)) - 1;
    let all = if width == 64 { u64::MAX } else { (1 << width) - 1 };
    let mut value = if r == 0 { element } else { (element >> r | element << (width - r)) & all };
    let mut filled = width;
    while filled < 64 {
        value |= value << filled;
        filled *= 2;
    }
    Some(if size == 4 { value & 0xffff_ffff } else { value })
}

fn immediate(w: u32, addr: u64) -> Option<Op> {
    let size = if bit(w, 31) { 8 } else { 4 };
    let (d, n) = (reg(w, 0), reg(w, 5));
    Some(match bits(w, 23, 3) {
        0 | 1 => {
            let by = signed(bits(w, 5, 19) << 2 | bits(w, 29, 2), 21);
            if bit(w, 31) {
                Op::Address { d, to: (addr & !0xfff).wrapping_add((by << 12) as u64), page: true }
            } else {
                Op::Address { d, to: addr.wrapping_add(by as u64), page: false }
            }
        }
        2 => {
            let value = u64::from(bits(w, 10, 12)) << if bit(w, 22) { 12 } else { 0 };
            Op::AddSub { sub: bit(w, 30), flags: bit(w, 29), size, d, n, b: Source::Imm(value) }
        }
        4 => {
            let value = bit_mask(bits(w, 22, 1), bits(w, 16, 6), bits(w, 10, 6), size)?;
            let (op, flags) = logic(bits(w, 29, 2));
            Op::Logic { op, not: false, flags, size, d, n, b: Source::Imm(value) }
        }
        5 => {
            let value = bits(w, 5, 16) as u16;
            let by = bits(w, 21, 2) as u8 * 16;
            if size == 4 && by > 16 {
                return None;
            }
            let all = if size == 4 { 0xffff_ffff } else { u64::MAX };
            match bits(w, 29, 2) {
                0 => Op::Move { size, d, value: !(u64::from(value) << by) & all },
                2 => Op::Move { size, d, value: u64::from(value) << by },
                3 => Op::MoveKeep { size, d, value, by },
                _ => return None,
            }
        }
        6 => {
            let field = [Field::Signed, Field::Insert, Field::Unsigned].get(bits(w, 29, 2) as usize).copied()?;
            let (rotate, top) = (bits(w, 16, 6) as u8, bits(w, 10, 6) as u8);
            if bit(w, 22) != bit(w, 31) || size == 4 && (rotate > 31 || top > 31) {
                return None;
            }
            Op::Bits { field, size, d, n, rotate, top }
        }
        7 if bits(w, 29, 2) == 0 && !bit(w, 21) && bit(w, 22) == bit(w, 31) => {
            let by = bits(w, 10, 6) as u8;
            if size == 4 && by > 31 {
                return None;
            }
            Op::Extract { size, d, n, m: reg(w, 16), by }
        }
        _ => return None,
    })
}

fn logic(opc: u32) -> (Logic, bool) {
    match opc {
        0 => (Logic::And, false),
        1 => (Logic::Or, false),
        2 => (Logic::Xor, false),
        _ => (Logic::And, true),
    }
}

fn branch(w: u32, addr: u64) -> Option<Op> {
    let to = |low: u32, count: u32| addr.wrapping_add((signed(bits(w, low, count), count) * 4) as u64);
    let size = if bit(w, 31) { 8 } else { 4 };
    Some(match bits(w, 26, 5) {
        0b00101 if bit(w, 31) => Op::Call(to(0, 26)),
        0b00101 => Op::Jump(to(0, 26)),
        0b01101 if !bit(w, 25) => Op::JumpZero { size, t: reg(w, 0), zero: !bit(w, 24), to: to(5, 19) },
        0b01101 => {
            let bit_number = (bits(w, 31, 1) << 5 | bits(w, 19, 5)) as u8;
            Op::JumpBit { t: reg(w, 0), bit: bit_number, set: bit(w, 24), to: to(5, 14) }
        }
        0b10101 if bits(w, 24, 8) == 0b0101_0100 => Op::JumpIf { cond: bits(w, 0, 4) as u8, to: to(5, 19) },
        0b10101 if bits(w, 24, 8) == 0b1101_0100 => {
            let name = match (bits(w, 21, 3), bits(w, 0, 5)) {
                (0, 1) => return Some(Op::System("svc", bits(w, 5, 16))),
                (1, 0) => "brk",
                (2, 0) => "hlt",
                _ => return None,
            };
            Op::Trap(name, bits(w, 5, 16) as u16)
        }
        0b10101 if bits(w, 22, 10) == 0b11_0101_0100 => system(w)?,
        0b10101 if bits(w, 25, 7) == 0b110_1011 => {
            let n = reg(w, 5);
            // The forms with pointer authentication act like the plain ones.
            let plain = bits(w, 10, 6) == 0 && bits(w, 0, 5) == 0;
            let checked = bits(w, 11, 5) == 1;
            if bits(w, 16, 5) != 31 || !(plain || checked) {
                return None;
            }
            match bits(w, 21, 4) {
                0 => Op::JumpRegister(n),
                1 => Op::CallRegister(n),
                2 if checked => Op::Return(LINK),
                2 => Op::Return(n),
                8 if checked => Op::JumpRegister(n),
                9 if checked => Op::CallRegister(n),
                _ => return None,
            }
        }
        _ => return None,
    })
}

fn system(w: u32) -> Option<Op> {
    // mrs xN, tpidr_el0
    if w & !31 == 0xd53b_d040 {
        return Some(Op::ThreadPointer { d: reg(w, 0) });
    }
    Some(match bits(w, 12, 10) {
        0b00_0011_0010 if bits(w, 0, 5) == 31 => Op::Hint(match bits(w, 5, 7) {
            0 => "nop",
            1 => "yield",
            2 => "wfe",
            3 => "wfi",
            4 => "sev",
            5 => "sevl",
            7 => "xpaclri",
            8 => "pacia1716",
            10 => "pacib1716",
            12 => "autia1716",
            14 => "autib1716",
            20 => "csdb",
            24 => "paciaz",
            25 => "paciasp",
            26 => "pacibz",
            27 => "pacibsp",
            28 => "autiaz",
            29 => "autiasp",
            30 => "autibz",
            31 => "autibsp",
            32 | 34 | 36 | 38 => "bti",
            _ => "hint",
        }),
        0b00_0011_0011 if bits(w, 0, 5) == 31 => Op::Hint(match bits(w, 5, 3) {
            2 => "clrex",
            4 => "dsb",
            5 => "dmb",
            6 => "isb",
            7 => "sb",
            _ => return None,
        }),
        _ if bits(w, 20, 2) == 3 || bits(w, 20, 2) == 2 => Op::System(if bit(w, 21) { "mrs" } else { "msr" }, w),
        _ => {
            let read = bit(w, 21);
            let class = bits(w, 19, 2);
            let name = match (read, class) {
                (true, 2 | 3) => "mrs",
                (false, 2 | 3) => "msr",
                (_, 1) => "sys",
                _ => "msr",
            };
            Op::System(name, w)
        }
    })
}

fn memory(w: u32, addr: u64) -> Option<Op> {
    let (t, n, second) = (reg(w, 0), reg(w, 5), reg(w, 10));
    let vector = bit(w, 26);
    let size = 1u8 << bits(w, 30, 2);
    let plain = Access {
        load: true,
        vector,
        size,
        signed: None,
        t,
        second: None,
        address: Address::Offset { n, by: 0 },
        order: Order::None,
    };
    match bits(w, 27, 3) {
        // Exclusive and ordered accesses, and vector structures.
        0b001 if vector => structures(w).map(Op::Vector),
        0b001 if !bit(w, 24) => {
            let (load, pair, s) = (bit(w, 22), bit(w, 21), reg(w, 16));
            let order = if bit(w, 15) { Order::Ordered } else { Order::None };
            Some(match (bit(w, 23), pair) {
                (false, true) if size < 4 => return None,
                (false, _) => {
                    let second = pair.then_some(second);
                    if load {
                        Op::LoadExclusive { size, t, second, n, order }
                    } else {
                        Op::StoreExclusive { size, s, t, second, n, order }
                    }
                }
                (true, false) => Op::Access(Access { load, order: Order::Ordered, ..plain }),
                (true, true) if second == 31 => {
                    Op::Atomic { op: Atomic::Compare, size, s, t, n, acquire: load, release: bit(w, 15) }
                }
                _ => return None,
            })
        }
        0b011 if !bit(w, 24) => {
            let address = Address::Fixed(addr.wrapping_add((signed(bits(w, 5, 19), 19) * 4) as u64));
            let (size, signed) = match (vector, bits(w, 30, 2)) {
                (_, 0) => (4, None),
                (_, 1) => (8, None),
                (false, 2) => (4, Some(8)),
                (true, 2) => (16, None),
                (false, _) => return Some(Op::Hint("prfm")),
                _ => return None,
            };
            Some(Op::Access(Access { size, signed, address, ..plain }))
        }
        0b101 => {
            let load = bit(w, 22);
            let (size, signed_to) = match (vector, bits(w, 30, 2)) {
                (false, 0) | (true, 0) => (4, None),
                (false, 1) if load && bits(w, 23, 2) != 0 => (4, Some(8)),
                (true, 1) | (false, 2) => (8, None),
                (true, 2) => (16, None),
                _ => return None,
            };
            let by = signed(bits(w, 15, 7), 7) * i64::from(size);
            let address = match bits(w, 23, 2) {
                1 => Address::After { n, by },
                3 => Address::Before { n, by },
                _ => Address::Offset { n, by },
            };
            Some(Op::Access(Access { load, size, signed: signed_to, second: Some(second), address, ..plain }))
        }
        0b111 => {
            let opc = bits(w, 22, 2);
            let size = if vector && opc >= 2 { 16 } else { size };
            if vector && size == 16 && bits(w, 30, 2) != 0 {
                return None;
            }
            let atomic = !bit(w, 24) && bit(w, 21) && bits(w, 10, 2) == 0;
            if atomic {
                if vector {
                    return None;
                }
                if bits(w, 12, 4) == 0b1100 && reg(w, 16) == 31 {
                    return Some(Op::Access(Access { order: Order::Ordered, ..plain }));
                }
                use Atomic::*;
                let op = match bits(w, 12, 4) {
                    k @ 0..=7 => [Add, Clear, Xor, Set, SMax, SMin, UMax, UMin][k as usize],
                    8 => Swap,
                    _ => return None,
                };
                return Some(Op::Atomic { op, size, s: reg(w, 16), t, n, acquire: bit(w, 23), release: bit(w, 22) });
            }
            let (load, signed_to) = match (vector, opc) {
                (true, _) => (opc & 1 == 1, None),
                (_, 0) => (false, None),
                (_, 1) => (true, None),
                (_, 2) if size == 8 => return Some(Op::Hint("prfm")),
                (_, 2) => (true, Some(8)),
                _ if size <= 2 => (true, Some(4)),
                _ => return None,
            };
            let mut order = Order::None;
            let address = if bit(w, 24) {
                Address::Offset { n, by: i64::from(bits(w, 10, 12)) * i64::from(size) }
            } else if bit(w, 21) {
                if bits(w, 10, 2) != 2 {
                    return None;
                }
                let (signed, from) = match bits(w, 13, 3) {
                    2 => (false, 4),
                    3 => (false, 8),
                    6 => (true, 4),
                    7 => (true, 8),
                    _ => return None,
                };
                let shift = if bit(w, 12) { size.trailing_zeros() as u8 } else { 0 };
                Address::Indexed { n, m: reg(w, 16), signed, size: from, shift }
            } else {
                let by = signed(bits(w, 12, 9), 9);
                match bits(w, 10, 2) {
                    0 => {
                        order = Order::Unscaled;
                        Address::Offset { n, by }
                    }
                    1 => Address::After { n, by },
                    3 => Address::Before { n, by },
                    _ => return None,
                }
            };
            Some(Op::Access(Access { load, size, signed: signed_to, address, order, ..plain }))
        }
        _ => None,
    }
}

fn structures(w: u32) -> Option<Vector> {
    let lane = 1 << bits(w, 10, 2);
    let after = bit(w, 23);
    let plain = Vector { name: "ld1", shape: Shape::Load, full: bit(w, 30), lane, d: reg(w, 0), n: reg(w, 5), m: 1, imm: 0 };
    if bit(w, 31) || (after && bits(w, 16, 5) != 31) {
        return None;
    }
    if bits(w, 24, 5) == 0b01100 && !bit(w, 21) {
        let (m, load, store) = match bits(w, 12, 4) {
            0b0111 => (1, "ld1", "st1"),
            0b1010 => (2, "ld1", "st1"),
            0b0110 => (3, "ld1", "st1"),
            0b0010 => (4, "ld1", "st1"),
            _ if lane == 8 && !plain.full => return None,
            0b1000 => (2, "ld2", "st2"),
            0b0100 => (3, "ld3", "st3"),
            0b0000 => (4, "ld4", "st4"),
            _ => return None,
        };
        let (name, shape) = match (bit(w, 22), after) {
            (true, false) => (load, Shape::Load),
            (true, true) => (load, Shape::LoadAfter),
            (false, false) => (store, Shape::Store),
            (false, true) => (store, Shape::StoreAfter),
        };
        return Some(Vector { name, shape, m, ..plain });
    }
    if bits(w, 24, 5) != 0b01101 {
        return None;
    }
    // One element for each register.
    let (load, kind, size) = (bit(w, 22), bits(w, 14, 2), bits(w, 10, 2));
    let m = (bits(w, 13, 1) * 2 + bits(w, 21, 1) + 1) as u8;
    let count = usize::from(m - 1);
    if kind == 3 {
        let name = ["ld1r", "ld2r", "ld3r", "ld4r"][count];
        let shape = if after { Shape::LoadAllAfter } else { Shape::LoadAll };
        return (load && !bit(w, 12)).then_some(Vector { name, shape, m, ..plain });
    }
    let place = bits(w, 30, 1) << 3 | bits(w, 12, 1) << 2 | size;
    let (lane, index) = match (kind, size) {
        (0, _) => (1, place),
        (1, 0 | 2) => (2, place >> 1),
        (2, 0) => (4, place >> 2),
        (2, 1) if !bit(w, 12) => (8, place >> 3),
        _ => return None,
    };
    let (name, shape) = match (load, after) {
        (true, false) => (["ld1", "ld2", "ld3", "ld4"][count], Shape::LoadElement),
        (true, true) => (["ld1", "ld2", "ld3", "ld4"][count], Shape::LoadElementAfter),
        (false, false) => (["st1", "st2", "st3", "st4"][count], Shape::StoreElement),
        (false, true) => (["st1", "st2", "st3", "st4"][count], Shape::StoreElementAfter),
    };
    Some(Vector { name, shape, lane, m, imm: index.into(), ..plain })
}

fn register(w: u32) -> Option<Op> {
    let size = if bit(w, 31) { 8 } else { 4 };
    let (d, n, m) = (reg(w, 0), reg(w, 5), reg(w, 16));
    if !bit(w, 28) {
        let by = bits(w, 10, 6) as u8;
        let shifted = Source::Shifted { m, shift: shift(bits(w, 22, 2)), by };
        if !bit(w, 24) {
            if size == 4 && by > 31 {
                return None;
            }
            let (op, flags) = logic(bits(w, 29, 2));
            return Some(Op::Logic { op, not: bit(w, 21), flags, size, d, n, b: shifted });
        }
        let b = if bit(w, 21) {
            let kind = bits(w, 13, 3);
            let by = bits(w, 10, 3) as u8;
            if by > 4 || bits(w, 22, 2) != 0 {
                return None;
            }
            Source::Extended { m, signed: kind >= 4, size: 1 << (kind & 3), by }
        } else if bits(w, 22, 2) == 3 || size == 4 && by > 31 {
            return None;
        } else {
            shifted
        };
        return Some(Op::AddSub { sub: bit(w, 30), flags: bit(w, 29), size, d, n, b });
    }
    if bit(w, 24) {
        let a = reg(w, 10);
        let sub = bit(w, 15);
        return Some(match bits(w, 21, 3) {
            0 if bits(w, 29, 2) == 0 => Op::MulAdd { sub, size, d, n, m, a },
            1 | 5 if size == 8 => Op::MulAddLong { sub, signed: !bit(w, 23), d, n, m, a },
            2 | 6 if size == 8 && !sub => Op::MulHigh { signed: !bit(w, 23), d, n, m },
            _ => return None,
        });
    }
    let cond = bits(w, 12, 4) as u8;
    Some(match bits(w, 21, 3) {
        0 if bits(w, 10, 6) == 0 => Op::AddCarry { sub: bit(w, 30), flags: bit(w, 29), size, d, n, m },
        2 if bit(w, 29) && !bit(w, 10) && !bit(w, 4) => {
            let b = if bit(w, 11) { Source::Imm(u64::from(m)) } else { Source::Shifted { m, shift: Shift::Lsl, by: 0 } };
            Op::CompareIf { add: !bit(w, 30), size, n, b, otherwise: bits(w, 0, 4) as u8, cond }
        }
        4 if !bit(w, 29) && !bit(w, 11) => {
            let op = match (bit(w, 30), bit(w, 10)) {
                (false, false) => Select::Plain,
                (false, true) => Select::Increment,
                (true, false) => Select::Invert,
                (true, true) => Select::Negate,
            };
            Op::Select { op, size, d, n, m, cond }
        }
        6 if bit(w, 30) && !bit(w, 29) && m == 0 => {
            let op = match bits(w, 10, 6) {
                0 => Unary::ReverseBits,
                1 => Unary::ReverseBytes(2),
                2 => Unary::ReverseBytes(4),
                3 if size == 8 => Unary::ReverseBytes(8),
                4 => Unary::LeadingZeros,
                5 => Unary::LeadingSigns,
                _ => return None,
            };
            Op::Unary { op, size, d, n }
        }
        6 if !bit(w, 30) && !bit(w, 29) => {
            let op = match bits(w, 10, 6) {
                2 => Binary::UDiv,
                3 => Binary::SDiv,
                k @ 8..=11 => Binary::Shift(shift(k)),
                _ => return None,
            };
            Op::Binary { op, size, d, n, m }
        }
        _ => return None,
    })
}

/// The pattern of the `double` that an 8-bit constant stands for.
fn float_constant(imm: u32) -> u64 {
    let sign = u64::from(imm >> 7 & 1) << 63;
    let exponent = if imm >> 6 & 1 == 1 { 0x3fc } else { 0x400 } | u64::from(imm >> 4 & 3);
    sign | exponent << 52 | u64::from(imm & 15) << 48
}

fn float(w: u32) -> Option<Op> {
    if bits(w, 25, 4) != 15 || bits(w, 29, 2) != 0 {
        return None;
    }
    let size = match bits(w, 22, 2) {
        0 => 4,
        1 => 8,
        3 => 2,
        _ => 16,
    };
    let (d, n, m) = (reg(w, 0), reg(w, 5), reg(w, 16));
    let int = if bit(w, 31) { 8 } else { 4 };
    if bit(w, 24) {
        if bit(w, 31) || size == 16 {
            return None;
        }
        let (o1, o0) = (bit(w, 21), bit(w, 15));
        return Some(Op::FloatMulAdd { size, d, n, m, a: reg(w, 10), negate_product: o1 != o0, negate_a: o1 });
    }
    let rounding = [Rounding::Nearest, Rounding::Up, Rounding::Down, Rounding::Zero][bits(w, 19, 2) as usize];
    let opcode = bits(w, 16, 3);
    if !bit(w, 21) {
        let fraction = 64 - bits(w, 10, 6) as u8;
        if size == 16 || int == 4 && fraction > 32 {
            return None;
        }
        return match (bits(w, 19, 2), opcode) {
            (3, 0 | 1) => {
                Some(Op::ToInt { signed: opcode == 0, round: Rounding::Zero, int, float: size, d, n, fraction })
            }
            (0, 2 | 3) => Some(Op::ToFloat { signed: opcode == 2, int, float: size, d, n, fraction }),
            _ => None,
        };
    }
    if bits(w, 10, 6) == 0 {
        let mode = bits(w, 19, 2);
        return Some(match (mode, opcode) {
            (_, 0 | 1) if size != 16 => {
                Op::ToInt { signed: opcode == 0, round: rounding, int, float: size, d, n, fraction: 0 }
            }
            (0, 4 | 5) if size != 16 => {
                Op::ToInt { signed: opcode == 4, round: Rounding::Away, int, float: size, d, n, fraction: 0 }
            }
            (0, 2 | 3) if size != 16 => Op::ToFloat { signed: opcode == 2, int, float: size, d, n, fraction: 0 },
            (0, 6 | 7) if size == int || size == 2 => {
                Op::FloatBits { to_float: opcode == 7, size, d, n, upper: false }
            }
            (1, 6 | 7) if size == 16 && int == 8 => {
                Op::FloatBits { to_float: opcode == 7, size: 8, d, n, upper: true }
            }
            _ => return None,
        });
    }
    if bit(w, 31) || size == 16 {
        return None;
    }
    let cond = bits(w, 12, 4) as u8;
    if bits(w, 10, 5) == 0b10000 {
        let op = match bits(w, 15, 6) {
            0 => FloatUnary::Move,
            1 => FloatUnary::Abs,
            2 => FloatUnary::Neg,
            3 => FloatUnary::Sqrt,
            4 => FloatUnary::Convert(4),
            5 => FloatUnary::Convert(8),
            7 => FloatUnary::Convert(2),
            8 => FloatUnary::Round(Rounding::Nearest),
            9 => FloatUnary::Round(Rounding::Up),
            10 => FloatUnary::Round(Rounding::Down),
            11 => FloatUnary::Round(Rounding::Zero),
            12 => FloatUnary::Round(Rounding::Away),
            14 => FloatUnary::Round(Rounding::Exact),
            15 => FloatUnary::Round(Rounding::Current),
            _ => return None,
        };
        return Some(Op::FloatUnary { op, size, d, n });
    }
    if bits(w, 10, 4) == 0b1000 && bits(w, 14, 2) == 0 {
        let (m, signals) = match bits(w, 0, 5) {
            0 => (Some(m), false),
            8 => (None, false),
            16 => (Some(m), true),
            24 => (None, true),
            _ => return None,
        };
        return Some(Op::FloatCompare { size, n, m, signals });
    }
    if bits(w, 10, 3) == 0b100 && n == 0 {
        return Some(Op::FloatImm { size, d, bits: float_constant(bits(w, 13, 8)) });
    }
    Some(match bits(w, 10, 2) {
        1 => Op::FloatCompareIf { size, n, m, otherwise: bits(w, 0, 4) as u8, cond, signals: bit(w, 4) },
        2 => {
            use FloatBinary::*;
            let op = [Mul, Div, Add, Sub, Max, Min, MaxNumber, MinNumber, NegMul].get(usize::from(cond)).copied()?;
            Op::FloatBinary { op, size, d, n, m }
        }
        3 => Op::FloatSelect { size, d, n, m, cond },
        _ => return None,
    })
}

/// Constant of `movi` and its relatives, repeated over 64 bits.
fn vector_constant(w: u32) -> Option<(&'static str, u8, u64)> {
    let byte = u64::from(bits(w, 16, 3) << 5 | bits(w, 5, 5));
    let (cmode, op) = (bits(w, 12, 4), bit(w, 29));
    let word = |v: u64| v << 32 | v;
    let half = |v: u64| word(v << 16 | v);
    let name = if op { "mvni" } else { "movi" };
    Some(match cmode {
        0 | 2 | 4 | 6 => (name, 4, word(byte << (cmode * 4))),
        8 | 10 => (name, 2, half(byte << ((cmode - 8) * 4))),
        1 | 3 | 5 | 7 => (if op { "bic" } else { "orr" }, 4, word(byte << ((cmode - 1) * 4))),
        9 | 11 => (if op { "bic" } else { "orr" }, 2, half(byte << ((cmode - 9) * 4))),
        12 => (name, 4, word(byte << 8 | 0xff)),
        13 => (name, 4, word(byte << 16 | 0xffff)),
        14 if op => ("movi", 8, (0..8).filter(|i| byte >> i & 1 == 1).map(|i| 0xff << (i * 8)).sum()),
        14 => ("movi", 1, half(byte << 8 | byte)),
        15 => {
            let v = f64::from_bits(float_constant(byte as u32));
            if op { ("fmov", 8, v.to_bits()) } else { ("fmov", 4, word(u64::from((v as f32).to_bits()))) }
        }
        _ => return None,
    })
}

fn vector(w: u32) -> Option<Vector> {
    let scalar = bits(w, 28, 1) == 1;
    if bit(w, 31) || (scalar && !bit(w, 30)) {
        return None;
    }
    let (d, n, m) = (reg(w, 0), reg(w, 5), reg(w, 16));
    let (full, u, size) = (bit(w, 30), bit(w, 29), bits(w, 22, 2));
    let lane = 1u8 << size;
    let made = |name, shape| Some(Vector { name, shape, full, lane, d, n, m, imm: 0 });
    let pick = |vector, one| if scalar { one } else { vector };
    // Floating point instructions keep the element size in one bit.
    let float_lane = if bit(w, 22) { 8 } else { 4 };
    let float = |name, shape| made(name, shape).map(|v| Vector { lane: float_lane, ..v });
    if !bit(w, 24) {
        if bit(w, 21) && bit(w, 10) {
            let shape = pick(Shape::Three, Shape::ScalarThree);
            let opcode = bits(w, 11, 5);
            let name = match (opcode, u) {
                (0, false) => "shadd",
                (0, true) => "uhadd",
                (1, false) => "sqadd",
                (1, true) => "uqadd",
                (2, false) => "srhadd",
                (2, true) => "urhadd",
                (3, _) => {
                    let name = match (u, size) {
                        (false, 0) => "and",
                        (false, 1) => "bic",
                        (false, 2) => "orr",
                        (false, _) => "orn",
                        (true, 0) => "eor",
                        (true, 1) => "bsl",
                        (true, 2) => "bit",
                        _ => "bif",
                    };
                    return made(name, Shape::Three).map(|v| Vector { lane: 1, ..v }).filter(|_| !scalar);
                }
                (5, false) => "sqsub",
                (5, true) => "uqsub",
                (6, false) => "cmgt",
                (6, true) => "cmhi",
                (7, false) => "cmge",
                (7, true) => "cmhs",
                (8, false) => "sshl",
                (8, true) => "ushl",
                (12, false) => "smax",
                (12, true) => "umax",
                (13, false) => "smin",
                (13, true) => "umin",
                (14, false) => "sabd",
                (14, true) => "uabd",
                (15, false) => "saba",
                (15, true) => "uaba",
                (16, false) => "add",
                (16, true) => "sub",
                (17, false) => "cmtst",
                (17, true) => "cmeq",
                (18, false) => "mla",
                (18, true) => "mls",
                (19, false) => "mul",
                (20, false) => "smaxp",
                (20, true) => "umaxp",
                (21, false) => "sminp",
                (21, true) => "uminp",
                (23, false) => "addp",
                (24..=31, _) => {
                    let name = match (opcode, u, bit(w, 23)) {
                        (24, false, false) => "fmaxnm",
                        (24, false, true) => "fminnm",
                        (25, false, false) => "fmla",
                        (25, false, true) => "fmls",
                        (26, false, false) => "fadd",
                        (26, false, true) => "fsub",
                        (26, true, false) => "faddp",
                        (26, true, true) => "fabd",
                        (27, true, false) => "fmul",
                        (28, false, false) => "fcmeq",
                        (28, true, false) => "fcmge",
                        (28, true, true) => "fcmgt",
                        (30, false, false) => "fmax",
                        (30, false, true) => "fmin",
                        (31, true, false) => "fdiv",
                        _ => return None,
                    };
                    return float(name, shape);
                }
                _ => return None,
            };
            return made(name, shape);
        }
        if bits(w, 10, 2) == 2 && bits(w, 17, 5) == 0b10000 {
            let two = pick(Shape::Two, Shape::ScalarTwo);
            let zero = pick(Shape::Zero, Shape::ScalarZero);
            return match (bits(w, 12, 5), u) {
                (0, false) => made("rev64", two),
                (0, true) => made("rev32", two),
                (1, false) => made("rev16", two),
                (2, _) => made(if u { "uaddlp" } else { "saddlp" }, Shape::Longer).map(|v| Vector { lane: lane * 2, ..v }),
                (4, _) => made(if u { "clz" } else { "cls" }, two),
                (5, false) => made("cnt", two),
                (5, true) if size == 0 => made("mvn", two),
                (5, true) if size == 1 => made("rbit", two).map(|v| Vector { lane: 1, ..v }),
                (8, false) => made("cmgt", zero),
                (8, true) => made("cmge", zero),
                (9, false) => made("cmeq", zero),
                (9, true) => made("cmle", zero),
                (10, false) => made("cmlt", zero),
                (11, false) => made("abs", two),
                (11, true) => made("neg", two),
                (18, false) if !scalar => made("xtn", Shape::Shorter),
                (12, false) if size >= 2 => float("fcmgt", zero),
                (12, true) if size >= 2 => float("fcmge", zero),
                (13, false) if size >= 2 => float("fcmeq", zero),
                (13, true) if size >= 2 => float("fcmle", zero),
                (14, false) if size >= 2 => float("fcmlt", zero),
                (15, false) if size >= 2 => float("fabs", two),
                (15, true) if size >= 2 => float("fneg", two),
                (22, false) if size < 2 && !scalar => {
                    made("fcvtn", Shape::Shorter).map(|v| Vector { lane: float_lane / 2, ..v }).filter(|v| v.lane == 4)
                }
                (23, false) if size < 2 && !scalar => {
                    made("fcvtl", Shape::Longer).map(|v| Vector { lane: float_lane, ..v }).filter(|v| v.lane == 8)
                }
                (27, _) if size >= 2 => float(if u { "fcvtzu" } else { "fcvtzs" }, two),
                (29, _) if size < 2 => float(if u { "ucvtf" } else { "scvtf" }, two),
                (31, true) if size >= 2 => float("fsqrt", two),
                _ => None,
            };
        }
        if bits(w, 10, 2) == 2 && bits(w, 17, 5) == 0b11000 {
            if scalar {
                return match (bits(w, 12, 5), u) {
                    (27, false) if size == 3 => made("addp", Shape::Pair),
                    (13, true) if size < 2 => float("faddp", Shape::Pair),
                    _ => None,
                };
            }
            let name = match (bits(w, 12, 5), u) {
                (27, false) => "addv",
                (10, false) => "smaxv",
                (10, true) => "umaxv",
                (26, false) => "sminv",
                (26, true) => "uminv",
                (3, false) => "saddlv",
                (3, true) => "uaddlv",
                _ => return None,
            };
            return made(name, Shape::Across);
        }
        if bit(w, 21) && bits(w, 10, 2) == 0 && !scalar {
            let (name, shape) = match (bits(w, 12, 4), u) {
                (4, false) => return made("addhn", Shape::ShorterThree).filter(|_| size < 3),
                (4, true) => return made("raddhn", Shape::ShorterThree).filter(|_| size < 3),
                (6, false) => return made("subhn", Shape::ShorterThree).filter(|_| size < 3),
                (6, true) => return made("rsubhn", Shape::ShorterThree).filter(|_| size < 3),
                (0, false) => ("saddl", Shape::LongerThree),
                (0, true) => ("uaddl", Shape::LongerThree),
                (1, false) => ("saddw", Shape::WiderThree),
                (1, true) => ("uaddw", Shape::WiderThree),
                (2, false) => ("ssubl", Shape::LongerThree),
                (2, true) => ("usubl", Shape::LongerThree),
                (3, false) => ("ssubw", Shape::WiderThree),
                (3, true) => ("usubw", Shape::WiderThree),
                (8, false) => ("smlal", Shape::LongerThree),
                (8, true) => ("umlal", Shape::LongerThree),
                (10, false) => ("smlsl", Shape::LongerThree),
                (10, true) => ("umlsl", Shape::LongerThree),
                (12, false) => ("smull", Shape::LongerThree),
                (12, true) => ("umull", Shape::LongerThree),
                _ => return None,
            };
            return made(name, shape).filter(|_| size < 3).map(|v| Vector { lane: lane * 2, ..v });
        }
        if size == 0 && !bit(w, 21) && bit(w, 10) && !bit(w, 15) {
            let imm5 = bits(w, 16, 5);
            let log = imm5.trailing_zeros().min(4);
            if log > 3 {
                return None;
            }
            let (lane, index) = (1u8 << log, u64::from(imm5 >> (log + 1)));
            let imm4 = bits(w, 11, 4);
            let copy = |name, shape, imm, m| Some(Vector { name, shape, full, lane, d, n, m, imm });
            return match (imm4, u, scalar) {
                (0, false, true) => copy("mov", Shape::ScalarElement, index, 0),
                (0, false, _) => copy("dup", Shape::FromElement, index, 0),
                (1, false, false) => copy("dup", Shape::FromRegister, 0, 0),
                (3, false, false) => copy("mov", Shape::InsertRegister, index, 0),
                (5, false, false) => copy("smov", Shape::ExtractSigned, index, 0),
                (7, false, false) => copy("umov", Shape::Extract, index, 0),
                (_, true, false) => copy("mov", Shape::InsertElement, index, (imm4 >> log) as u8),
                _ => None,
            };
        }
        if !bit(w, 21) && bits(w, 10, 2) == 2 && !bit(w, 15) && !u && !scalar {
            let name = match bits(w, 12, 3) {
                1 => "uzp1",
                2 => "trn1",
                3 => "zip1",
                5 => "uzp2",
                6 => "trn2",
                7 => "zip2",
                _ => return None,
            };
            return made(name, Shape::Three);
        }
        if size == 0 && !bit(w, 21) && !bit(w, 15) && !scalar {
            if u && !bit(w, 10) {
                return made("ext", Shape::Position).map(|v| Vector { imm: u64::from(bits(w, 11, 4)), ..v });
            }
            if !u && bits(w, 10, 2) == 0 && !bit(w, 12) {
                let count = u64::from(bits(w, 13, 2)) + 1;
                return made("tbl", Shape::Table).map(|v| Vector { imm: count, ..v });
            }
        }
        return None;
    }
    if bit(w, 10) && !bit(w, 23) {
        let immh = bits(w, 19, 4);
        if immh == 0 {
            if scalar || bit(w, 11) {
                return None;
            }
            let (name, lane, imm) = vector_constant(w)?;
            return Some(Vector { name, shape: Shape::Imm, full, lane, d, n: 0, m: 0, imm });
        }
        let log = 31 - immh.leading_zeros();
        let (lane, width) = (1u8 << log, 8u32 << log);
        let both = bits(w, 16, 7);
        let (right, left) = (u64::from(2 * width - both), u64::from(both - width));
        let same = pick(Shape::Shift, Shape::ScalarShift);
        let (name, shape, lane, imm) = match (bits(w, 11, 5), u) {
            (0, false) => ("sshr", same, lane, right),
            (0, true) => ("ushr", same, lane, right),
            (2, false) => ("ssra", same, lane, right),
            (2, true) => ("usra", same, lane, right),
            (4, true) => ("srshr", same, lane, right),
            (8, true) => ("sri", same, lane, right),
            (10, false) => ("shl", same, lane, left),
            (10, true) => ("sli", same, lane, left),
            (16, false) if !scalar => ("shrn", Shape::ShorterShift, lane, right),
            (20, _) if !scalar => (if u { "ushll" } else { "sshll" }, Shape::LongerShift, lane * 2, left),
            _ => return None,
        };
        if name == "srshr" || lane > 8 {
            return None;
        }
        return Some(Vector { name, shape, full, lane, d, n, m: 0, imm });
    }
    if !bit(w, 10) {
        let (h, l) = (bits(w, 11, 1), bits(w, 21, 1));
        let shape = pick(Shape::ByElement, Shape::ScalarByElement);
        let opcode = bits(w, 12, 4);
        if size >= 2 && matches!((opcode, u), (1 | 5 | 9, false)) {
            let imm = u64::from(if size == 3 { h } else { h << 1 | l });
            let name = ["fmla", "fmls", "fmul"][(opcode / 4) as usize];
            return float(name, shape).map(|v| Vector { imm, ..v });
        }
        let (m, imm) = match size {
            1 => (m & 15, h << 2 | l << 1 | bits(w, 20, 1)),
            2 => (m, h << 1 | l),
            _ => return None,
        };
        let name = match (opcode, u) {
            (8, false) => "mul",
            (0, true) => "mla",
            (4, true) => "mls",
            _ => return None,
        };
        return made(name, shape).filter(|_| !scalar).map(|v| Vector { m, imm: u64::from(imm), ..v });
    }
    None
}
