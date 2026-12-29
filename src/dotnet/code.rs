//! The intermediate code of .NET methods: instructions, local variables and
//! the ranges protected against exceptions.

use super::tables::number;
use crate::image::Image;

/// What follows the number of an instruction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Follows {
    Nothing,
    /// A signed number of 1, 4 or 8 bytes.
    Byte,
    Int,
    Long,
    Single,
    Double,
    /// A local variable or an argument, on 1 or 2 bytes.
    ShortVar,
    Var,
    ShortJump,
    Jump,
    Jumps,
    /// A row of a table.
    Token,
    Text,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Operand {
    None,
    Int(i64),
    Float(f64),
    Var(u16),
    Jump(u32),
    Jumps(Vec<u32>),
    Token(u32),
    Text(u32),
}

#[derive(Debug, Clone)]
pub struct Insn {
    /// Place from the start of the code.
    pub at: u32,
    pub size: u32,
    pub op: Op,
    pub operand: Operand,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Protection {
    /// A row of a table with the type of the exception.
    Catch(u32),
    /// Start and end of the code that decides.
    Filter(u32, u32),
    Finally,
    Fault,
}

#[derive(Debug, Clone)]
pub struct Clause {
    pub kind: Protection,
    /// Start and end of what is protected, and of what answers.
    pub body: (u32, u32),
    pub handler: (u32, u32),
}

#[derive(Debug, Clone, Default)]
pub struct Body {
    /// Address of the first instruction.
    pub addr: u64,
    pub code: Vec<Insn>,
    /// Row with the types of the local variables.
    pub locals: u32,
    pub clauses: Vec<Clause>,
    /// The code ends with bytes that are not instructions.
    pub damaged: bool,
    /// Calls that `dynamic` describes, by the place of their instruction.
    pub sites: std::collections::BTreeMap<u32, std::rc::Rc<super::dynamic::Site>>,
}

/// Name, number and operand of every instruction. The numbers from 0x100 have
/// the prefix 0xfe.
macro_rules! instructions {
    ($($op:ident $number:literal $name:literal $follows:ident,)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Op { $($op),* }

        impl Op {
            fn read(number: u16) -> Option<(Op, Follows)> {
                match number { $($number => Some((Op::$op, Follows::$follows)),)* _ => None }
            }

            pub fn name(self) -> &'static str {
                match self { $(Op::$op => $name),* }
            }
        }
    };
}

