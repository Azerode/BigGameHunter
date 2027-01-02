use super::*;
use crate::arm64;
use std::fmt;

const CONDITIONS: [&str; 16] =
    ["o", "no", "b", "ae", "e", "ne", "be", "a", "s", "ns", "p", "np", "l", "ge", "le", "g"];
const R64: [&str; 8] = ["rax", "rcx", "rdx", "rbx", "rsp", "rbp", "rsi", "rdi"];
const R8: [&str; 8] = ["al", "cl", "dl", "bl", "spl", "bpl", "sil", "dil"];
const SEGMENTS: [&str; 8] = ["es", "cs", "ss", "ds", "fs", "gs", "?", "?"];

impl fmt::Display for Reg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let n = self.num as usize;
        match (self.class, self.size) {
            (RegClass::Gp, 8) if n < 8 => f.write_str(R64[n]),
            (RegClass::Gp, 4) if n < 8 => write!(f, "e{}", &R64[n][1..]),
            (RegClass::Gp, 2) if n < 8 => f.write_str(&R64[n][1..]),
            (RegClass::Gp, _) if n < 8 => f.write_str(R8[n]),
            (RegClass::Gp, size) => {
                write!(f, "r{n}{}", match size { 8 => "", 4 => "d", 2 => "w", _ => "b" })
            }
            (RegClass::GpHigh, _) => f.write_str(["ah", "ch", "dh", "bh"][n & 3]),
            (RegClass::Vector, 32) => write!(f, "ymm{n}"),
            (RegClass::Vector, _) => write!(f, "xmm{n}"),
            (RegClass::Mmx, _) => write!(f, "mm{n}"),
            (RegClass::Segment, _) => f.write_str(SEGMENTS[n & 7]),
            (RegClass::Control, _) => write!(f, "cr{n}"),
            (RegClass::Debug, _) => write!(f, "dr{n}"),
            (RegClass::X87, _) => write!(f, "st({n})"),
        }
    }
}

fn signed_hex(value: i64) -> String {
    let sign = if value < 0 { "-" } else { "" };
    format!("{sign}0x{:x}", value.unsigned_abs())
}

impl fmt::Display for Mem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let prefix = match self.size {
            1 => "byte ptr ",
            2 => "word ptr ",
            4 => "dword ptr ",
            8 => "qword ptr ",
            10 => "tbyte ptr ",
            16 => "xmmword ptr ",
            32 => "ymmword ptr ",
            _ => "",
        };
        f.write_str(prefix)?;
        if let Some(s) = self.segment {
            write!(f, "{}:", SEGMENTS[(s & 7) as usize])?;
        }
        if self.rip {
            return write!(f, "[0x{:x}]", self.disp);
        }
        let reg = |num| Reg { class: RegClass::Gp, num, size: self.word };
        f.write_str("[")?;
        let mut first = true;
        if let Some(base) = self.base {
            write!(f, "{}", reg(base))?;
            first = false;
        }
        if let Some(index) = self.index {
            write!(f, "{}{}*{}", if first { "" } else { "+" }, reg(index), self.scale)?;
            first = false;
        }
        if first {
            write!(f, "0x{:x}", self.disp)?;
        } else if self.disp != 0 {
            write!(f, "{}{}", if self.disp < 0 { "" } else { "+" }, signed_hex(self.disp))?;
        }
        f.write_str("]")
    }
}

impl fmt::Display for Insn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.word != 0 {
            return f.write_str(&arm64::text(arm64::decode(self.word, self.addr)));
        }
        if self.lock {
            f.write_str("lock ")?;
        }
        match self.repeat {
            Repeat::Rep if matches!(self.name, "cmps" | "scas") => f.write_str("repe ")?,
            Repeat::Rep => f.write_str("rep ")?,
            Repeat::Repne => f.write_str("repne ")?,
            Repeat::None => {}
        }
        if self.vex.is_some() && self.operands.iter().any(|o| matches!(o, Operand::Reg(r) if r.class == RegClass::Vector)) {
            f.write_str("v")?;
        }
        f.write_str(self.name)?;
        if let Some(c) = self.cond {
            f.write_str(CONDITIONS[(c & 15) as usize])?;
        }
        if matches!(self.name, "movs" | "stos" | "lods" | "scas" | "cmps") {
            f.write_str(match self.size { 1 => "b", 2 => "w", 4 => "d", _ => "q" })?;
        }
        for (i, operand) in self.operands.iter().enumerate() {
            f.write_str(if i == 0 { " " } else { ", " })?;
            match operand {
                Operand::Reg(r) => write!(f, "{r}")?,
                Operand::Mem(m) => write!(f, "{m}")?,
                Operand::Imm(v) => {
                    // Show the value at the width the instruction uses.
                    let mask = if self.size >= 8 { u64::MAX } else { (1 << (8 * u32::from(self.size.max(1)))) - 1 };
                    write!(f, "0x{:x}", *v as u64 & mask)?;
                }
                Operand::Target(t) => write!(f, "0x{t:x}")?,
            }
        }
        Ok(())
    }
}
