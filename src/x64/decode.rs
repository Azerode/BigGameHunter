use super::vex::{avx_38, avx_3a, name_38, name_3a, narrow, takes_three, widened};
use super::*;

const ARITH: [&str; 8] = ["add", "or", "adc", "sbb", "and", "sub", "xor", "cmp"];
const SHIFTS: [&str; 8] = ["rol", "ror", "rcl", "rcr", "shl", "shr", "shl", "sar"];

struct Decoder<'a> {
    bytes: &'a [u8],
    pos: usize,
    addr: u64,
    /// Decode x64 instructions, not x86.
    long: bool,
    rex: u8,
    opsize: bool,
    repeat: Repeat,
    lock: bool,
    segment: Option<u8>,
    /// Filled by `modrm`.
    mode: u8,
    reg: u8,
    rm: Rm,
    /// Memory operands relative to the instruction pointer, resolved at the end.
    rip: bool,
    /// Addresses made of 16-bit registers, which are not interpreted.
    short_address: bool,
    /// For the instructions of AVX: the register that they have in addition,
    /// and whether they work on 32 bytes.
    extra: Option<(u8, bool)>,
}

#[derive(Clone, Copy)]
enum Rm {
    Reg(u8),
    Mem(Mem),
}

/// Decodes one instruction. Returns `None` for invalid or truncated bytes.
pub fn decode(bytes: &[u8], addr: u64, long: bool) -> Option<Insn> {
    let mut d = Decoder {
        bytes: &bytes[..bytes.len().min(15)],
        pos: 0,
        addr,
        long,
        rex: 0,
        opsize: false,
        repeat: Repeat::None,
        lock: false,
        segment: None,
        mode: 0,
        reg: 0,
        rm: Rm::Reg(0),
        rip: false,
        short_address: false,
        extra: None,
    };
    let mut insn = d.instruction()?;
    insn.len = d.pos as u8;
    if d.rip {
        let end = insn.end();
        for operand in &mut insn.operands {
            if let Operand::Mem(m) = operand {
                if m.rip {
                    m.disp = end.wrapping_add(m.disp as u64) as i64;
                }
            }
        }
    }
    Some(insn)
}

