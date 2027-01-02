//! What is known about how each function is called.

use super::ir::*;
use super::recent::UPPER;
use crate::ctype::{CType, Prototype};
use crate::image::{Abi, Held, Image, Received, Returned};
use crate::objects::{is_variant, VARIANT_SIZE};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Place {
    /// A register location, see `ir::LOCATIONS`.
    Register(usize),
    /// Position on the stack, counted in slots of one address after the return address.
    Stack(usize),
    /// Not a place: the address where the caller wants the result that is in
    /// this register. The C has it after the parameters.
    Result(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Returns {
    Nothing,
    Int(u8),
    Float(u8),
    /// Not decided yet.
    Unknown,
}

#[derive(Debug, Clone, Default)]
pub struct Signature {
    pub params: Vec<Param>,
    pub returns: Option<Returns>,
    pub variadic: bool,
    /// Results after the first one, once they are decided, when the convention
    /// has several.
    pub more: Option<Vec<Extra>>,
    /// Declared types, for library functions and functions with a fixed role.
    pub prototype: Option<Prototype>,
}

/// A result after the first one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Extra {
    pub register: usize,
    pub size: u8,
}

impl Extra {
    pub fn float(self) -> bool {
        self.register >= VECTOR
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub place: Place,
    pub size: u8,
    pub float: bool,
    /// Bytes the function accesses through this pointer, when all are known.
    pub extent: Option<u64>,
    /// The function moves along this pointer, so it leads to an array.
    pub walked: bool,
}

pub fn int_registers(abi: Abi) -> &'static [usize] {
    match abi {
        Abi::SysV => &[7, 6, 2, 1, 8, 9],
        Abi::Win64 => &[1, 2, 8, 9],
        // Registers 0 to 7. Location 4 is the stack pointer everywhere.
        Abi::Arm64 | Abi::WinArm64 => &[0, 1, 2, 3, 31, 5, 6, 7],
        // Only `fastcall` and `thiscall` functions, and those that a compiler
        // only calls from the same file, use registers.
        Abi::X86 => &[0, 2, 1],
        Abi::Own(c) => c.general,
    }
}

/// Register with an address that comes before the parameters: the place of a
/// large result, or the variables of the function around this one.
pub fn result_address(abi: Abi) -> Option<usize> {
    match abi {
        Abi::Own(c) => Some(c.outer),
        _ => abi.is_arm64().then_some(8),
    }
}

/// Registers that can hold results, for conventions with several of them.
pub fn result_registers(image: &Image) -> Vec<usize> {
    /// Functions with more are not worth looking at every call.
    const FLOATS: usize = 4;
    if let Some(second) = image.second_result() {
        // Structures of floating point numbers, or of both kinds on x64.
        let floats = if !image.told.rare_pairs { 0 } else if image.abi.is_arm64() { 4 } else { 2 };
        return [0, second].into_iter().chain(VECTOR..VECTOR + floats).collect();
    }
    image.abi.own().map_or(Vec::new(), |c| c.general.iter().copied().chain((VECTOR..VECTOR + c.floats).take(FLOATS)).collect())
}

pub fn float_registers(abi: Abi) -> std::ops::Range<usize> {
    match abi {
        Abi::SysV | Abi::Arm64 | Abi::WinArm64 => VECTOR..VECTOR + 8,
        Abi::Win64 => VECTOR..VECTOR + 4,
        Abi::X86 => VECTOR..VECTOR + 3,
        Abi::Own(c) => VECTOR..VECTOR + c.floats,
    }
}

/// Registers a call may change.
pub fn clobbered(abi: Abi) -> Vec<usize> {
    if let Abi::Own(c) = abi {
        let vectors = 32;
        let all = (0..VECTOR + vectors).chain(VECTOR_HIGH..VECTOR_HIGH + vectors).chain([FLAGS]);
        // There are 16 general registers on x64.
        return all.filter(|r| !c.kept.contains(r) && (c.arm64 || !(16..VECTOR).contains(r))).collect();
    }
    let mut out: Vec<usize> = match abi {
        Abi::SysV => vec![0, 1, 2, 6, 7, 8, 9, 10, 11],
        Abi::Win64 => vec![0, 1, 2, 8, 9, 10, 11],
        Abi::X86 => vec![0, 1, 2],
        Abi::Own(_) => Vec::new(),
        Abi::Arm64 | Abi::WinArm64 => (0..=18).filter(|&r| r != 4).chain([30, 31]).collect(),
    };
    let vectors = match abi {
        Abi::SysV => 16,
        Abi::Win64 => 6,
        Abi::X86 => 8,
        Abi::Own(_) => 0,
        Abi::Arm64 | Abi::WinArm64 => 32,
    };
    // Functions keep the lower half of registers 8 to 15 on ARM64.
    let kept = |r: &usize| abi.is_arm64() && (VECTOR + 8..VECTOR + 16).contains(r);
    out.extend((0..vectors).flat_map(|n| [VECTOR + n, VECTOR_HIGH + n]).filter(|r| !kept(r)));
    // No function keeps the upper half of the registers of 32 bytes.
    if !abi.is_arm64() {
        let count = if abi == Abi::X86 { 8 } else { 16 };
        out.extend((0..count).map(|n| n + UPPER).flat_map(|n| [VECTOR + n, VECTOR_HIGH + n]));
    }
    out.push(FLAGS);
    out
}

/// Assigns parameter places in order, from the size of each and whether it is
/// floating point.
pub fn places(abi: Abi, kinds: &[(u8, bool)]) -> Vec<Place> {
    let (mut ints, mut vectors, mut stack) = (0, 0, 0);
    let mut out = Vec::new();
    for (i, &(size, float)) in kinds.iter().enumerate() {
        out.push(match abi {
            Abi::Win64 if i < 4 => Place::Register(if float { VECTOR + i } else { int_registers(abi)[i] }),
            Abi::Win64 => Place::Stack(i),
            Abi::SysV | Abi::Arm64 | Abi::WinArm64 if float && vectors < 8 => {
                vectors += 1;
                Place::Register(VECTOR + vectors - 1)
            }
            Abi::SysV | Abi::Arm64 | Abi::WinArm64 if !float && ints < int_registers(abi).len() => {
                ints += 1;
                Place::Register(int_registers(abi)[ints - 1])
            }
            Abi::Own(c) if float && vectors < c.floats => {
                vectors += 1;
                Place::Register(VECTOR + vectors - 1)
            }
            Abi::Own(c) if !float && ints < c.general.len() => {
                ints += 1;
                Place::Register(c.general[ints - 1])
            }
            Abi::X86 => {
                stack += usize::from(size.max(1).div_ceil(4));
                Place::Stack(stack - usize::from(size.max(1).div_ceil(4)))
            }
            Abi::SysV | Abi::Arm64 | Abi::WinArm64 | Abi::Own(_) => {
                stack += 1;
                Place::Stack(stack - 1)
            }
        });
    }
    out
}

/// The first of the numbers for results that are not in registers.
const ON_STACK: usize = 16;

/// Results that a function leaves on the stack: the first one, and the others.
/// Those have a number in place of a register.
pub fn stacked(results: &[Returned]) -> (Returns, Vec<Extra>) {
    let first = results.first().map_or(Returns::Nothing, |r| if r.float { Returns::Float(r.size) } else { Returns::Int(r.size) });
    // Places are few enough for numbers to stay in their range.
    let number = |n: usize, r: &Returned| if r.float { VECTOR + n } else { ON_STACK + n };
    let others = results.iter().take(MOST_STACKED).enumerate().skip(1);
    (first, others.map(|(n, r)| Extra { register: number(n, r), size: r.size }).collect())
}

/// Results on the stack that are followed.
pub const MOST_STACKED: usize = 12;

impl Signature {
    /// What the tables of the program say about the parameters of a function.
    pub fn from_tables(params: &[Received], abi: Abi) -> Signature {
        let one = |p: &Received| {
            let (place, float) = match p.place {
                Held::General(n) => (Place::Register(*int_registers(abi).get(n)?), false),
                Held::Float(n) => (Place::Register(float_registers(abi).nth(n)?), true),
                Held::Stack(n) => (Place::Stack(n), false),
            };
            Some(Param { place, size: p.size, float, extent: None, walked: false })
        };
        Signature { params: params.iter().filter_map(one).collect(), ..Signature::default() }
    }

    pub fn from_prototype(p: Prototype, abi: Abi) -> Signature {
        let word = abi.word();
        // The four words of a variant can be on the stack.
        let size = |t: &CType| match t {
            _ if abi == Abi::X86 && is_variant(t) => VARIANT_SIZE,
            // One whose type nothing tells.
            CType::Void => word,
            _ => t.size(word),
        };
        let kinds: Vec<(u8, bool)> = p.params.iter().map(|t| (size(t), t.is_float())).collect();
        let params = places(abi, &kinds)
            .into_iter()
            .zip(&p.params)
            .map(|(place, t)| Param { place, size: size(t).max(1), float: t.is_float(), extent: None, walked: false })
            .collect();
        let returns = Some(match &p.result {
            CType::Void => Returns::Nothing,
            CType::Float(s) => Returns::Float(*s),
            t => Returns::Int(t.size(word)),
        });
        Signature { params, returns, variadic: p.variadic, more: None, prototype: Some(p) }
    }
}

impl Signature {
    /// Sets the results that the tables of the program put on the stack.
    pub fn set_stacked(&mut self, image: &Image, addr: u64) {
        if image.told.returned.is_empty() {
            return;
        }
        let (first, others) = stacked(image.told.returned.get(&addr).map_or(&[], |r| r));
        // A declaration only gives the first one.
        if self.prototype.is_none() {
            self.returns = Some(first);
        }
        self.more = Some(others);
    }
}

/// The first registers of `fastcall` functions on x86.
const FAST: [usize; 2] = [1, 2];

impl Signature {
    /// Moves the first parameters to registers, and the others up on the stack.
    pub fn start_in_registers(&mut self, count: usize) {
        for (i, p) in self.params.iter_mut().enumerate() {
            p.place = match (FAST.get(i).filter(|_| i < count), p.place) {
                (Some(r), _) => Place::Register(*r),
                (None, Place::Stack(n)) => Place::Stack(n - count.min(n)),
                (None, place) => place,
            };
        }
    }
}

impl Signature {
    /// Places that the parameters take on the stack of x86.
    pub fn slots(&self) -> usize {
        self.params.iter().filter(|p| matches!(p.place, Place::Stack(_))).map(|p| usize::from(p.size.div_ceil(4))).sum()
    }

    /// Gives a register of its own to the address of the result, which is one of
    /// the parameters.
    pub fn receive_result(&mut self, at: usize, register: usize, abi: Abi) {
        let kinds = |list: &[Param]| list.iter().map(|p| (p.size, p.float)).collect::<Vec<_>>();
        let mut others = self.params.clone();
        others.remove(at);
        let mut places = places(abi, &kinds(&others));
        places.insert(at, Place::Register(register));
        self.params.iter_mut().zip(places).for_each(|(p, place)| p.place = place);
    }
}

/// Moves declared parameters of x86 to the registers that the code reads:
/// declarations do not say which convention a compiler chose.
pub fn use_registers(params: &mut [Param], seen: &[Param]) {
    let reads = |r: usize| seen.iter().any(|p| p.place == Place::Register(r));
    let slots = |list: &[Param]| list.iter().map(|p| usize::from(p.size.div_ceil(4))).sum::<usize>();
    let on_stack = |p: &&Param| matches!(p.place, Place::Stack(_));
    // `fastcall` starts with ecx, functions called from one file with eax.
    let order: &[usize] = if reads(1) && !reads(0) { &[1, 2] } else { int_registers(Abi::X86) };
    let ints = order.iter().rposition(|&r| reads(r)).map_or(0, |i| i + 1);
    let vectors = float_registers(Abi::X86).rposition(reads).map_or(0, |i| i + 1);
    // Registers saved for another reason look like parameters.
    let all = slots(params);
    if ints + vectors == 0 || slots(&seen.iter().filter(on_stack).cloned().collect::<Vec<_>>()) >= all {
        return;
    }
    let mut ints = order[..ints].iter().copied();
    let mut vectors = float_registers(Abi::X86).take(vectors);
    let mut slot = 0;
    for p in params {
        let register = if p.float { vectors.next() } else { Some(()).filter(|_| p.size <= 4).and_then(|_| ints.next()) };
        p.place = register.map_or(Place::Stack(slot), Place::Register);
        if register.is_none() {
            slot += usize::from(p.size.div_ceil(4));
        }
    }
}

/// Types of the values consumed by a `printf` or `scanf` format.
/// Returns `None` when the format uses something unusual.
pub fn format_arguments(format: &str, scan: bool, abi: Abi) -> Option<Vec<CType>> {
    let mut out = Vec::new();
    let mut chars = format.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '%' {
            continue;
        }
        let mut skip = false;
        let mut long = 0;
        loop {
            let c = chars.next()?;
            match c {
                '%' => break,
                '*' if scan => skip = true,
                '*' => out.push(CType::Int(4, true)),
                '-' | '+' | ' ' | '#' | '.' | '0'..='9' | '\'' => {}
                'l' => long += 1,
                'z' | 't' if abi.word() == 4 => long = 0,
                'z' | 'j' | 't' => long = 2,
                'h' => long -= 1,
                'I' => {
                    // Windows writes 64-bit sizes as %I64d.
                    let digits: String = [chars.next()?, chars.next()?].iter().collect();
                    long = if digits == "64" { 2 } else { 0 };
                }
                'd' | 'i' | 'u' | 'x' | 'X' | 'o' => {
                    let signed = matches!(c, 'd' | 'i');
                    let size = match (long, scan) {
                        (1, _) => abi.long(),
                        (l, _) if l > 1 => 8,
                        (-1, true) => 2,
                        (-2, true) => 1,
                        _ => 4,
                    };
                    out.push(CType::Int(size, signed));
                    break;
                }
                'c' => {
                    out.push(if scan { CType::Char } else { CType::Int(4, true) });
                    break;
                }
                's' => {
                    out.push(CType::Char.pointer());
                    break;
                }
                'p' => {
                    out.push(CType::Void.pointer());
                    break;
                }
                'f' | 'F' | 'e' | 'E' | 'g' | 'G' | 'a' | 'A' => {
                    out.push(CType::Float(if scan && long == 0 { 4 } else { 8 }));
                    break;
                }
                '[' if scan => {
                    chars.next()?;
                    chars.by_ref().find(|&c| c == ']')?;
                    out.push(CType::Char.pointer());
                    break;
                }
                _ => return None,
            }
        }
        if skip {
            out.pop();
        }
    }
    if scan {
        // `scanf` receives addresses. Strings are already addresses.
        for t in &mut out {
            if !t.is_pointer() {
                *t = std::mem::replace(t, CType::Void).pointer();
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_and_linux_parameter_registers() {
        let mixed = [(4, false), (8, true), (4, false)];
        let r = |p: Place| matches!(p, Place::Register(_)).then_some(p);
        assert_eq!(places(Abi::SysV, &mixed), [7, VECTOR, 6].map(Place::Register));
        assert_eq!(places(Abi::Win64, &mixed), [1, VECTOR + 1, 8].map(Place::Register));
        assert_eq!(places(Abi::X86, &mixed), [0, 1, 3].map(Place::Stack));
        assert_eq!(places(Abi::Arm64, &mixed), [0, VECTOR, 1].map(Place::Register));
        assert_eq!(places(Abi::Arm64, &[(8, false); 9])[8], Place::Stack(0));
        assert!(r(places(Abi::Win64, &[(8, false); 5])[4]).is_none());
    }

    #[test]
    fn formats() {
        let types = format_arguments("%d%% %-5s %.2f %ld\n", false, Abi::SysV).unwrap();
        assert_eq!(types, [CType::Int(4, true), CType::Char.pointer(), CType::Float(8), CType::Int(8, true)]);
        assert_eq!(format_arguments("%d", true, Abi::SysV).unwrap(), [CType::Int(4, true).pointer()]);
        assert!(format_arguments("%", false, Abi::SysV).is_none());
        let sizes = |abi| format_arguments("%ld %zu %lld", false, abi).unwrap().iter().map(|t| t.size(8)).collect::<Vec<_>>();
        assert_eq!(sizes(Abi::SysV), [8, 8, 8]);
        assert_eq!(sizes(Abi::Win64), [4, 8, 8]);
        assert_eq!(sizes(Abi::X86), [4, 4, 8]);
        assert_eq!(sizes(Abi::Arm64), [8, 8, 8]);
        assert_eq!(sizes(Abi::WinArm64), [4, 8, 8]);
    }
}