instructions! {
    Nop 0x00 "nop" Nothing, Break 0x01 "break" Nothing,
    Ldarg0 0x02 "ldarg.0" Nothing, Ldarg1 0x03 "ldarg.1" Nothing, Ldarg2 0x04 "ldarg.2" Nothing, Ldarg3 0x05 "ldarg.3" Nothing,
    Ldloc0 0x06 "ldloc.0" Nothing, Ldloc1 0x07 "ldloc.1" Nothing, Ldloc2 0x08 "ldloc.2" Nothing, Ldloc3 0x09 "ldloc.3" Nothing,
    Stloc0 0x0a "stloc.0" Nothing, Stloc1 0x0b "stloc.1" Nothing, Stloc2 0x0c "stloc.2" Nothing, Stloc3 0x0d "stloc.3" Nothing,
    LdargS 0x0e "ldarg.s" ShortVar, LdargaS 0x0f "ldarga.s" ShortVar, StargS 0x10 "starg.s" ShortVar,
    LdlocS 0x11 "ldloc.s" ShortVar, LdlocaS 0x12 "ldloca.s" ShortVar, StlocS 0x13 "stloc.s" ShortVar,
    Ldnull 0x14 "ldnull" Nothing, LdcM1 0x15 "ldc.i4.m1" Nothing,
    Ldc0 0x16 "ldc.i4.0" Nothing, Ldc1 0x17 "ldc.i4.1" Nothing, Ldc2 0x18 "ldc.i4.2" Nothing, Ldc3 0x19 "ldc.i4.3" Nothing,
    Ldc4 0x1a "ldc.i4.4" Nothing, Ldc5 0x1b "ldc.i4.5" Nothing, Ldc6 0x1c "ldc.i4.6" Nothing, Ldc7 0x1d "ldc.i4.7" Nothing,
    Ldc8 0x1e "ldc.i4.8" Nothing, LdcS 0x1f "ldc.i4.s" Byte, Ldc 0x20 "ldc.i4" Int, LdcI8 0x21 "ldc.i8" Long,
    LdcR4 0x22 "ldc.r4" Single, LdcR8 0x23 "ldc.r8" Double,
    Dup 0x25 "dup" Nothing, Pop 0x26 "pop" Nothing, Jmp 0x27 "jmp" Token, Call 0x28 "call" Token, Calli 0x29 "calli" Token, Ret 0x2a "ret" Nothing,
    BrS 0x2b "br.s" ShortJump, BrfalseS 0x2c "brfalse.s" ShortJump, BrtrueS 0x2d "brtrue.s" ShortJump, BeqS 0x2e "beq.s" ShortJump,
    BgeS 0x2f "bge.s" ShortJump, BgtS 0x30 "bgt.s" ShortJump, BleS 0x31 "ble.s" ShortJump, BltS 0x32 "blt.s" ShortJump,
    BneUnS 0x33 "bne.un.s" ShortJump, BgeUnS 0x34 "bge.un.s" ShortJump, BgtUnS 0x35 "bgt.un.s" ShortJump, BleUnS 0x36 "ble.un.s" ShortJump, BltUnS 0x37 "blt.un.s" ShortJump,
    Br 0x38 "br" Jump, Brfalse 0x39 "brfalse" Jump, Brtrue 0x3a "brtrue" Jump, Beq 0x3b "beq" Jump,
    Bge 0x3c "bge" Jump, Bgt 0x3d "bgt" Jump, Ble 0x3e "ble" Jump, Blt 0x3f "blt" Jump,
    BneUn 0x40 "bne.un" Jump, BgeUn 0x41 "bge.un" Jump, BgtUn 0x42 "bgt.un" Jump, BleUn 0x43 "ble.un" Jump, BltUn 0x44 "blt.un" Jump,
    Switch 0x45 "switch" Jumps,
    LdindI1 0x46 "ldind.i1" Nothing, LdindU1 0x47 "ldind.u1" Nothing, LdindI2 0x48 "ldind.i2" Nothing, LdindU2 0x49 "ldind.u2" Nothing,
    LdindI4 0x4a "ldind.i4" Nothing, LdindU4 0x4b "ldind.u4" Nothing, LdindI8 0x4c "ldind.i8" Nothing, LdindI 0x4d "ldind.i" Nothing,
    LdindR4 0x4e "ldind.r4" Nothing, LdindR8 0x4f "ldind.r8" Nothing, LdindRef 0x50 "ldind.ref" Nothing,
    StindRef 0x51 "stind.ref" Nothing, StindI1 0x52 "stind.i1" Nothing, StindI2 0x53 "stind.i2" Nothing, StindI4 0x54 "stind.i4" Nothing,
    StindI8 0x55 "stind.i8" Nothing, StindR4 0x56 "stind.r4" Nothing, StindR8 0x57 "stind.r8" Nothing,
    Add 0x58 "add" Nothing, Sub 0x59 "sub" Nothing, Mul 0x5a "mul" Nothing, Div 0x5b "div" Nothing, DivUn 0x5c "div.un" Nothing,
    Rem 0x5d "rem" Nothing, RemUn 0x5e "rem.un" Nothing, And 0x5f "and" Nothing, Or 0x60 "or" Nothing, Xor 0x61 "xor" Nothing,
    Shl 0x62 "shl" Nothing, Shr 0x63 "shr" Nothing, ShrUn 0x64 "shr.un" Nothing, Neg 0x65 "neg" Nothing, Not 0x66 "not" Nothing,
    ConvI1 0x67 "conv.i1" Nothing, ConvI2 0x68 "conv.i2" Nothing, ConvI4 0x69 "conv.i4" Nothing, ConvI8 0x6a "conv.i8" Nothing,
    ConvR4 0x6b "conv.r4" Nothing, ConvR8 0x6c "conv.r8" Nothing, ConvU4 0x6d "conv.u4" Nothing, ConvU8 0x6e "conv.u8" Nothing,
    Callvirt 0x6f "callvirt" Token, Cpobj 0x70 "cpobj" Token, Ldobj 0x71 "ldobj" Token, Ldstr 0x72 "ldstr" Text, Newobj 0x73 "newobj" Token,
    Castclass 0x74 "castclass" Token, Isinst 0x75 "isinst" Token, ConvRUn 0x76 "conv.r.un" Nothing, Unbox 0x79 "unbox" Token, Throw 0x7a "throw" Nothing,
    Ldfld 0x7b "ldfld" Token, Ldflda 0x7c "ldflda" Token, Stfld 0x7d "stfld" Token, Ldsfld 0x7e "ldsfld" Token, Ldsflda 0x7f "ldsflda" Token,
    Stsfld 0x80 "stsfld" Token, Stobj 0x81 "stobj" Token,
    ConvOvfI1Un 0x82 "conv.ovf.i1.un" Nothing, ConvOvfI2Un 0x83 "conv.ovf.i2.un" Nothing, ConvOvfI4Un 0x84 "conv.ovf.i4.un" Nothing, ConvOvfI8Un 0x85 "conv.ovf.i8.un" Nothing,
    ConvOvfU1Un 0x86 "conv.ovf.u1.un" Nothing, ConvOvfU2Un 0x87 "conv.ovf.u2.un" Nothing, ConvOvfU4Un 0x88 "conv.ovf.u4.un" Nothing, ConvOvfU8Un 0x89 "conv.ovf.u8.un" Nothing,
    ConvOvfIUn 0x8a "conv.ovf.i.un" Nothing, ConvOvfUUn 0x8b "conv.ovf.u.un" Nothing,
    Box 0x8c "box" Token, Newarr 0x8d "newarr" Token, Ldlen 0x8e "ldlen" Nothing, Ldelema 0x8f "ldelema" Token,
    LdelemI1 0x90 "ldelem.i1" Nothing, LdelemU1 0x91 "ldelem.u1" Nothing, LdelemI2 0x92 "ldelem.i2" Nothing, LdelemU2 0x93 "ldelem.u2" Nothing,
    LdelemI4 0x94 "ldelem.i4" Nothing, LdelemU4 0x95 "ldelem.u4" Nothing, LdelemI8 0x96 "ldelem.i8" Nothing, LdelemI 0x97 "ldelem.i" Nothing,
    LdelemR4 0x98 "ldelem.r4" Nothing, LdelemR8 0x99 "ldelem.r8" Nothing, LdelemRef 0x9a "ldelem.ref" Nothing,
    StelemI 0x9b "stelem.i" Nothing, StelemI1 0x9c "stelem.i1" Nothing, StelemI2 0x9d "stelem.i2" Nothing, StelemI4 0x9e "stelem.i4" Nothing,
    StelemI8 0x9f "stelem.i8" Nothing, StelemR4 0xa0 "stelem.r4" Nothing, StelemR8 0xa1 "stelem.r8" Nothing, StelemRef 0xa2 "stelem.ref" Nothing,
    Ldelem 0xa3 "ldelem" Token, Stelem 0xa4 "stelem" Token, UnboxAny 0xa5 "unbox.any" Token,
    ConvOvfI1 0xb3 "conv.ovf.i1" Nothing, ConvOvfU1 0xb4 "conv.ovf.u1" Nothing, ConvOvfI2 0xb5 "conv.ovf.i2" Nothing, ConvOvfU2 0xb6 "conv.ovf.u2" Nothing,
    ConvOvfI4 0xb7 "conv.ovf.i4" Nothing, ConvOvfU4 0xb8 "conv.ovf.u4" Nothing, ConvOvfI8 0xb9 "conv.ovf.i8" Nothing, ConvOvfU8 0xba "conv.ovf.u8" Nothing,
    Refanyval 0xc2 "refanyval" Token, Ckfinite 0xc3 "ckfinite" Nothing, Mkrefany 0xc6 "mkrefany" Token, Ldtoken 0xd0 "ldtoken" Token,
    ConvU2 0xd1 "conv.u2" Nothing, ConvU1 0xd2 "conv.u1" Nothing, ConvI 0xd3 "conv.i" Nothing, ConvOvfI 0xd4 "conv.ovf.i" Nothing, ConvOvfU 0xd5 "conv.ovf.u" Nothing,
    AddOvf 0xd6 "add.ovf" Nothing, AddOvfUn 0xd7 "add.ovf.un" Nothing, MulOvf 0xd8 "mul.ovf" Nothing, MulOvfUn 0xd9 "mul.ovf.un" Nothing,
    SubOvf 0xda "sub.ovf" Nothing, SubOvfUn 0xdb "sub.ovf.un" Nothing, Endfinally 0xdc "endfinally" Nothing, Leave 0xdd "leave" Jump, LeaveS 0xde "leave.s" ShortJump,
    StindI 0xdf "stind.i" Nothing, ConvU 0xe0 "conv.u" Nothing,
    Arglist 0x100 "arglist" Nothing, Ceq 0x101 "ceq" Nothing, Cgt 0x102 "cgt" Nothing, CgtUn 0x103 "cgt.un" Nothing, Clt 0x104 "clt" Nothing, CltUn 0x105 "clt.un" Nothing,
    Ldftn 0x106 "ldftn" Token, Ldvirtftn 0x107 "ldvirtftn" Token, Ldarg 0x109 "ldarg" Var, Ldarga 0x10a "ldarga" Var, Starg 0x10b "starg" Var,
    Ldloc 0x10c "ldloc" Var, Ldloca 0x10d "ldloca" Var, Stloc 0x10e "stloc" Var, Localloc 0x10f "localloc" Nothing, Endfilter 0x111 "endfilter" Nothing,
    Unaligned 0x112 "unaligned." ShortVar, Volatile 0x113 "volatile." Nothing, Tail 0x114 "tail." Nothing, Initobj 0x115 "initobj" Token,
    Constrained 0x116 "constrained." Token, Cpblk 0x117 "cpblk" Nothing, Initblk 0x118 "initblk" Nothing, NoCheck 0x119 "no." ShortVar, Rethrow 0x11a "rethrow" Nothing,
    Sizeof 0x11c "sizeof" Token, Refanytype 0x11d "refanytype" Nothing, Readonly 0x11e "readonly." Nothing,
}