impl Decoder<'_> {
    fn u8(&mut self) -> Option<u8> {
        let b = *self.bytes.get(self.pos)?;
        self.pos += 1;
        Some(b)
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    /// Reads a sign-extended little-endian integer.
    fn int(&mut self, size: u8) -> Option<i64> {
        let mut value = 0u64;
        for i in 0..size {
            value |= u64::from(self.u8()?) << (8 * i);
        }
        let shift = 64 - 8 * u32::from(size);
        Some(((value << shift) as i64) >> shift)
    }

    fn wide(&self) -> bool {
        self.rex & 8 != 0
    }

    fn size(&self) -> u8 {
        if self.wide() {
            8
        } else if self.opsize {
            2
        } else {
            4
        }
    }

    /// Size of an address.
    fn word(&self) -> u8 {
        if self.long { 8 } else { 4 }
    }

    /// Size for instructions such as `push` that default to the size of an address.
    fn stack_size(&self) -> u8 {
        if self.opsize { 2 } else { self.word() }
    }

    fn gp(&self, num: u8, size: u8) -> Operand {
        if size == 1 && self.rex == 0 && (4..8).contains(&num) {
            return Operand::Reg(Reg { class: RegClass::GpHigh, num: num - 4, size: 1 });
        }
        Operand::Reg(Reg { class: RegClass::Gp, num, size })
    }

    fn vector(num: u8) -> Operand {
        Operand::Reg(Reg { class: RegClass::Vector, num, size: 16 })
    }

    /// Register number from the low bits of the opcode.
    fn low_reg(&self, opcode: u8) -> u8 {
        (opcode & 7) | (self.rex & 1) << 3
    }

    fn modrm(&mut self) -> Option<()> {
        let b = self.u8()?;
        self.mode = b >> 6;
        self.reg = (b >> 3 & 7) | (self.rex & 4) << 1;
        let low = b & 7;
        if self.mode == 3 {
            self.rm = Rm::Reg(low | (self.rex & 1) << 3);
            return Some(());
        }
        let mut mem =
            Mem { segment: self.segment, base: None, index: None, scale: 1, disp: 0, rip: false, word: self.word(), size: 0 };
        if self.short_address {
            match (self.mode, low) {
                (0, 6) | (2, _) => self.int(2)?,
                (1, _) => self.int(1)?,
                _ => 0,
            };
            self.rm = Rm::Mem(mem);
            return Some(());
        }
        let mut base = low;
        if low == 4 {
            let sib = self.u8()?;
            let index = (sib >> 3 & 7) | (self.rex & 2) << 2;
            if index != 4 {
                mem.index = Some(index);
                mem.scale = 1 << (sib >> 6);
            }
            base = sib & 7;
        }
        if base == 5 && self.mode == 0 {
            mem.disp = self.int(4)?;
            if !self.long {
                // The displacement is a full address.
                mem.disp &= 0xffff_ffff;
                mem.rip = mem.index.is_none();
            } else if low != 4 {
                mem.rip = true;
                self.rip = true;
            }
        } else {
            mem.base = Some(base | (self.rex & 1) << 3);
            mem.disp = match self.mode {
                1 => self.int(1)?,
                2 => self.int(4)?,
                _ => 0,
            };
        }
        self.rm = Rm::Mem(mem);
        Some(())
    }

    fn rm(&self, size: u8) -> Operand {
        match self.rm {
            Rm::Reg(n) => self.gp(n, size),
            Rm::Mem(m) => Operand::Mem(Mem { size, ..m }),
        }
    }

    fn rm_vector(&self, size: u8) -> Operand {
        match self.rm {
            Rm::Reg(n) => Self::vector(n),
            Rm::Mem(m) => Operand::Mem(Mem { size, ..m }),
        }
    }

    fn insn(&self, name: &'static str, size: u8, operands: Vec<Operand>) -> Insn {
        Insn {
            addr: self.addr,
            len: 0,
            name,
            cond: None,
            size,
            repeat: Repeat::None,
            lock: self.lock,
            operands,
            vex: None,
            word: 0,
        }
    }

    fn branch(&mut self, name: &'static str, cond: Option<u8>, size: u8) -> Option<Insn> {
        let offset = self.int(size)?;
        let target = self.addr.wrapping_add(self.pos as u64).wrapping_add(offset as u64);
        let target = if self.long { target } else { target & 0xffff_ffff };
        let mut insn = self.insn(name, self.word(), vec![Operand::Target(target)]);
        insn.cond = cond;
        Some(insn)
    }

    fn string(&self, name: &'static str, opcode: u8) -> Insn {
        let mut insn = self.insn(name, if opcode & 1 == 0 { 1 } else { self.size() }, Vec::new());
        insn.repeat = self.repeat;
        insn
    }

    fn instruction(&mut self) -> Option<Insn> {
        loop {
            match self.peek()? {
                0x66 => self.opsize = true,
                0xf2 => self.repeat = Repeat::Repne,
                0xf3 => self.repeat = Repeat::Rep,
                0xf0 => self.lock = true,
                0x64 => self.segment = Some(4),
                0x65 => self.segment = Some(5),
                0x26 | 0x2e | 0x36 | 0x3e => {}
                // 32-bit addressing is not generated by compilers for x64 code.
                0x67 => self.short_address = !self.long,
                _ => break,
            }
            self.pos += 1;
        }
        if self.long && self.peek()? & 0xf0 == 0x40 {
            self.rex = self.u8()?;
        }
        let op = self.u8()?;
        let byte = |odd: u8, size: u8| if odd & 1 == 0 { 1 } else { size };
        let size = byte(op, self.size());
        // Immediates are at most 32 bits, sign-extended.
        let imm_size = size.min(4);
        if !self.long {
            if let Some(insn) = self.x86_only(op) {
                return insn;
            }
        }
        Some(match op {
            0x00..=0x3f if op & 7 < 6 => {
                let name = ARITH[(op >> 3) as usize];
                if op & 7 >= 4 {
                    let imm = self.int(imm_size)?;
                    return Some(self.insn(name, size, vec![self.gp(RAX, size), Operand::Imm(imm)]));
                }
                self.modrm()?;
                let (rm, reg) = (self.rm(size), self.gp(self.reg, size));
                self.insn(name, size, if op & 2 == 0 { vec![rm, reg] } else { vec![reg, rm] })
            }
            0x0f => return self.two_byte(),
            0x50..=0x57 => self.insn("push", self.stack_size(), vec![self.gp(self.low_reg(op), self.stack_size())]),
            0x58..=0x5f => self.insn("pop", self.stack_size(), vec![self.gp(self.low_reg(op), self.stack_size())]),
            0x62 => return self.vector_extension(op),
            0x63 => {
                self.modrm()?;
                let size = self.size();
                self.insn("movsxd", size, vec![self.gp(self.reg, size), self.rm(4)])
            }
            0x68 | 0x6a => {
                let imm = self.int(if op == 0x68 { 4 } else { 1 })?;
                self.insn("push", self.stack_size(), vec![Operand::Imm(imm)])
            }
            0x69 | 0x6b => {
                self.modrm()?;
                let size = self.size();
                let imm = self.int(if op == 0x6b { 1 } else { size.min(4) })?;
                self.insn("imul", size, vec![self.gp(self.reg, size), self.rm(size), Operand::Imm(imm)])
            }
            0x6c | 0x6d => self.string("ins", op),
            0x6e | 0x6f => self.string("outs", op),
            0x70..=0x7f => return self.branch("j", Some(op & 15), 1),
            0x80..=0x83 if op != 0x82 || !self.long => {
                self.modrm()?;
                let imm = self.int(if op == 0x81 { imm_size } else { 1 })?;
                let name = ARITH[(self.reg & 7) as usize];
                self.insn(name, size, vec![self.rm(size), Operand::Imm(imm)])
            }
            0x84..=0x8b => {
                self.modrm()?;
                let name = ["test", "xchg", "mov", "mov"][((op - 0x84) >> 1) as usize];
                let (rm, reg) = (self.rm(size), self.gp(self.reg, size));
                self.insn(name, size, if op >= 0x8a { vec![reg, rm] } else { vec![rm, reg] })
            }
            0x8c | 0x8e => {
                self.modrm()?;
                let segment = Operand::Reg(Reg { class: RegClass::Segment, num: self.reg & 7, size: 2 });
                let rm = self.rm(2);
                self.insn("mov", 2, if op == 0x8c { vec![rm, segment] } else { vec![segment, rm] })
            }
            0x8d => {
                self.modrm()?;
                let Rm::Mem(m) = self.rm else { return None };
                let size = self.size();
                let mem = Operand::Mem(Mem { size: 0, segment: None, ..m });
                self.insn("lea", size, vec![self.gp(self.reg, size), mem])
            }
            0x8f => {
                self.modrm()?;
                self.insn("pop", self.stack_size(), vec![self.rm(self.stack_size())])
            }
            0x90 if self.rex & 1 == 0 => {
                self.insn(if self.repeat == Repeat::Rep { "pause" } else { "nop" }, 4, vec![])
            }
            0x90..=0x97 => {
                let size = self.size();
                self.insn("xchg", size, vec![self.gp(self.low_reg(op), size), self.gp(RAX, size)])
            }
            0x98 => self.insn(match self.size() { 8 => "cdqe", 4 => "cwde", _ => "cbw" }, self.size(), vec![]),
            0x99 => self.insn(match self.size() { 8 => "cqo", 4 => "cdq", _ => "cwd" }, self.size(), vec![]),
            0x9b => self.insn("fwait", 4, vec![]),
            0x9c => self.insn(if self.long { "pushfq" } else { "pushfd" }, self.word(), vec![]),
            0x9d => self.insn(if self.long { "popfq" } else { "popfd" }, self.word(), vec![]),
            0x9e => self.insn("sahf", 1, vec![]),
            0x9f => self.insn("lahf", 1, vec![]),
            0xa0..=0xa3 => {
                let disp = if self.long { self.int(8)? } else { self.int(4)? & 0xffff_ffff };
                let segment = self.segment;
                let mem = Mem { segment, base: None, index: None, scale: 1, disp, rip: !self.long, word: self.word(), size };
                let (reg, mem) = (self.gp(RAX, size), Operand::Mem(mem));
                self.insn(if self.long { "movabs" } else { "mov" }, size, if op < 0xa2 { vec![reg, mem] } else { vec![mem, reg] })
            }
            0xa4 | 0xa5 => self.string("movs", op),
            0xa6 | 0xa7 => self.string("cmps", op),
            0xa8 | 0xa9 => {
                let imm = self.int(imm_size)?;
                self.insn("test", size, vec![self.gp(RAX, size), Operand::Imm(imm)])
            }
            0xaa | 0xab => self.string("stos", op),
            0xac | 0xad => self.string("lods", op),
            0xae | 0xaf => self.string("scas", op),
            0xb0..=0xb7 => {
                let imm = self.int(1)?;
                self.insn("mov", 1, vec![self.gp(self.low_reg(op), 1), Operand::Imm(imm)])
            }
            0xb8..=0xbf => {
                let size = self.size();
                let imm = self.int(size)?;
                let name = if size == 8 { "movabs" } else { "mov" };
                self.insn(name, size, vec![self.gp(self.low_reg(op), size), Operand::Imm(imm)])
            }
            0xc0 | 0xc1 | 0xd0..=0xd3 => {
                self.modrm()?;
                let count = match op {
                    0xc0 | 0xc1 => Operand::Imm(self.int(1)? & 0xff),
                    0xd0 | 0xd1 => Operand::Imm(1),
                    _ => Operand::Reg(Reg { class: RegClass::Gp, num: RCX, size: 1 }),
                };
                self.insn(SHIFTS[(self.reg & 7) as usize], size, vec![self.rm(size), count])
            }
            0xc2 => {
                let imm = self.int(2)? & 0xffff;
                self.insn("ret", self.word(), vec![Operand::Imm(imm)])
            }
            0xc3 => self.insn("ret", self.word(), vec![]),
            0xc4 | 0xc5 => return self.vector_extension(op),
            0xc6 | 0xc7 => {
                self.modrm()?;
                if self.reg & 7 == 7 && matches!(self.rm, Rm::Reg(0 | 8)) {
                    let imm = self.int(imm_size)?;
                    let name = if op == 0xc6 { "xabort" } else { "xbegin" };
                    return Some(self.insn(name, 8, vec![Operand::Imm(imm)]));
                }
                if self.reg & 7 != 0 {
                    return None;
                }
                let imm = self.int(imm_size)?;
                self.insn("mov", size, vec![self.rm(size), Operand::Imm(imm)])
            }
            0xc8 => {
                let (frame, level) = (self.int(2)? & 0xffff, self.int(1)?);
                self.insn("enter", self.word(), vec![Operand::Imm(frame), Operand::Imm(level)])
            }
            0xc9 => self.insn("leave", self.word(), vec![]),
            0xcc => self.insn("int3", 1, vec![]),
            0xcd => {
                let imm = self.int(1)?;
                self.insn("int", 1, vec![Operand::Imm(imm)])
            }
            0xcf => self.insn("iret", self.word(), vec![]),
            0xd7 => self.insn("xlat", 1, vec![]),
            0xd8..=0xdf => return self.x87(op),
            0xe0..=0xe3 => {
                return self.branch(["loopne", "loope", "loop", if self.long { "jrcxz" } else { "jecxz" }][(op & 3) as usize], None, 1)
            }
            0xe4..=0xe7 => {
                let imm = self.int(1)?;
                self.insn(if op < 0xe6 { "in" } else { "out" }, size, vec![Operand::Imm(imm)])
            }
            0xec..=0xef => self.insn(if op < 0xee { "in" } else { "out" }, size, vec![]),
            0xe8 => return self.branch("call", None, 4),
            0xe9 => return self.branch("jmp", None, 4),
            0xeb => return self.branch("jmp", None, 1),
            0xf1 => self.insn("int1", 1, vec![]),
            0xf4 => self.insn("hlt", 1, vec![]),
            0xf5 => self.insn("cmc", 1, vec![]),
            0xf6 | 0xf7 => {
                self.modrm()?;
                let which = self.reg & 7;
                if which < 2 {
                    let imm = self.int(imm_size)?;
                    return Some(self.insn("test", size, vec![self.rm(size), Operand::Imm(imm)]));
                }
                let name = ["", "", "not", "neg", "mul", "imul", "div", "idiv"][which as usize];
                self.insn(name, size, vec![self.rm(size)])
            }
            0xf8..=0xfd => self.insn(["clc", "stc", "cli", "sti", "cld", "std"][(op - 0xf8) as usize], 1, vec![]),
            0xfe | 0xff => {
                self.modrm()?;
                match self.reg & 7 {
                    0 => self.insn("inc", size, vec![self.rm(size)]),
                    1 => self.insn("dec", size, vec![self.rm(size)]),
                    2 if op == 0xff => self.insn("call", self.word(), vec![self.rm(self.word())]),
                    4 if op == 0xff => self.insn("jmp", self.word(), vec![self.rm(self.word())]),
                    6 if op == 0xff => self.insn("push", self.stack_size(), vec![self.rm(self.stack_size())]),
                    3 | 5 if op == 0xff => self.insn("far", 8, vec![self.rm(0)]),
                    _ => return None,
                }
            }
            _ => return None,
        })
    }

    /// Picks one of four values by mandatory prefix: none, 66, F3, F2.
    fn by_prefix<T: Copy>(&self, choices: [T; 4]) -> T {
        choices[match (self.repeat, self.opsize) {
            (Repeat::Rep, _) => 2,
            (Repeat::Repne, _) => 3,
            (Repeat::None, true) => 1,
            (Repeat::None, false) => 0,
        }]
    }

    fn sse(&self, name: &'static str, size: u8, store: bool) -> Insn {
        let (reg, rm) = (Self::vector(self.reg), self.rm_vector(size));
        self.insn(name, size, if store { vec![rm, reg] } else { vec![reg, rm] })
    }

    /// Integer vector instruction: MMX registers without the 66 prefix.
    fn packed(&self, name: &'static str) -> Insn {
        if self.opsize || self.repeat != Repeat::None {
            return self.sse(name, 16, false);
        }
        let mmx = |num: u8| Operand::Reg(Reg { class: RegClass::Mmx, num: num & 7, size: 8 });
        let rm = match self.rm {
            Rm::Reg(n) => mmx(n),
            Rm::Mem(m) => Operand::Mem(Mem { size: 8, ..m }),
        };
        self.insn(name, 8, vec![mmx(self.reg), rm])
    }

    fn two_byte(&mut self) -> Option<Insn> {
        let op = self.u8()?;
        self.after_0f(op)
    }

    fn after_0f(&mut self, op: u8) -> Option<Insn> {
        let size = self.size();
        let byte_size = if op & 1 == 0 { 1 } else { size };
        match op {
            0x05 => return Some(self.insn("syscall", 8, vec![])),
            0x06 | 0x08 | 0x09 | 0x30..=0x37 | 0x77 | 0xa2 | 0xaa => {
                let name = match op {
                    0x06 => "clts",
                    0x08 => "invd",
                    0x09 => "wbinvd",
                    0x30 => "wrmsr",
                    0x31 => "rdtsc",
                    0x32 => "rdmsr",
                    0x33 => "rdpmc",
                    0x77 => "emms",
                    0xa2 => "cpuid",
                    _ => return None,
                };
                return Some(self.insn(name, 4, vec![]));
            }
            0x0b => return Some(self.insn("ud2", 4, vec![])),
            0x38 => {
                let op = self.u8()?;
                return self.after_38(op);
            }
            0x3a => {
                let op = self.u8()?;
                return self.after_3a(op);
            }
            0x80..=0x8f => return self.branch("j", Some(op & 15), 4),
            0xa0 | 0xa8 | 0xa1 | 0xa9 => {
                let num = if op < 0xa8 { 4 } else { 5 };
                let segment = Operand::Reg(Reg { class: RegClass::Segment, num, size: 2 });
                return Some(self.insn(if op & 1 == 0 { "push" } else { "pop" }, self.word(), vec![segment]));
            }
            0xc8..=0xcf => return Some(self.insn("bswap", size, vec![self.gp(self.low_reg(op), size)])),
            0x04 | 0x07 | 0x0a | 0x0c | 0x0e | 0x0f | 0x24..=0x27 | 0x39 | 0x3b..=0x3f | 0xa6 | 0xa7 => {
                return None
            }
            _ => {}
        }
        self.modrm()?;
        let gp_reg = self.gp(self.reg, size);
        let conditional = |mut insn: Insn| {
            insn.cond = Some(op & 15);
            insn
        };
        Some(match op {
            0x01 if self.mode == 3 && matches!(self.bytes[self.pos - 1], 0xd0 | 0xf9) => {
                self.insn(if self.bytes[self.pos - 1] == 0xd0 { "xgetbv" } else { "rdtscp" }, 4, vec![])
            }
            0x00..=0x03 => self.insn("system", 8, vec![self.rm(0)]),
            0x0d => self.insn("prefetch", 1, vec![self.rm(1)]),
            0x10 | 0x11 => {
                let (name, size) = self.by_prefix([("movups", 16), ("movupd", 16), ("movss", 4), ("movsd", 8)]);
                self.sse(name, size, op == 0x11)
            }
            0x12 | 0x13 | 0x16 | 0x17 => {
                let register = matches!(self.rm, Rm::Reg(_));
                let name = match (op & 4 != 0, self.repeat, self.opsize) {
                    (false, Repeat::Repne, _) => "movddup",
                    (false, Repeat::Rep, _) => "movsldup",
                    (true, Repeat::Rep, _) => "movshdup",
                    (false, _, true) => "movlpd",
                    (true, _, true) => "movhpd",
                    (false, ..) => if register { "movhlps" } else { "movlps" },
                    (true, ..) => if register { "movlhps" } else { "movhps" },
                };
                let size = if self.repeat == Repeat::Rep { 16 } else { 8 };
                self.sse(name, size, op & 1 == 1)
            }
            0x14 => self.sse(self.by_prefix(["unpcklps", "unpcklpd", "?", "?"]), 16, false),
            0x15 => self.sse(self.by_prefix(["unpckhps", "unpckhpd", "?", "?"]), 16, false),
            0x18 => self.insn("prefetch", 1, vec![self.rm(1)]),
            0x1e if self.repeat == Repeat::Rep && self.mode == 3 && matches!(self.bytes[self.pos - 1], 0xfa | 0xfb) => {
                self.insn(if self.long { "endbr64" } else { "endbr32" }, 8, vec![])
            }
            0x19..=0x1f => self.insn("nop", size, vec![self.rm(size)]),
            0x20..=0x23 => {
                let class = if op & 1 == 0 { RegClass::Control } else { RegClass::Debug };
                let special = Operand::Reg(Reg { class, num: self.reg, size: self.word() });
                let rm = self.rm(self.word());
                self.insn("mov", self.word(), if op < 0x22 { vec![rm, special] } else { vec![special, rm] })
            }
            0x28 | 0x29 => self.sse(self.by_prefix(["movaps", "movapd", "?", "?"]), 16, op == 0x29),
            0x2a => {
                let name = self.by_prefix(["cvtpi2ps", "cvtpi2pd", "cvtsi2ss", "cvtsi2sd"]);
                let size = if self.repeat == Repeat::None || self.wide() { 8 } else { 4 };
                self.insn(name, size, vec![Self::vector(self.reg), self.rm(size)])
            }
            0x2b => self.sse(self.by_prefix(["movntps", "movntpd", "?", "?"]), 16, true),
            0x2c | 0x2d => {
                let truncating = op == 0x2c;
                let (name, from) = self.by_prefix(if truncating {
                    [("cvttps2pi", 8), ("cvttpd2pi", 16), ("cvttss2si", 4), ("cvttsd2si", 8)]
                } else {
                    [("cvtps2pi", 8), ("cvtpd2pi", 16), ("cvtss2si", 4), ("cvtsd2si", 8)]
                });
                let size = if self.wide() { 8 } else { 4 };
                self.insn(name, size, vec![self.gp(self.reg, size), self.rm_vector(from)])
            }
            0x2e | 0x2f => {
                let names = if op == 0x2e { ["ucomiss", "ucomisd"] } else { ["comiss", "comisd"] };
                let double = self.opsize;
                self.sse(names[usize::from(double)], if double { 8 } else { 4 }, false)
            }
            0x40..=0x4f => conditional(self.insn("cmov", size, vec![gp_reg, self.rm(size)])),
            0x50 => {
                let name = self.by_prefix(["movmskps", "movmskpd", "?", "?"]);
                self.insn(name, 4, vec![self.gp(self.reg, 4), self.rm_vector(16)])
            }
            0x51..=0x59 | 0x5c..=0x5f => {
                let size = self.by_prefix([16, 16, 4, 8]);
                let name = match op {
                    0x51 => self.by_prefix(["sqrtps", "sqrtpd", "sqrtss", "sqrtsd"]),
                    0x52 => self.by_prefix(["rsqrtps", "?", "rsqrtss", "?"]),
                    0x53 => self.by_prefix(["rcpps", "?", "rcpss", "?"]),
                    0x54 => self.by_prefix(["andps", "andpd", "?", "?"]),
                    0x55 => self.by_prefix(["andnps", "andnpd", "?", "?"]),
                    0x56 => self.by_prefix(["orps", "orpd", "?", "?"]),
                    0x57 => self.by_prefix(["xorps", "xorpd", "?", "?"]),
                    0x58 => self.by_prefix(["addps", "addpd", "addss", "addsd"]),
                    0x59 => self.by_prefix(["mulps", "mulpd", "mulss", "mulsd"]),
                    0x5c => self.by_prefix(["subps", "subpd", "subss", "subsd"]),
                    0x5d => self.by_prefix(["minps", "minpd", "minss", "minsd"]),
                    0x5e => self.by_prefix(["divps", "divpd", "divss", "divsd"]),
                    _ => self.by_prefix(["maxps", "maxpd", "maxss", "maxsd"]),
                };
                self.sse(name, size, false)
            }
            0x5a => {
                let (name, size) =
                    self.by_prefix([("cvtps2pd", 8), ("cvtpd2ps", 16), ("cvtss2sd", 4), ("cvtsd2ss", 8)]);
                self.sse(name, size, false)
            }
            0x5b => self.sse(self.by_prefix(["cvtdq2ps", "cvtps2dq", "cvttps2dq", "?"]), 16, false),
            0x6e | 0x7e if self.repeat == Repeat::Rep => self.sse("movq", 8, false),
            0x6e | 0x7e => {
                let size = if self.wide() { 8 } else { 4 };
                let vector = if self.opsize {
                    Self::vector(self.reg)
                } else {
                    Operand::Reg(Reg { class: RegClass::Mmx, num: self.reg & 7, size: 8 })
                };
                let rm = self.rm(size);
                let name = if size == 8 { "movq" } else { "movd" };
                self.insn(name, size, if op == 0x6e { vec![vector, rm] } else { vec![rm, vector] })
            }
            0x6f | 0x7f if self.opsize || self.repeat != Repeat::None => {
                self.sse(self.by_prefix(["movq", "movdqa", "movdqu", "?"]), 16, op == 0x7f)
            }
            0x70..=0x73 => {
                let imm = Operand::Imm(self.int(1)?);
                let mut insn = if op == 0x70 {
                    self.packed(self.by_prefix(["pshufw", "pshufd", "pshufhw", "pshuflw"]))
                } else {
                    let name = match (op, self.reg & 7) {
                        (0x71, 2) => "psrlw",
                        (0x71, 4) => "psraw",
                        (0x71, 6) => "psllw",
                        (0x72, 2) => "psrld",
                        (0x72, 4) => "psrad",
                        (0x72, 6) => "pslld",
                        (0x73, 2) => "psrlq",
                        (0x73, 3) => "psrldq",
                        (0x73, 6) => "psllq",
                        (0x73, 7) => "pslldq",
                        _ => return None,
                    };
                    self.insn(name, 1, vec![self.rm_vector(16)])
                };
                insn.size = 1;
                insn.operands.push(imm);
                insn
            }
            0x90..=0x9f => conditional(self.insn("set", 1, vec![self.rm(1)])),
            0xa3 => self.insn("bt", size, vec![self.rm(size), gp_reg]),
            0xab => self.insn("bts", size, vec![self.rm(size), gp_reg]),
            0xb3 => self.insn("btr", size, vec![self.rm(size), gp_reg]),
            0xbb => self.insn("btc", size, vec![self.rm(size), gp_reg]),
            0xa4 | 0xac => {
                let imm = self.int(1)? & 0xff;
                let name = if op == 0xa4 { "shld" } else { "shrd" };
                self.insn(name, size, vec![self.rm(size), gp_reg, Operand::Imm(imm)])
            }
            0xa5 | 0xad => {
                let count = Operand::Reg(Reg { class: RegClass::Gp, num: RCX, size: 1 });
                self.insn(if op == 0xa5 { "shld" } else { "shrd" }, size, vec![self.rm(size), gp_reg, count])
            }
            0xae => {
                let fence = ["lfence", "mfence", "sfence"];
                match (self.mode, self.reg & 7) {
                    (3, n @ 5..=7) => self.insn(fence[(n - 5) as usize], 4, vec![]),
                    (3, _) => self.insn("fsgsbase", 8, vec![self.rm(8)]),
                    (_, 2) => self.insn("ldmxcsr", 4, vec![self.rm(4)]),
                    (_, 3) => self.insn("stmxcsr", 4, vec![self.rm(4)]),
                    _ => self.insn("fxstate", 8, vec![self.rm(0)]),
                }
            }
            0xaf => self.insn("imul", size, vec![gp_reg, self.rm(size)]),
            0xb0 | 0xb1 => {
                self.insn("cmpxchg", byte_size, vec![self.rm(byte_size), self.gp(self.reg, byte_size)])
            }
            0xb6 | 0xb7 => self.insn("movzx", size, vec![gp_reg, self.rm(if op == 0xb6 { 1 } else { 2 })]),
            0xbe | 0xbf => self.insn("movsx", size, vec![gp_reg, self.rm(if op == 0xbe { 1 } else { 2 })]),
            0xb8 if self.repeat == Repeat::Rep => self.insn("popcnt", size, vec![gp_reg, self.rm(size)]),
            0xba => {
                let imm = self.int(1)? & 0xff;
                let name = *["bt", "bts", "btr", "btc"].get(((self.reg & 7).checked_sub(4)?) as usize)?;
                self.insn(name, size, vec![self.rm(size), Operand::Imm(imm)])
            }
            0xbc => {
                let name = if self.repeat == Repeat::Rep { "tzcnt" } else { "bsf" };
                self.insn(name, size, vec![gp_reg, self.rm(size)])
            }
            0xbd => {
                let name = if self.repeat == Repeat::Rep { "lzcnt" } else { "bsr" };
                self.insn(name, size, vec![gp_reg, self.rm(size)])
            }
            0xc0 | 0xc1 => {
                self.insn("xadd", byte_size, vec![self.rm(byte_size), self.gp(self.reg, byte_size)])
            }
            0xc2 => {
                let imm = Operand::Imm(self.int(1)?);
                let mut insn =
                    self.sse(self.by_prefix(["cmpps", "cmppd", "cmpss", "cmpsd"]), self.by_prefix([16, 16, 4, 8]), false);
                insn.operands.push(imm);
                insn
            }
            0xc3 => self.insn("movnti", size, vec![self.rm(size), gp_reg]),
            0xc4..=0xc6 => {
                let imm = Operand::Imm(self.int(1)?);
                let mut insn = match op {
                    0xc6 => self.sse(self.by_prefix(["shufps", "shufpd", "?", "?"]), 16, false),
                    0xc4 => Insn { operands: vec![Self::vector(self.reg), self.rm(4)], ..self.insn("pinsrw", 4, vec![]) },
                    _ => Insn { operands: vec![self.gp(self.reg, 4), self.rm_vector(16)], ..self.insn("pextrw", 4, vec![]) },
                };
                insn.operands.push(imm);
                insn
            }
            0xc7 => {
                let name = match (self.mode, self.reg & 7) {
                    (3, 6) => "rdrand",
                    (3, 7) => "rdseed",
                    (3, _) => return None,
                    (_, 1) => "cmpxchg8b",
                    _ => "xsave",
                };
                self.insn(name, size, vec![self.rm(if self.mode == 3 { size } else { 0 })])
            }
            0xd6 if self.opsize => self.sse("movq", 8, true),
            0x7c => self.sse(self.by_prefix(["?", "haddpd", "?", "haddps"]), 16, false),
            0x7d => self.sse(self.by_prefix(["?", "hsubpd", "?", "hsubps"]), 16, false),
            0xd0 => self.sse(self.by_prefix(["?", "addsubpd", "?", "addsubps"]), 16, false),
            0xd7 => self.insn("pmovmskb", 4, vec![self.gp(self.reg, 4), self.rm_vector(16)]),
            0xe6 => self.sse(self.by_prefix(["?", "cvttpd2dq", "cvtdq2pd", "cvtpd2dq"]), 16, false),
            0xe7 => self.sse("movntdq", 16, true),
            0xf0 => self.sse("lddqu", 16, false),
            _ => self.packed(packed_name(op)?),
        })
    }

    /// Instructions that start with `0f 38`.
    fn after_38(&mut self, op: u8) -> Option<Insn> {
        self.modrm()?;
        let size = self.size();
        if matches!(op, 0xf0 | 0xf1) {
            if self.repeat == Repeat::Repne {
                let from = if op == 0xf0 { 1 } else { size };
                let to = if self.wide() { 8 } else { 4 };
                return Some(self.insn("crc32", from, vec![self.gp(self.reg, to), self.rm(from)]));
            }
            let (reg, rm) = (self.gp(self.reg, size), self.rm(size));
            return Some(self.insn("movbe", size, if op == 0xf0 { vec![reg, rm] } else { vec![rm, reg] }));
        }
        if op == 0xf6 {
            let name = if self.repeat == Repeat::Rep { "adox" } else { "adcx" };
            let size = if self.wide() { 8 } else { 4 };
            return Some(self.insn(name, size, vec![self.gp(self.reg, size), self.rm(size)]));
        }
        let Some(name) = name_38(op) else { return Some(self.packed("sse4")) };
        Some(match op {
            // These read the first register without saying it.
            0xcb | 0x10 | 0x14 | 0x15 => {
                let mut insn = self.sse(name, 16, false);
                insn.operands.push(Self::vector(0));
                insn
            }
            0xc8..=0xcd => self.sse(name, 16, false),
            _ if widened(name).is_some() => self.sse(name, widened(name)?, false),
            _ => self.packed(name),
        })
    }

    /// Instructions that start with `0f 3a`. All end with a constant.
    fn after_3a(&mut self, op: u8) -> Option<Insn> {
        self.modrm()?;
        let imm = self.int(1)? & 0xff;
        let Some(name) = name_3a(op) else { return Some(self.packed("sse4")) };
        let word = if self.wide() { 8 } else { 4 };
        let vector = Self::vector(self.reg);
        // Parts of a register go to memory as they are, and fill another register.
        let part = |d: &Self, size: u8| if d.mode == 3 { d.rm(word.max(4)) } else { d.rm(size) };
        let mut insn = match op {
            0x0a | 0x21 => self.sse(name, 4, false),
            0x0b => self.sse(name, 8, false),
            0x14 | 0x15 => self.insn(name, 4, vec![part(self, op - 0x13), vector]),
            0x16 => self.insn(if word == 8 { "pextrq" } else { name }, word, vec![self.rm(word), vector]),
            0x17 => self.insn(name, 4, vec![part(self, 4), vector]),
            0x20 => self.insn(name, 4, vec![vector, part(self, 1)]),
            0x22 => self.insn(if word == 8 { "pinsrq" } else { name }, word, vec![vector, self.rm(word)]),
            0xcc => self.sse(name, 16, false),
            _ => self.packed(name),
        };
        insn.operands.push(Operand::Imm(imm));
        insn.size = insn.size.max(1);
        Some(insn)
    }

    /// Instructions of AVX, and those on general registers with the same form.
    fn vector_extension(&mut self, op: u8) -> Option<Insn> {
        if op == 0x62 {
            // AVX-512 is not interpreted, but its length matters.
            let map = self.u8()? & 7;
            self.u8()?;
            self.u8()?;
            return self.unread(map);
        }
        let first = self.u8()?;
        let (map, last) = if op == 0xc5 { (1, first) } else { (first & 0x1f, self.u8()?) };
        // The bits that extend registers are written the other way round.
        let extends = if op == 0xc5 { !first >> 5 & 4 } else { !first >> 5 & 7 | last >> 4 & 8 };
        self.rex = if self.long { extends } else { extends & 8 };
        let vector = !last >> 3 & if self.long { 15 } else { 7 };
        self.extra = Some((vector, last & 4 != 0));
        self.opsize = last & 3 == 1;
        self.repeat = [Repeat::None, Repeat::None, Repeat::Rep, Repeat::Repne][usize::from(last & 3)];
        let start = self.pos;
        let known = self.extended(map);
        if known.is_none() {
            (self.pos, self.rip) = (start, false);
            return self.unread(map);
        }
        known
    }

    /// Finds the length of an instruction that is not interpreted.
    fn unread(&mut self, map: u8) -> Option<Insn> {
        let opcode = self.u8()?;
        self.modrm()?;
        if map == 3 || (map == 1 && matches!(opcode, 0x70..=0x73 | 0xc2 | 0xc4..=0xc6)) {
            self.int(1)?;
        }
        Some(self.insn("avx", 16, vec![]))
    }

    fn extended(&mut self, map: u8) -> Option<Insn> {
        let (extra, wide) = self.extra?;
        let op = self.u8()?;
        if map == 1 && op == 0x77 {
            return Some(self.insn(if wide { "vzeroall" } else { "vzeroupper" }, 16, vec![]));
        }
        let mut insn = match map {
            // Jumps, and what works on other registers, have no such form.
            1 if matches!(op, 0x10..=0x17 | 0x28..=0x2f | 0x50..=0x7f | 0xc2 | 0xc4..=0xc6 | 0xd0..=0xff) => self.after_0f(op)?,
            2 if matches!(op, 0xf2..=0xf7) => return self.general(op),
            2 => match avx_38(op, self.wide()) {
                Some((name, size)) => {
                    self.modrm()?;
                    self.sse(name, size.unwrap_or(16), false)
                }
                None => self.after_38(op)?,
            },
            3 if op == 0xf0 => return self.general(op),
            3 => match avx_3a(op) {
                Some(name) => {
                    self.modrm()?;
                    let imm = self.int(1)? & 0xff;
                    let mut insn = self.sse(name, 16, matches!(op, 0x19 | 0x39));
                    insn.operands.push(match op {
                        0x4a..=0x4c => Self::vector(imm as u8 >> 4 & if self.long { 15 } else { 7 }),
                        _ => Operand::Imm(imm),
                    });
                    insn.size = 1;
                    insn
                }
                None => self.after_3a(op)?,
            },
            _ => return None,
        };
        let vector = |o: &Operand| matches!(o, Operand::Reg(r) if r.class == RegClass::Vector);
        if matches!(insn.name, "?" | "sse4") || !insn.operands.iter().any(vector) {
            return None;
        }
        let shift = map == 1 && matches!(op, 0x71..=0x73);
        let three = shift || takes_three(insn.name, &insn.operands);
        if three {
            insn.operands.insert(usize::from(!shift), Self::vector(extra));
        }
        let name = insn.name;
        let single = (name.ends_with("ss") || name.ends_with("sd")) && !name.starts_with('p') && !name.starts_with("broadcast");
        let wide = wide && !single;
        if wide {
            let narrow = narrow(insn.name, &insn.operands);
            for (i, o) in insn.operands.iter_mut().enumerate().filter(|(i, _)| Some(*i) != narrow) {
                match o {
                    Operand::Reg(r) if r.class == RegClass::Vector => r.size = 32,
                    Operand::Mem(m) if m.size == 16 => m.size = 32,
                    Operand::Mem(m) if insn.name == "movddup" && i == 1 => m.size = 32,
                    _ => {}
                }
            }
            if let Some(Operand::Mem(m)) = narrow.and_then(|n| insn.operands.get_mut(n)) {
                match widened(insn.name) {
                    Some(size) => m.size = size * 2,
                    None if matches!(insn.name, "cvtdq2pd" | "cvtps2pd") => m.size = 16,
                    None => {}
                }
            }
        }
        insn.vex = Some(Vex { wide, three });
        Some(insn)
    }

    /// Instructions on general registers that came with AVX2.
    fn general(&mut self, op: u8) -> Option<Insn> {
        let (extra, _) = self.extra?;
        self.modrm()?;
        let size = if self.wide() { 8 } else { 4 };
        let (reg, rm, extra) = (self.gp(self.reg, size), self.rm(size), self.gp(extra, size));
        let (name, operands) = match (op, self.repeat, self.opsize) {
            (0xf0, Repeat::Repne, _) => ("rorx", vec![reg, rm, Operand::Imm(self.int(1)? & 0xff)]),
            (0xf2, Repeat::None, false) => ("andn", vec![reg, extra, rm]),
            (0xf3, Repeat::None, false) => (*["blsr", "blsmsk", "blsi"].get(usize::from(self.reg & 7).checked_sub(1)?)?, vec![extra, rm]),
            (0xf5, Repeat::None, false) => ("bzhi", vec![reg, rm, extra]),
            (0xf5, Repeat::Rep, _) => ("pext", vec![reg, extra, rm]),
            (0xf5, Repeat::Repne, _) => ("pdep", vec![reg, extra, rm]),
            (0xf6, Repeat::Repne, _) => ("mulx", vec![reg, extra, rm]),
            (0xf7, Repeat::None, false) => ("bextr", vec![reg, rm, extra]),
            (0xf7, Repeat::None, true) => ("shlx", vec![reg, rm, extra]),
            (0xf7, Repeat::Rep, _) => ("sarx", vec![reg, rm, extra]),
            (0xf7, Repeat::Repne, _) => ("shrx", vec![reg, rm, extra]),
            _ => return None,
        };
        Some(self.insn(name, size, operands))
    }

    /// Instructions that x64 dropped or replaced. `None` when the byte means
    /// the same in both.
    fn x86_only(&mut self, op: u8) -> Option<Option<Insn>> {
        let segment = |num: u8| vec![Operand::Reg(Reg { class: RegClass::Segment, num, size: 2 })];
        let size = self.size();
        // The bits of a register operand tell AVX from the old instruction.
        let register = self.peek().is_some_and(|b| b >> 6 == 3);
        Some(Some(match op {
            0x06 | 0x0e | 0x16 | 0x1e => self.insn("push", self.stack_size(), segment(op >> 3)),
            0x07 | 0x17 | 0x1f => self.insn("pop", self.stack_size(), segment(op >> 3)),
            0x27 => self.insn("daa", 1, vec![]),
            0x2f => self.insn("das", 1, vec![]),
            0x37 => self.insn("aaa", 1, vec![]),
            0x3f => self.insn("aas", 1, vec![]),
            0x40..=0x47 => self.insn("inc", size, vec![self.gp(op & 7, size)]),
            0x48..=0x4f => self.insn("dec", size, vec![self.gp(op & 7, size)]),
            0x60 => self.insn("pushad", self.stack_size(), vec![]),
            0x61 => self.insn("popad", self.stack_size(), vec![]),
            0x62 | 0xc4 | 0xc5 if !register => {
                if self.modrm().is_none() {
                    return Some(None);
                }
                let name = match op {
                    0x62 => "bound",
                    0xc4 => "les",
                    _ => "lds",
                };
                self.insn(name, size, vec![self.gp(self.reg, size), self.rm(0)])
            }
            0x63 => {
                if self.modrm().is_none() {
                    return Some(None);
                }
                self.insn("arpl", 2, vec![self.rm(2), self.gp(self.reg, 2)])
            }
            0x9a | 0xea => {
                if self.int(size).and_then(|_| self.int(2)).is_none() {
                    return Some(None);
                }
                self.insn("far", self.word(), vec![])
            }
            0xce => self.insn("into", 4, vec![]),
            0xd4 | 0xd5 => match self.int(1) {
                Some(base) => self.insn(if op == 0xd4 { "aam" } else { "aad" }, 1, vec![Operand::Imm(base)]),
                None => return Some(None),
            },
            _ => return None,
        }))
    }

    fn x87(&mut self, op: u8) -> Option<Insn> {
        self.modrm()?;
        let which = (self.reg & 7) as usize;
        let row = (op - 0xd8) as usize;
        const ARITHMETIC: [&str; 8] = ["fadd", "fmul", "fcom", "fcomp", "fsub", "fsubr", "fdiv", "fdivr"];
        let Rm::Reg(n) = self.rm else {
            const INTEGER: [&str; 8] = ["fiadd", "fimul", "ficom", "ficomp", "fisub", "fisubr", "fidiv", "fidivr"];
            let (name, size) = match row {
                0 => (ARITHMETIC[which], 4),
                4 => (ARITHMETIC[which], 8),
                2 => (INTEGER[which], 4),
                6 => (INTEGER[which], 2),
                1 => [("fld", 4), ("?", 0), ("fst", 4), ("fstp", 4), ("fldenv", 0), ("fldcw", 2), ("fnstenv", 0), ("fnstcw", 2)]
                    [which],
                3 => [("fild", 4), ("fisttp", 4), ("fist", 4), ("fistp", 4), ("?", 0), ("fld", 10), ("?", 0), ("fstp", 10)]
                    [which],
                5 => [("fld", 8), ("fisttp", 8), ("fst", 8), ("fstp", 8), ("frstor", 0), ("?", 0), ("fnsave", 0), ("fnstsw", 2)]
                    [which],
                _ => [("fild", 2), ("fisttp", 2), ("fist", 2), ("fistp", 2), ("fbld", 10), ("fild", 8), ("fbstp", 10), ("fistp", 8)]
                    [which],
            };
            return Some(self.insn(name, size, vec![self.rm(size)]));
        };
        let st = |n: u8| Operand::Reg(Reg { class: RegClass::X87, num: n & 7, size: 10 });
        let (top, other) = (st(0), st(n));
        // In rows 4 and 6 the result goes to the other register, and the two
        // directions of subtraction and division are exchanged.
        const REVERSED: [&str; 8] = ["fadd", "fmul", "fcom", "fcomp", "fsubr", "fsub", "fdivr", "fdiv"];
        const POPPING: [&str; 8] = ["faddp", "fmulp", "fcomp", "fcompp", "fsubrp", "fsubp", "fdivrp", "fdivp"];
        const CONSTANTS: [&str; 8] = ["fld1", "fldl2t", "fldl2e", "fldpi", "fldlg2", "fldln2", "fldz", "?"];
        const FUNCTIONS: [&str; 16] = [
            "f2xm1", "fyl2x", "fptan", "fpatan", "fxtract", "fprem1", "fdecstp", "fincstp", "fprem", "fyl2xp1", "fsqrt",
            "fsincos", "frndint", "fscale", "fsin", "fcos",
        ];
        let plain = |name| (name, vec![]);
        let (name, operands) = match (row, which) {
            (0, _) => (ARITHMETIC[which], vec![top, other]),
            (4, _) => (REVERSED[which], vec![other, top]),
            (6, 3) => plain("fcompp"),
            (6, _) => (POPPING[which], vec![other, top]),
            (1, 0) => ("fld", vec![other]),
            (1, 1) => ("fxch", vec![other]),
            (1, 2) => plain("fnop"),
            (1, 4) => plain(["fchs", "fabs", "?", "?", "ftst", "fxam", "?", "?"][(n & 7) as usize]),
            (1, 5) => plain(CONSTANTS[(n & 7) as usize]),
            (1, 6 | 7) => plain(FUNCTIONS[(which - 6) * 8 + (n & 7) as usize]),
            (2 | 3, 0..=3) => ("fcmov", vec![top, other]),
            (2, 5) => plain("fucompp"),
            (3, 4) => plain(match n & 7 {
                2 => "fnclex",
                3 => "fninit",
                _ => "fnop",
            }),
            (3, 5) => ("fucomi", vec![top, other]),
            (3, 6) => ("fcomi", vec![top, other]),
            (5, 0) => ("ffree", vec![other]),
            (5, 2) => ("fst", vec![other]),
            (5, 3) => ("fstp", vec![other]),
            (5, 4) => ("fucom", vec![top, other]),
            (5, 5) => ("fucomp", vec![top, other]),
            (7, 4) => ("fnstsw", vec![Operand::Reg(Reg { class: RegClass::Gp, num: RAX, size: 2 })]),
            (7, 5) => ("fucomip", vec![top, other]),
            (7, 6) => ("fcomip", vec![top, other]),
            _ => plain("x87"),
        };
        let mut insn = self.insn(name, 10, operands);
        if name == "fcmov" {
            // Below, equal, below or equal, unordered; row 3 has the opposites.
            insn.cond = Some([2, 4, 6, 10][which] | (row == 3) as u8);
        }
        Some(insn)
    }
}

