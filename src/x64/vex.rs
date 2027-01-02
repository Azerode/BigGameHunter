//! Names of the instructions that came after SSE3, and the form that AVX gives
//! to the older ones.

use super::*;

/// How AVX writes an instruction. Its name and its operands are those of the
/// SSE instruction that does the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vex {
    /// It works on 32 bytes. Otherwise it clears the upper 16 of the result.
    pub wide: bool,
    /// The first value has an operand of its own, the second one: the result
    /// does not replace it.
    pub three: bool,
}

/// Instructions whose code starts with `0f 38`. Those that only exist with the
/// AVX form come last.
pub(super) fn name_38(op: u8) -> Option<&'static str> {
    Some(match op {
        0x00 => "pshufb",
        0x01 => "phaddw",
        0x02 => "phaddd",
        0x03 => "phaddsw",
        0x04 => "pmaddubsw",
        0x05 => "phsubw",
        0x06 => "phsubd",
        0x07 => "phsubsw",
        0x08 => "psignb",
        0x09 => "psignw",
        0x0a => "psignd",
        0x0b => "pmulhrsw",
        0x10 => "pblendvb",
        0x14 => "blendvps",
        0x15 => "blendvpd",
        0x17 => "ptest",
        0x1c => "pabsb",
        0x1d => "pabsw",
        0x1e => "pabsd",
        0x20 => "pmovsxbw",
        0x21 => "pmovsxbd",
        0x22 => "pmovsxbq",
        0x23 => "pmovsxwd",
        0x24 => "pmovsxwq",
        0x25 => "pmovsxdq",
        0x28 => "pmuldq",
        0x29 => "pcmpeqq",
        0x2a => "movntdqa",
        0x2b => "packusdw",
        0x30 => "pmovzxbw",
        0x31 => "pmovzxbd",
        0x32 => "pmovzxbq",
        0x33 => "pmovzxwd",
        0x34 => "pmovzxwq",
        0x35 => "pmovzxdq",
        0x37 => "pcmpgtq",
        0x38 => "pminsb",
        0x39 => "pminsd",
        0x3a => "pminuw",
        0x3b => "pminud",
        0x3c => "pmaxsb",
        0x3d => "pmaxsd",
        0x3e => "pmaxuw",
        0x3f => "pmaxud",
        0x40 => "pmulld",
        0x41 => "phminposuw",
        0xc8 => "sha1nexte",
        0xc9 => "sha1msg1",
        0xca => "sha1msg2",
        0xcb => "sha256rnds2",
        0xcc => "sha256msg1",
        0xcd => "sha256msg2",
        0xdb => "aesimc",
        0xdc => "aesenc",
        0xdd => "aesenclast",
        0xde => "aesdec",
        0xdf => "aesdeclast",
        _ => return None,
    })
}

/// Those of `0f 38` that only AVX has, with the size of an operand in memory
/// when it is not that of the registers.
pub(super) fn avx_38(op: u8, w: bool) -> Option<(&'static str, Option<u8>)> {
    let all = |name| Some((name, None));
    let one = |name, size| Some((name, Some(size)));
    match op {
        0x0c => all("permilps"),
        0x0d => all("permilpd"),
        0x16 => all("permps"),
        0x18 => one("broadcastss", 4),
        0x19 => one("broadcastsd", 8),
        0x1a => one("broadcastf128", 16),
        0x36 => all("permd"),
        0x45 => all(if w { "psrlvq" } else { "psrlvd" }),
        0x46 => all("psravd"),
        0x47 => all(if w { "psllvq" } else { "psllvd" }),
        0x58 => one("pbroadcastd", 4),
        0x59 => one("pbroadcastq", 8),
        0x5a => one("broadcasti128", 16),
        0x78 => one("pbroadcastb", 1),
        0x79 => one("pbroadcastw", 2),
        0x96..=0xbf => {
            let name = *FUSED.get(usize::from(op >> 4) - 9)?.get(usize::from((op & 15).checked_sub(6)?))?;
            let name = name[usize::from(w)];
            // The last letters say whether there is one number or several.
            if name.ends_with("ss") || name.ends_with("sd") { one(name, if w { 8 } else { 4 }) } else { all(name) }
        }
        _ => None,
    }
}

macro_rules! fused {
    ($($order:literal)*) => {
        [$([
            [concat!("fmaddsub", $order, "ps"), concat!("fmaddsub", $order, "pd")],
            [concat!("fmsubadd", $order, "ps"), concat!("fmsubadd", $order, "pd")],
            [concat!("fmadd", $order, "ps"), concat!("fmadd", $order, "pd")],
            [concat!("fmadd", $order, "ss"), concat!("fmadd", $order, "sd")],
            [concat!("fmsub", $order, "ps"), concat!("fmsub", $order, "pd")],
            [concat!("fmsub", $order, "ss"), concat!("fmsub", $order, "sd")],
            [concat!("fnmadd", $order, "ps"), concat!("fnmadd", $order, "pd")],
            [concat!("fnmadd", $order, "ss"), concat!("fnmadd", $order, "sd")],
            [concat!("fnmsub", $order, "ps"), concat!("fnmsub", $order, "pd")],
            [concat!("fnmsub", $order, "ss"), concat!("fnmsub", $order, "sd")],
        ]),*]
    };
}

