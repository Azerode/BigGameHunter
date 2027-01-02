//! The instruction record that every processor fills.
//!
//! Jumps, calls and returns have the same names on all of them: `jmp`, `j` with
//! a condition, `call` and `ret`.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegClass {
    /// General purpose register, numbered as in the instruction encoding.
    Gp,
    /// The second byte of rax, rcx, rdx or rbx.
    GpHigh,
    Vector,
    Mmx,
    Segment,
    Control,
    Debug,
    X87,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reg {
    pub class: RegClass,
    pub num: u8,
    /// Size in bytes.
    pub size: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mem {
    /// Segment override that changes the address: `fs` (4) or `gs` (5).
    pub segment: Option<u8>,
    pub base: Option<u8>,
    pub index: Option<u8>,
    pub scale: u8,
    /// Displacement, or the full address when `rip` is set.
    pub disp: i64,
    /// The address does not depend on any register but the instruction pointer.
    pub rip: bool,
    /// Size of the address registers in bytes.
    pub word: u8,
    /// Access size in bytes, 0 when the instruction does not access memory.
    pub size: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operand {
    Reg(Reg),
    Mem(Mem),
    /// Immediate, sign-extended to 64 bits.
    Imm(i64),
    /// Branch destination.
    Target(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repeat {
    None,
    Rep,
    Repne,
}

#[derive(Debug, Clone)]
pub struct Insn {
    pub addr: u64,
    pub len: u8,
    /// Mnemonic. Conditional instructions use `j`, `set` and `cmov` with `cond`.
    pub name: &'static str,
    pub cond: Option<u8>,
    /// Operand size in bytes.
    pub size: u8,
    pub repeat: Repeat,
    pub lock: bool,
    pub operands: Vec<Operand>,
    /// Set for the instructions of AVX on x86 and x64.
    pub vex: Option<crate::x64::Vex>,
    /// The instruction itself, for processors where all have four bytes.
    pub word: u32,
}

impl Insn {
    pub fn end(&self) -> u64 {
        self.addr.wrapping_add(u64::from(self.len))
    }

    pub fn target(&self) -> Option<u64> {
        match self.operands.first() {
            Some(Operand::Target(t)) => Some(*t),
            _ => None,
        }
    }

    /// True when execution never continues with the next instruction.
    pub fn stops(&self) -> bool {
        matches!(self.name, "ret" | "jmp" | "ud2" | "hlt" | "int3" | "iret")
    }
}