impl Op {
    /// The code after it is only reached by a jump.
    pub fn ends(self) -> bool {
        use Op::*;
        matches!(self, Br | BrS | Leave | LeaveS | Ret | Throw | Rethrow | Endfinally | Endfilter | Jmp)
    }

    /// Only qualifies the next instruction.
    pub fn is_prefix(self) -> bool {
        use Op::*;
        matches!(self, Unaligned | Volatile | Tail | Constrained | NoCheck | Readonly)
    }
}

/// Reads one instruction.
fn insn(code: &[u8], at: usize) -> Option<Insn> {
    let mut next = at + 1;
    let mut n = u16::from(*code.get(at)?);
    if n == 0xfe {
        n = 0x100 | u16::from(*code.get(next)?);
        next += 1;
    }
    let (op, follows) = Op::read(n)?;
    let size = match follows {
        Follows::Nothing => 0,
        Follows::Byte | Follows::ShortVar | Follows::ShortJump => 1,
        Follows::Var => 2,
        Follows::Long | Follows::Double => 8,
        Follows::Int | Follows::Single | Follows::Jump | Follows::Jumps | Follows::Token | Follows::Text => 4,
    };
    let bytes = code.get(next..next + size)?;
    next += size;
    let n = number(bytes, 0, size);
    let jump = |from: usize, n: u64| (from as u32).wrapping_add(n as u32);
    let operand = match follows {
        Follows::Nothing => Operand::None,
        Follows::Byte => Operand::Int(i64::from(n as i8)),
        Follows::Int => Operand::Int(i64::from(n as i32)),
        Follows::Long => Operand::Int(n as i64),
        Follows::Single => Operand::Float(f64::from(f32::from_bits(n as u32))),
        Follows::Double => Operand::Float(f64::from_bits(n)),
        Follows::ShortVar | Follows::Var => Operand::Var(n as u16),
        Follows::ShortJump => Operand::Jump(jump(next, n as i8 as u64)),
        Follows::Jump => Operand::Jump(jump(next, n)),
        Follows::Token => Operand::Token(n as u32),
        Follows::Text => Operand::Text(n as u32 & 0xff_ffff),
        Follows::Jumps => {
            let table = code.get(next..next.checked_add((n as usize).checked_mul(4)?)?)?;
            next += table.len();
            Operand::Jumps(table.chunks_exact(4).map(|c| jump(next, number(c, 0, 4))).collect())
        }
    };
    Some(Insn { at: at as u32, size: (next - at) as u32, op, operand })
}