/// A product and a sum in one instruction. The digits say which operands are
/// multiplied, and which one is added.
const FUSED: [[[&str; 2]; 10]; 3] = fused!("132" "213" "231");

/// Instructions whose code starts with `0f 3a`, and that end with a constant.
pub(super) fn name_3a(op: u8) -> Option<&'static str> {
    Some(match op {
        0x08 => "roundps",
        0x09 => "roundpd",
        0x0a => "roundss",
        0x0b => "roundsd",
        0x0c => "blendps",
        0x0d => "blendpd",
        0x0e => "pblendw",
        0x0f => "palignr",
        0x14 => "pextrb",
        0x15 => "pextrw",
        0x16 => "pextrd",
        0x17 => "extractps",
        0x20 => "pinsrb",
        0x21 => "insertps",
        0x22 => "pinsrd",
        0x40 => "dpps",
        0x41 => "dppd",
        0x42 => "mpsadbw",
        0x44 => "pclmulqdq",
        0x60 => "pcmpestrm",
        0x61 => "pcmpestri",
        0x62 => "pcmpistrm",
        0x63 => "pcmpistri",
        0xcc => "sha1rnds4",
        0xdf => "aeskeygenassist",
        _ => return None,
    })
}

/// Those of `0f 3a` that only AVX has.
pub(super) fn avx_3a(op: u8) -> Option<&'static str> {
    Some(match op {
        0x00 => "permq",
        0x01 => "permpd",
        0x02 => "pblendd",
        0x04 => "permilps",
        0x05 => "permilpd",
        0x06 => "perm2f128",
        0x18 => "insertf128",
        0x19 => "extractf128",
        0x38 => "inserti128",
        0x39 => "extracti128",
        0x46 => "perm2i128",
        0x4a => "blendvps",
        0x4b => "blendvpd",
        0x4c => "pblendvb",
        _ => return None,
    })
}

/// Bytes that an instruction reads from memory to widen them to 16.
pub(super) fn widened(name: &str) -> Option<u8> {
    Some(match name.strip_prefix("pmovsx").or(name.strip_prefix("pmovzx"))? {
        "bw" | "wd" | "dq" => 8,
        "bd" | "wq" => 4,
        _ => 2,
    })
}

/// Whether the AVX form has one more operand than the SSE one.
pub(super) fn takes_three(name: &str, operands: &[Operand]) -> bool {
    let vector = |n: usize| matches!(operands.get(n), Some(Operand::Reg(r)) if r.class == RegClass::Vector);
    let constant = matches!(operands.get(2), Some(Operand::Imm(_)));
    if !vector(0) {
        return false;
    }
    match name {
        "movhlps" | "movlhps" | "movhps" | "movhpd" | "movlps" | "movlpd" => true,
        "movss" | "movsd" => vector(1),
        "cvtsi2ss" | "cvtsi2sd" | "cvtss2sd" | "cvtsd2ss" => true,
        "permilps" | "permilpd" => !constant,
        "pshufd" | "pshufhw" | "pshuflw" | "sqrtps" | "sqrtpd" | "rcpps" | "rsqrtps" | "ptest" | "lddqu" | "roundps" | "roundpd"
        | "aesimc" | "aeskeygenassist" | "permq" | "permpd" | "phminposuw" | "ucomiss" | "ucomisd" | "comiss" | "comisd" => false,
        _ => !["mov", "pmov", "cvt", "pabs", "broadcast", "pbroadcast", "pcmpist", "pcmpest", "extract"].iter().any(|p| name.starts_with(p)),
    }
}

/// The operand that stays at 16 bytes in an instruction that works on 32.
pub(super) fn narrow(name: &str, operands: &[Operand]) -> Option<usize> {
    match name {
        "extractf128" | "extracti128" | "cvtpd2ps" | "cvttpd2dq" | "cvtpd2dq" => Some(0),
        "cvtdq2pd" | "cvtps2pd" | "broadcastf128" | "broadcasti128" | "broadcastss" | "broadcastsd" => Some(1),
        "insertf128" | "inserti128" => Some(2),
        "psllw" | "pslld" | "psllq" | "psrlw" | "psrld" | "psrlq" | "psraw" | "psrad" => Some(2).filter(|_| operands.len() == 3),
        _ => (name.starts_with("pmov") && name != "pmovmskb" || name.starts_with("pbroadcast")).then_some(1),
    }
}