fn packed_name(op: u8) -> Option<&'static str> {
    Some(match op {
        0x60 => "punpcklbw",
        0x61 => "punpcklwd",
        0x62 => "punpckldq",
        0x63 => "packsswb",
        0x64 => "pcmpgtb",
        0x65 => "pcmpgtw",
        0x66 => "pcmpgtd",
        0x67 => "packuswb",
        0x68 => "punpckhbw",
        0x69 => "punpckhwd",
        0x6a => "punpckhdq",
        0x6b => "packssdw",
        0x6c => "punpcklqdq",
        0x6d => "punpckhqdq",
        0x6f | 0x7f => "movq",
        0x74 => "pcmpeqb",
        0x75 => "pcmpeqw",
        0x76 => "pcmpeqd",
        0xd1 => "psrlw",
        0xd2 => "psrld",
        0xd3 => "psrlq",
        0xd4 => "paddq",
        0xd5 => "pmullw",
        0xd8 => "psubusb",
        0xd9 => "psubusw",
        0xda => "pminub",
        0xdb => "pand",
        0xdc => "paddusb",
        0xdd => "paddusw",
        0xde => "pmaxub",
        0xdf => "pandn",
        0xe0 => "pavgb",
        0xe1 => "psraw",
        0xe2 => "psrad",
        0xe3 => "pavgw",
        0xe4 => "pmulhuw",
        0xe5 => "pmulhw",
        0xe8 => "psubsb",
        0xe9 => "psubsw",
        0xea => "pminsw",
        0xeb => "por",
        0xec => "paddsb",
        0xed => "paddsw",
        0xee => "pmaxsw",
        0xef => "pxor",
        0xf1 => "psllw",
        0xf2 => "pslld",
        0xf3 => "psllq",
        0xf4 => "pmuludq",
        0xf5 => "pmaddwd",
        0xf6 => "psadbw",
        0xf7 => "maskmovdqu",
        0xf8 => "psubb",
        0xf9 => "psubw",
        0xfa => "psubd",
        0xfb => "psubq",
        0xfc => "paddb",
        0xfd => "paddw",
        0xfe => "paddd",
        _ => return None,
    })
}