/// Reads the code of a method.
pub fn body(image: &Image, at: u64) -> Option<Body> {
    let bytes = image.bytes_at(at);
    let first = *bytes.first()?;
    let (header, size, locals, more) = match first & 3 {
        2 => (1, usize::from(first >> 2), 0, false),
        3 => {
            let header = usize::from(*bytes.get(1)? >> 4) * 4;
            (header.max(12), number(bytes, 4, 4) as usize, number(bytes, 8, 4) as u32, first & 8 != 0)
        }
        _ => return None,
    };
    let code = bytes.get(header..header.checked_add(size)?)?;
    let mut out = Body { addr: at + header as u64, locals, ..Body::default() };
    let mut next = 0;
    while next < code.len() {
        let Some(i) = insn(code, next) else {
            out.damaged = true;
            break;
        };
        next += i.size as usize;
        out.code.push(i);
    }
    if more {
        clauses(bytes, (header + size).next_multiple_of(4), &mut out.clauses);
    }
    let end = code.len() as u32;
    out.clauses.retain(|c| [c.body, c.handler].iter().all(|(a, b)| a < b && *b <= end));
    Some(out)
}

fn clauses(bytes: &[u8], mut at: usize, out: &mut Vec<Clause>) {
    // Sections of another kind may come first.
    for _ in 0..8 {
        let kind = number(bytes, at, 1);
        let wide = kind & 0x40 != 0;
        let size = number(bytes, at + 1, if wide { 3 } else { 1 }) as usize;
        if kind & 0x3f == 1 {
            let step = if wide { 24 } else { 12 };
            for i in 0..size.saturating_sub(4) / step {
                let at = at + 4 + i * step;
                if at + step > bytes.len() {
                    break;
                }
                out.push(clause(bytes, at, wide));
            }
        }
        if kind & 0x80 == 0 || size == 0 {
            break;
        }
        at = (at + size).next_multiple_of(4);
    }
}

fn clause(bytes: &[u8], at: usize, wide: bool) -> Clause {
    let n = |offset: usize, size: usize| number(bytes, at + offset, size) as u32;
    let (flags, parts) = if wide { (n(0, 4), [n(4, 4), n(8, 4), n(12, 4), n(16, 4)]) } else { (n(0, 2), [n(2, 2), n(4, 1), n(5, 2), n(7, 1)]) };
    let last = n(if wide { 20 } else { 8 }, 4);
    let kind = match flags & 7 {
        0 => Protection::Catch(last),
        1 => Protection::Filter(last, parts[2]),
        2 => Protection::Finally,
        _ => Protection::Fault,
    };
    Clause { kind, body: (parts[0], parts[0].saturating_add(parts[1])), handler: (parts[2], parts[2].saturating_add(parts[3])) }
}
