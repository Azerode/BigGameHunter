//! The C language pack.

use super::*;
use crate::arm64::{self, Addresses, Op};
use crate::ctype::parse_prototype;
use crate::image::{Abi, Format};
use crate::model::Function;
use crate::symbols::LibraryType;
use crate::x64::{Insn, Mem, Operand, RegClass, RAX, RCX, RDI, RDX, RSP};
use std::collections::{BTreeSet, HashMap};
use std::sync::OnceLock;

pub mod constants;
mod structures;

pub struct CPack;

/// Standard library and system functions, grouped by header.
const LIBRARY: &str = include_str!("library.txt");

/// The other functions of Windows, written by `tools/windows.py`.
const WINDOWS: &str = include_str!("windows.txt");

/// The other functions of Linux, and the structures that they receive, written
/// by `tools/linux.py`.
const LINUX: &str = include_str!("linux.txt");

/// Header and declaration of functions, by name.
type Declarations = HashMap<&'static str, (&'static str, &'static str)>;

fn library() -> &'static Declarations {
    static TABLE: OnceLock<Declarations> = OnceLock::new();
    TABLE.get_or_init(|| declarations(LIBRARY))
}

fn windows() -> &'static Declarations {
    static TABLE: OnceLock<Declarations> = OnceLock::new();
    TABLE.get_or_init(|| declarations(WINDOWS))
}

fn linux() -> &'static Declarations {
    static TABLE: OnceLock<Declarations> = OnceLock::new();
    TABLE.get_or_init(|| declarations(LINUX))
}

fn declarations(text: &'static str) -> Declarations {
    let mut out = HashMap::new();
    let mut header = "";
    for line in text.lines().filter(|l| !l.is_empty() && !l.starts_with(['=', '|', '+'])) {
        if let Some(name) = line.strip_prefix("# ") {
            header = name;
            continue;
        }
        let head = line.split('(').next().unwrap_or_default();
        if let Some(name) = head.rsplit([' ', '*']).next() {
            out.insert(name, (header, line));
        }
    }
    out
}

const NEVER_RETURN: &[&str] = &[
    "exit", "_exit", "_Exit", "abort", "quick_exit", "__assert_fail", "_assert", "__stack_chk_fail", "__stack_chk_fail_local", "longjmp",
    "ExitProcess", "RpcRaiseException", "RtlRaiseStatus", "__libc_start_main", "_cexit_and_exit", "err", "errx",
];

/// Names added by GCC, Clang, glibc and MinGW start-up code.
const RUNTIME: &[&str] = &[
    "_start", "_init", "__gcc_register_frame", "__gcc_deregister_frame", "register_frame_ctor", "__tlregdtor",
    "mingw_get_invalid_parameter_handler", "mingw_set_invalid_parameter_handler", "_fini", "deregister_tm_clones", "register_tm_clones", "__do_global_dtors_aux",
    "frame_dummy", "call_weak_fn", "__libc_csu_init", "__libc_csu_fini", "_dl_relocate_static_pie", "mainCRTStartup",
    "WinMainCRTStartup", "__main", "atexit", "__do_global_dtors", "__do_global_ctors", "pre_c_init",
    "pre_cpp_init", "_setargv", "_matherr", "_fpreset", "fpreset", "__report_error", "mark_section_writable",
    "__security_init_cookie", "_decode_pointer", "_encode_pointer", "safe_flush", "TlsCallback",
    "DllEntryPoint", "DllMainCRTStartup", "printf", "fprintf", "sprintf", "snprintf", "vprintf", "vfprintf",
    "vsnprintf", "scanf", "sscanf", "fscanf", "_get_output_format", "_set_output_format", "wcsnlen", "strnlen",
    "_FindPESection", "_FindPESectionByName", "_FindPESectionExec", "_GetPEImageBase", "_IsNonwritableInCurrentImage",
    "_ValidateImageBase", "_gnu_exception_handler", "_pei386_runtime_relocator", "my_lconv_init", "_lock_file",
    "_unlock_file", "fesetenv", "wcrtomb", "mbrtowc", "wcsrtombs", "mbsrtowcs", "mbrlen", "sqrt", "pow", "fabs",
    "_initialize_onexit_table", "_register_onexit_function", "_execute_onexit_table", "_amsg_exit", "_onexit",
    "mingw_onexit", "__wgetmainargs", "exit", "abort", "at_quick_exit", "tzset", "_tzset", "duplicate_ppstrings", "_configthreadlocale", "_get_invalid_parameter_handler",
    "_set_invalid_parameter_handler", "_exit", "__chkstk", "___chkstk_ms", "__chkstk_ms",
    "__divdi3", "__udivdi3", "__moddi3", "__umoddi3", "__udivmoddi4", "__divmoddi4", "__stack_chk_fail_local",
    "setlocale_codepage_hack", "init_codepage_func", "msvcrt___lc_codepage_func",
    "rvOK", "sulp", "bigcomp", "decrease_scientific", "__strtold", "__strtodg", "optimize_alloc", "release_ptrs", "resize_wbuf", "cleanup_return", "in_ch", "back_ch", "__strtof", "get_va_nth", "strtod", "strtof", "log", "exp",
];

const RUNTIME_PREFIXES: &[&str] = &[
    "_RTC_", "__security_", "__scrt_", "__vcrt_", "__GSHandler", "__isa_available", "_DllMainCRTStartup", "dllmain_", "__mingw", "_mingw", "__gdtoa", "__pformat", "__tmainCRT", "__dyn_tls", "__w64", "__acrt", "__set_", "__p_",
    "__write_memory", "__setusermatherr", "__getmainargs", "__iob", "__b2d", "__d2b", "__Balloc", "__Bfree",
    "__mult", "__multadd", "__i2b", "__pow5mult", "__lshift", "__cmp_D2A", "__diff", "__lo0bits", "__trailz",
    "__rshift", "__quorem", "__freedtoa", "__nrv_alloc", "__rv_alloc", "__strcp", "__s2b", "__ratio", "__match",
    "__copybits", "__any_on", "__increment", "__decrement", "__set_ones", "__ULtod", "__gethex", "__hexnan",
    "__hexdig", "__sum_D2A", "__ulp", "__tens", "__isnan", "__fpclassify", "__mbrtowc", "__wcrtomb", "__lc_",
    "__ms_", "___", "dtoa_", "gnu_exception", "__C_specific", "__daemon", "__FrameHandler", "__stdio_common",
    "_guard_", "_dyn_tls", "tls_", "__do_", "__cxa", "__gmon",
];

/// Windows start-up code of MinGW and Visual C++ ends with
/// `result = main(argc, argv, envp)`, near the entry point.
fn windows_start(program: &Program, entry: u64) -> Vec<(u64, String)> {
    if program.image.library {
        return Vec::new();
    }
    let mut level = vec![entry];
    for _ in 0..3 {
        for f in level.iter().filter_map(|a| program.functions.get(a)) {
            let main = match program.image.abi {
                Abi::X86 => main_call_x86(f),
                Abi::WinArm64 => main_call_arm64(f),
                _ => main_call(f),
            };
            if let Some(main) = main.filter(|m| program.functions.get(m).is_some_and(|f| f.forwards.is_none())) {
                let mut out = vec![(entry, "mainCRTStartup".to_string()), (main, "main".to_string())];
                if f.addr != entry {
                    out.push((f.addr, "__tmainCRTStartup".to_string()));
                }
                return out;
            }
        }
        level = level.iter().filter_map(|a| program.functions.get(a)).flat_map(|f| f.calls()).collect();
    }
    Vec::new()
}

/// Last value pushed by glibc start-up code before it calls __libc_start_main.
fn pushed_main(program: &Program, start: &Function) -> Option<u64> {
    let image = &program.image;
    // Static programs have no table that tells where it is, but this code
    // computes it: call; add ebx, distance
    let code: Vec<&Insn> = start.instructions().collect();
    let computed = code.windows(2).find_map(|w| match (w[0].name, w[1].name, &w[1].operands[..]) {
        ("call", "add", [Operand::Reg(_), Operand::Imm(v)]) => Some(w[1].addr.wrapping_add(*v as u64) & 0xffff_ffff),
        _ => None,
    });
    let from_got = |m: &Mem| match m.base {
        Some(_) => computed.or(image.got).map(|g| g.wrapping_add(m.disp as u64) & 0xffff_ffff),
        None => Some(m.disp as u64),
    };
    let mut loaded = None;
    let mut pushed = None;
    for insn in code {
        match (insn.name, &insn.operands[..]) {
            ("lea", [_, Operand::Mem(m)]) => loaded = from_got(m),
            ("mov", [Operand::Reg(_), Operand::Imm(v)]) => loaded = Some(*v as u64),
            ("push", [Operand::Reg(_)]) => pushed = loaded.take(),
            ("push", [Operand::Imm(v)]) => pushed = Some(*v as u64),
            ("push", [Operand::Mem(m)]) => pushed = from_got(m).and_then(|a| image.read_uint(a, 4)),
            _ => {}
        }
    }
    let main = pushed.filter(|&a| image.is_code(a))?;
    // It may only jump to the real one.
    let first = program.decode(main)?;
    Some(if first.name == "jmp" { first.target().unwrap_or(main) } else { main })
}

/// Functions that compilers add to every program for Linux, which run before and
/// after its own code.
fn linux_support(program: &Program) -> Vec<(u64, String)> {
    let image = &program.image;
    let section = |name: &str| image.sections.iter().find(|s| s.name == name).map(|s| s.addr);
    let first = |list: &str| image.read_uint(section(list)?, image.abi.word().into()).filter(|&a| image.is_code(a));
    let mut out: Vec<(u64, &str)> = Vec::new();
    out.extend(section(".init").map(|a| (a, "_init")));
    out.extend(section(".fini").map(|a| (a, "_fini")));
    if let Some((addr, f)) = first(".fini_array").and_then(|a| Some((a, program.functions.get(&a)?))) {
        // It starts with a check that it did not run already.
        let checks = |i: &&Insn| match (i.word, &i.operands[..]) {
            (0, [Operand::Mem(m), Operand::Imm(0)]) => i.name == "cmp" && m.size == 1,
            (0, _) => false,
            (word, _) => matches!(arm64::decode(word, i.addr), arm64::Op::Access(a) if a.load && a.size == 1),
        };
        if f.instructions().take(8).any(|i| checks(&i)) {
            out.push((addr, "__do_global_dtors_aux"));
            // Its counterpart only jumps to another one. Constructors with a
            // priority can come before it.
            let word = u64::from(image.abi.word());
            let list = section(".init_array").into_iter().flat_map(|s| (0..3).map(move |i| s + i * word));
            let places = list.filter_map(|at| image.read_uint(at, word)).filter(|&a| image.is_code(a));
            let jumps = |a: &u64| {
                let mut code = program.functions.get(a).into_iter().flat_map(|f| f.code.range(*a..)).map(|i| i.1.name);
                code.find(|n| !matches!(*n, "endbr64" | "endbr32" | "nop")) == Some("jmp")
            };
            out.extend(places.filter(jumps).take(1).map(|a| (a, "frame_dummy")));
            let calls = f.instructions().filter(|i| i.name == "call").filter_map(Insn::target);
            let own = calls.filter(|t| program.functions.get(t).is_some_and(|f| f.forwards.is_none()));
            out.extend(own.take(1).map(|a| (a, "deregister_tm_clones")));
        }
    }
    out.into_iter().map(|(a, name)| (a, name.to_string())).collect()
}

/// A call with three arguments that were all read from memory.
fn main_call_x86(f: &Function) -> Option<u64> {
    let mut loaded: Vec<u8> = Vec::new();
    let mut slots: Vec<i64> = Vec::new();
    let mut depth = 0;
    for insn in f.instructions() {
        let read = |o: &Operand| match o {
            Operand::Reg(r) => loaded.contains(&r.num),
            Operand::Mem(_) => true,
            _ => false,
        };
        match (insn.name, &insn.operands[..]) {
            ("call", _) => {
                slots.sort_unstable();
                if slots == [depth, depth + 4, depth + 8] {
                    if let Some(target) = insn.target() {
                        return Some(target);
                    }
                }
                slots.clear();
                // `__p___argv` and others return the address of the value.
                loaded.retain(|r| *r != RAX);
            }
            ("push", [o]) => {
                depth -= 4;
                if read(o) {
                    slots.push(depth);
                }
            }
            ("mov", [Operand::Mem(m), o]) if m.base == Some(RSP) && m.index.is_none() => {
                slots.retain(|s| *s != depth + m.disp);
                if read(o) {
                    slots.push(depth + m.disp);
                }
            }
            ("mov", [Operand::Reg(r), o]) => {
                let read = read(o);
                loaded.retain(|x| *x != r.num);
                if read {
                    loaded.push(r.num);
                }
            }
            ("add", [Operand::Reg(r), Operand::Imm(n)]) if r.num == RSP => depth += n,
            _ => {}
        }
    }
    None
}

/// First argument that glibc start-up code for ARM64 gives to __libc_start_main.
fn first_argument_arm64(program: &Program, start: &Function) -> Option<u64> {
    let image = &program.image;
    let mut known = Addresses::default();
    for i in start.instructions().take_while(|i| i.name != "call") {
        known.step(&arm64::decode(i.word, i.addr), &|a| image.read_uint(a, 8));
    }
    let main = known.get(0).filter(|&a| image.is_code(a))?;
    // It may only jump to the real one.
    let mut code = (0..2).filter_map(|i| program.decode(main + i * 4)).skip_while(|i| matches!(i.name, "endbr64" | "nop"));
    Some(code.next().filter(|i| i.name == "jmp").and_then(|i| i.target()).unwrap_or(main))
}

/// A call with a 32-bit number and two pointers, all loaded just before.
fn main_call_arm64(f: &Function) -> Option<u64> {
    let mut sizes = [0; 32];
    for i in f.instructions() {
        if i.name == "call" {
            if let (Some(target), [4, 8, 8, 0]) = (i.target(), &sizes[..4]) {
                return Some(target);
            }
            sizes = [0; 32];
            continue;
        }
        let op = arm64::decode(i.word, i.addr);
        let size = match op {
            Op::Access(a) if a.load => a.size,
            Op::Logic { n: arm64::LAST, size, .. } => size,
            _ => 0,
        };
        arm64::written(&op).into_iter().for_each(|r| sizes[usize::from(r)] = size);
    }
    None
}

/// A call with a 32-bit number and two pointers, all loaded just before.
fn main_call(f: &Function) -> Option<u64> {
    const R8: u8 = 8;
    const R9: u8 = 9;
    let mut arguments: Vec<(u8, u8)> = Vec::new();
    for insn in f.instructions() {
        if insn.name == "call" {
            arguments.sort_unstable();
            arguments.dedup();
            if arguments == [(RCX, 4), (RDX, 8), (R8, 8)] {
                if let Some(target) = insn.target() {
                    return Some(target);
                }
            }
            arguments.clear();
        } else if let Some(Operand::Reg(r)) = insn.operands.first() {
            if r.class == RegClass::Gp && [RCX, RDX, R8, R9].contains(&r.num) && !matches!(insn.name, "cmp" | "test") {
                let loaded = insn.name == "mov" && !matches!(insn.operands.get(1), Some(Operand::Imm(_)));
                arguments.retain(|a| a.0 != r.num);
                arguments.push((r.num, if loaded { r.size } else { 0 }));
            }
        }
    }
    None
}

impl CPack {
    fn declaration(&self, name: &str) -> Option<(&'static str, &'static str)> {
        library().get(name).copied()
    }

    /// The same, with the functions that only the system of the program has.
    fn system_declaration(&self, name: &str, image: &Image) -> Option<(&'static str, &'static str)> {
        self.declaration(name).or_else(|| if image.format == Format::Pe { windows() } else { linux() }.get(name).copied())
    }
}

/// Structures of `windows.h` that often appear in symbols.
fn is_windows_type(name: &str) -> bool {
    let Some(name) = name.strip_prefix("struct ").or_else(|| name.strip_prefix("union ")) else { return false };
    let handle = name.strip_suffix("__").is_some_and(|n| n.starts_with('H') && n.bytes().all(|b| b.is_ascii_uppercase()));
    handle || WINDOWS_TYPES.contains(&name) || name.starts_with("_IMAGE_") && !name.contains("__")
}

const WINDOWS_TYPES: &[&str] = &[
    "_CONTEXT", "_CRITICAL_SECTION", "_EXCEPTION_POINTERS", "_EXCEPTION_RECORD", "_EXCEPTION_REGISTRATION_RECORD",
    "_FILETIME", "_FLOATING_SAVE_AREA", "_GUID", "_LARGE_INTEGER", "_LIST_ENTRY", "_LUID", "_M128A", "_MEMORYSTATUS",
    "_MEMORY_BASIC_INFORMATION", "_NT_TIB", "_OSVERSIONINFOA", "_OSVERSIONINFOW", "_OVERLAPPED",
    "_PROCESS_INFORMATION", "_RTL_CRITICAL_SECTION", "_RTL_CRITICAL_SECTION_DEBUG", "_RUNTIME_FUNCTION",
    "_SECURITY_ATTRIBUTES", "_SINGLE_LIST_ENTRY", "_SLIST_ENTRY", "_SLIST_HEADER", "_STARTUPINFOA", "_STARTUPINFOW",
    "_SYSTEMTIME", "_SYSTEM_INFO", "_ULARGE_INTEGER", "_WIN32_FIND_DATAA", "_WIN32_FIND_DATAW", "_XSAVE_FORMAT",
    "tagBITMAPINFO", "tagBITMAPINFOHEADER", "tagMSG", "tagPAINTSTRUCT", "tagPOINT", "tagRECT", "tagRGBQUAD", "tagSIZE",
    "tagWNDCLASSA", "tagWNDCLASSEXA", "tagWNDCLASSEXW", "tagWNDCLASSW",
];

/// Whether code is the function of Microsoft compilers that checks that nothing
/// wrote over the return address: it compares its argument with a global
/// variable, and then returns or stops the program.
fn compares_cookie(code: &[u8], x86: bool) -> bool {
    // cmp ecx, [cookie]  or  cmp rcx, [cookie]
    let compare: &[u8] = if x86 { &[0x3b, 0x0d] } else { &[0x48, 0x3b, 0x0d] };
    let Some(rest) = code.strip_prefix(compare).and_then(|c| c.get(4..)) else { return false };
    // Newer versions put a prefix before the jump and the return.
    let rest = rest.strip_prefix(&[0xf2]).unwrap_or(rest);
    let after = match rest {
        [0x75, _, after @ ..] => after,
        _ => return false,
    };
    match x86 {
        true => matches!(after, [0xc3, ..] | [0xf2 | 0xf3, 0xc3, ..]),
        // rol rcx, 16; test cx, 0xffff
        false => after.starts_with(&[0x48, 0xc1, 0xc1, 0x10, 0x66, 0xf7, 0xc1, 0xff, 0xff]),
    }
}

impl LanguagePack for CPack {
    fn manifest(&self) -> Manifest {
        Manifest {
            name: "C",
            version: "0.1.0",
            contract: CONTRACT,
            architectures: &["x86", "x64", "ARM64"],
            systems: &["Windows", "Linux"],
        }
    }

    /// Programs in C can use libraries whose names are encoded.
    fn readable(&self, symbol: &str) -> Option<(String, String)> {
        super::cpp::CppPack.readable(symbol)
    }

    fn detect(&self, image: &Image) -> Detection {
        // C is the common base of native code, so it is always a fallback.
        let mut score = 30;
        let mut evidence = vec!["native code without markers of another language".to_string()];
        let libraries = ["libc.so", "msvcrt.dll", "ucrtbase.dll", "api-ms-win-crt", "vcruntime"];
        let found = image
            .libraries
            .iter()
            .find(|l| libraries.iter().any(|known| l.to_lowercase().starts_with(known)));
        if let Some(library) = found {
            score += 30;
            evidence.push(format!("uses the C library {library}"));
        }
        let known = image.imports.values().filter(|i| self.declaration(&i.name).is_some()).count();
        if known > 0 {
            score += 20;
            evidence.push(format!("calls {known} standard C functions"));
        }
        Detection { score, evidence }
    }

    fn prepare(&self, image: &mut Image) {
        // Small structures. Windows gives them by their address, except on ARM64.
        image.told.pairs = image.format == Format::Elf || image.abi == Abi::WinArm64;
        image.told.rare_pairs = image.told.pairs;
    }

    fn prototype(&self, name: &str, image: &Image) -> Option<Prototype> {
        // MinGW wraps the printf family in functions with a prefix.
        let plain = name.strip_prefix("__mingw_").unwrap_or(name);
        let hardened = self.unchecked(plain);
        let plain = hardened.map_or(plain, |u| u.0);
        let (_, text) = self.system_declaration(plain, image)?;
        // Characters of 32-bit Windows programs have two bytes, unlike those of Linux.
        let short = image.format == Format::Pe && image.abi == Abi::X86;
        let text = if short { text.replace("wchar_t", "unsigned short") } else { text.to_string() };
        let mut p = parse_prototype(&text, image.abi)?;
        p.name = plain.to_string();
        constants::apply(&mut p, image);
        structures::apply(&mut p, image);
        // The numbers that only the checks use.
        for &at in hardened.map_or(&[][..], |u| u.1) {
            p.params.insert(at.min(p.params.len()), CType::Int(image.abi.word(), false));
        }
        Some(p)
    }

    fn structures(&self, symbol: &str, image: &Image) -> Vec<Structure> {
        structures::of(self.unchecked(symbol).map_or(symbol, |u| u.0), image)
    }

    fn told_by_first(&self, structure: &str, value: u64, image: &Image) -> Option<&'static str> {
        structures::told_by_first(structure, value, image)
    }

    fn role(&self, name: &str, image: &Image) -> Option<Prototype> {
        let text = match name {
            "main" => "int main(int, char **, char **)",
            "WinMain" => "int WinMain(void *, void *, char *, int)",
            _ => return None,
        };
        parse_prototype(text, image.abi)
    }

    fn rename_call(&self, name: &str, args: &[u64]) -> Option<&'static str> {
        match (name, args) {
            ("__acrt_iob_func", [0]) => Some("stdin"),
            ("__acrt_iob_func", [1]) => Some("stdout"),
            ("__acrt_iob_func", [2]) => Some("stderr"),
            _ => None,
        }
    }

    fn unchecked(&self, name: &str) -> Option<(&'static str, &'static [usize])> {
        Some(match name {
            "__printf_chk" => ("printf", &[0]),
            "__fprintf_chk" => ("fprintf", &[1]),
            "__sprintf_chk" => ("sprintf", &[1, 2]),
            "__snprintf_chk" => ("snprintf", &[2, 3]),
            "__strcpy_chk" => ("strcpy", &[2]),
            "__strncpy_chk" => ("strncpy", &[3]),
            "__strcat_chk" => ("strcat", &[2]),
            "__strncat_chk" => ("strncat", &[3]),
            "__memcpy_chk" => ("memcpy", &[3]),
            "__memmove_chk" => ("memmove", &[3]),
            "__memset_chk" => ("memset", &[3]),
            "__vprintf_chk" => ("vprintf", &[0]),
            "__vfprintf_chk" => ("vfprintf", &[1]),
            "__vsprintf_chk" => ("vsprintf", &[1, 2]),
            "__vsnprintf_chk" => ("vsnprintf", &[2, 3]),
            "__asprintf_chk" => ("asprintf", &[1]),
            "__vasprintf_chk" => ("vasprintf", &[1]),
            "__dprintf_chk" => ("dprintf", &[1]),
            "__vdprintf_chk" => ("vdprintf", &[1]),
            "__syslog_chk" => ("syslog", &[1]),
            "__vsyslog_chk" => ("vsyslog", &[1]),
            "__fgets_chk" | "__fread_chk" => (if name == "__fgets_chk" { "fgets" } else { "fread" }, &[1]),
            "__stpcpy_chk" => ("stpcpy", &[2]),
            "__stpncpy_chk" => ("stpncpy", &[3]),
            "__mempcpy_chk" => ("mempcpy", &[3]),
            "__read_chk" => ("read", &[3]),
            "__pread64_chk" => ("pread64", &[4]),
            "__recv_chk" => ("recv", &[3]),
            "__recvfrom_chk" => ("recvfrom", &[3]),
            "__readlink_chk" => ("readlink", &[3]),
            "__readlinkat_chk" => ("readlinkat", &[4]),
            "__realpath_chk" => ("realpath", &[2]),
            "__getcwd_chk" => ("getcwd", &[2]),
            "__gethostname_chk" => ("gethostname", &[2]),
            "__getgroups_chk" => ("getgroups", &[2]),
            "__confstr_chk" => ("confstr", &[3]),
            "__poll_chk" => ("poll", &[3]),
            "__mbstowcs_chk" => ("mbstowcs", &[3]),
            "__wcstombs_chk" => ("wcstombs", &[3]),
            "__mbsrtowcs_chk" => ("mbsrtowcs", &[4]),
            "__wcsrtombs_chk" => ("wcsrtombs", &[4]),
            "__wcrtomb_chk" => ("wcrtomb", &[3]),
            "__wmemcpy_chk" => ("wmemcpy", &[3]),
            "__open_2" => ("open", &[]),
            "__open64_2" => ("open64", &[]),
            "__openat_2" => ("openat", &[]),
            "__openat64_2" => ("openat64", &[]),
            // Before version 2.33 of the library, these programs contain the rest.
            "__xstat" => ("stat", &[0]),
            "__fxstat" => ("fstat", &[0]),
            "__lxstat" => ("lstat", &[0]),
            "__fxstatat" => ("fstatat", &[0]),
            "__xstat64" => ("stat64", &[0]),
            "__fxstat64" => ("fstat64", &[0]),
            "__lxstat64" => ("lstat64", &[0]),
            "__fxstatat64" => ("fstatat64", &[0]),
            "__isoc23_strtoll" => ("strtoll", &[]),
            "__isoc23_strtoull" => ("strtoull", &[]),
            "__isoc23_strtoimax" => ("strtoimax", &[]),
            "__isoc23_strtoumax" => ("strtoumax", &[]),
            "__isoc99_vsscanf" | "__isoc23_vsscanf" => ("vsscanf", &[]),
            "__isoc99_vfscanf" | "__isoc23_vfscanf" => ("vfscanf", &[]),
            "__isoc99_scanf" | "__isoc23_scanf" => ("scanf", &[]),
            "__isoc99_sscanf" | "__isoc23_sscanf" => ("sscanf", &[]),
            "__isoc99_fscanf" | "__isoc23_fscanf" => ("fscanf", &[]),
            "__isoc23_strtol" => ("strtol", &[]),
            "__isoc23_strtoul" => ("strtoul", &[]),
            _ => return None,
        })
    }

    fn extra_arguments(&self, name: &str, known: &[Option<u64>], image: &Image) -> Option<usize> {
        let value = |i: usize| known.get(i).copied().flatten();
        // The mode is only given when the call may create a file.
        let creates = |flags: Option<u64>| {
            let bits = if image.abi.is_win64() { 0x100 } else { 0x40 | 0x40_0000 };
            usize::from(flags.is_none_or(|f| f & bits != 0))
        };
        match name {
            "open" | "open64" => Some(creates(value(1))),
            "openat" | "openat64" => Some(creates(value(2))),
            // Reading the flags or the owner takes no argument.
            "fcntl" | "fcntl64" => Some(usize::from(!matches!(value(1), Some(1 | 3 | 9)))),
            "ioctl" => Some(1),
            _ => None,
        }
    }

    fn size_argument(&self, name: &str, pointer: usize) -> Option<usize> {
        match (name, pointer) {
            ("memset" | "memchr", 0) | ("memcpy" | "memmove" | "memcmp", 0 | 1) => Some(2),
            ("fgets" | "snprintf", 0) => Some(1),
            _ => None,
        }
    }

    fn header(&self, name: &str) -> Option<&'static str> {
        self.declaration(name).map(|d| d.0)
    }

    fn system_header(&self, name: &str, image: &Image) -> Option<&'static str> {
        self.system_declaration(name, image).map(|d| d.0)
    }

    fn library_object(&self, name: &str) -> Option<(&'static str, CType)> {
        Some(match name {
            "stdin" | "stdout" | "stderr" => ("stdio.h", CType::Named("FILE".into()).pointer()),
            "optind" | "opterr" | "optopt" => ("getopt.h", CType::Int(4, true)),
            "optarg" => ("getopt.h", CType::Char.pointer()),
            "environ" => ("unistd.h", CType::Char.pointer().pointer()),
            "program_invocation_name" | "program_invocation_short_name" => ("errno.h", CType::Char.pointer()),
            _ => return None,
        })
    }

    fn library_type(&self, name: &str, image: &Image) -> Option<LibraryType> {
        let hidden = |header, name| Some(LibraryType { header, hidden: Some(name), usual: None });
        let header = match name {
            "struct _IO_FILE" | "struct _iobuf" | "FILE" => return hidden("stdio.h", "FILE"),
            "struct __dirstream" | "DIR" => return hidden("dirent.h", "DIR"),
            "struct tm" => "time.h",
            _ if structures::header(name, image.format).is_some() => {
                let (header, usual) = structures::header(name, image.format)?;
                return Some(LibraryType { header, hidden: None, usual: Some(usual).filter(|u| *u != name) });
            }
            _ if image.format == Format::Pe && is_windows_type(name) => "windows.h",
            // Windows headers declare the others in their own way.
            _ if image.format == Format::Pe => return None,
            "div_t" | "ldiv_t" | "lldiv_t" => "stdlib.h",
            "struct timespec" => "time.h",
            "struct timeval" | "struct timezone" => "sys/time.h",
            "struct stat" => "sys/stat.h",
            "struct dirent" => "dirent.h",
            "struct sockaddr" => "sys/socket.h",
            "struct sockaddr_in" | "struct in_addr" => "netinet/in.h",
            "struct addrinfo" | "struct hostent" => "netdb.h",
            "struct passwd" => "pwd.h",
            "struct group" => "grp.h",
            "struct termios" => "termios.h",
            "struct winsize" => "sys/ioctl.h",
            "struct rusage" | "struct rlimit" => "sys/resource.h",
            "struct option" => "getopt.h",
            "struct utsname" => "sys/utsname.h",
            "struct pollfd" => "poll.h",
            "struct iovec" => "sys/uio.h",
            "struct lconv" => "locale.h",
            "struct sigaction" | "__sigset_t" => "signal.h",
            _ => return None,
        };
        Some(LibraryType { header, hidden: None, usual: None })
    }

    fn is_runtime(&self, name: &str) -> bool {
        let name = name.split("_constprop_").next().unwrap_or(name);
        name.ends_with("_D2A") || RUNTIME.contains(&name) || RUNTIME_PREFIXES.iter().any(|p| name.starts_with(p))
    }

    fn is_invisible(&self, name: &str) -> bool {
        matches!(
            name,
            "___chkstk_ms" | "__chkstk_ms" | "__main" | "__chkstk" | "__alloca_probe"
                // Checks of Microsoft compilers: the stack pointer, the memory around arrays, the return address.
                | "_RTC_CheckEsp" | "_RTC_CheckStackVars" | "__security_check_cookie"
        )
    }

    fn never_returns(&self, name: &str) -> bool {
        NEVER_RETURN.contains(&name)
    }

    fn find_functions(&self, program: &Program) -> Vec<(u64, String)> {
        let mut out = Vec::new();
        let image = &program.image;
        // push rcx; push rax; cmp rax, 0x1000
        const GCC_STACK_PROBE: &[u8] = &[0x51, 0x50, 0x48, 0x3d, 0x00, 0x10, 0x00, 0x00];
        const GCC_STACK_PROBE_X86: &[u8] = &[0x51, 0x50, 0x3d, 0x00, 0x10, 0x00, 0x00];
        // push ecx; lea ecx, [esp+4]; sub ecx, eax; sbb eax, eax
        const MSVC_STACK_PROBE_X86: &[u8] = &[0x51, 0x8d, 0x4c, 0x24, 0x04, 0x2b, 0xc8, 0x1b, 0xc0];
        // jne over the ret; ret; push ebp; mov ebp, esp
        const STACK_POINTER_CHECK: &[u8] = &[0x75, 0x01, 0xc3, 0x55, 0x8b, 0xec];
        for &addr in program.functions.keys() {
            let code = image.bytes_at(addr);
            if image.format == Format::Pe && compares_cookie(code, image.abi == Abi::X86) {
                out.push((addr, "__security_check_cookie".to_string()));
            } else if image.format == Format::Pe && code.starts_with(STACK_POINTER_CHECK) {
                out.push((addr, "_RTC_CheckEsp".to_string()));
            }
            if code.starts_with(GCC_STACK_PROBE) || code.starts_with(GCC_STACK_PROBE_X86) {
                out.push((addr, "___chkstk_ms".to_string()));
            } else if code.starts_with(MSVC_STACK_PROBE_X86) {
                out.push((addr, "__chkstk".to_string()));
            }
        }
        let checks: BTreeSet<(u64, bool)> = program.functions.values().flat_map(|f| f.guarded.values()).map(|g| (g.check, g.goes_there)).collect();
        out.extend(checks.into_iter().map(|(a, goes)| (a, if goes { "_guard_dispatch_icall_nop" } else { "_guard_check_icall_nop" }.to_string())));
        if image.abi == Abi::WinArm64 {
            // On ARM64, the caller reserves the memory after the call: sub sp, sp, x15, lsl #4
            let instructions: Vec<&Insn> = program.functions.values().flat_map(|f| f.instructions()).collect();
            let probes = instructions.windows(2).filter(|w| w[0].name == "call" && w[1].word == 0xcb2f_73ff);
            let probes: BTreeSet<u64> = probes.filter_map(|w| w[0].target()).collect();
            out.extend(probes.into_iter().map(|a| (a, "__chkstk".to_string())));
        }
        if image.format == Format::Elf {
            out.extend(linux_support(program));
        }
        let Some(entry) = image.entry else { return out };
        if image.format == Format::Pe {
            out.extend(windows_start(program, entry));
            return out;
        }
        let Some(start) = program.functions.get(&entry) else { return out };
        out.push((entry, "_start".to_string()));
        if image.abi == Abi::X86 {
            out.extend(pushed_main(program, start).map(|a| (a, "main".to_string())));
            return out;
        }
        if image.abi == Abi::Arm64 {
            out.extend(first_argument_arm64(program, start).map(|a| (a, "main".to_string())));
            return out;
        }
        // glibc start-up code passes `main` as the first argument of __libc_start_main.
        let first_argument = |o: Option<&Operand>| matches!(o, Some(Operand::Reg(r)) if r.num == RDI);
        for insn in start.instructions() {
            if first_argument(insn.operands.first()) {
                let address = match insn.operands.get(1) {
                    Some(Operand::Mem(m)) if insn.name == "lea" && m.rip => m.disp as u64,
                    Some(Operand::Imm(v)) if insn.name == "mov" => *v as u64,
                    _ => continue,
                };
                if image.is_code(address) {
                    out.push((address, "main".to_string()));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::{declarations, windows, LIBRARY, WINDOWS};
    use crate::ctype::{parse_prototype, CType};
    use crate::decompile::stackargs::windows_function;
    use crate::image::Abi;

    #[test]
    fn each_section_of_the_library_is_one_header() {
        for name in LIBRARY.lines().chain(WINDOWS.lines()).filter_map(|l| l.strip_prefix("# ")) {
            assert!(name.ends_with(".h") && !name.contains([' ', ',']), "{name}");
        }
    }

    #[test]
    fn declarations_of_windows_can_be_read() {
        let written = declarations(LIBRARY);
        for (name, (_, text)) in windows() {
            let p = parse_prototype(text, Abi::X86).unwrap_or_else(|| panic!("{text}"));
            assert!(!written.contains_key(name), "{name} is written twice");
            assert!(p.params.iter().chain([&p.result]).all(|t| !matches!(t, CType::Named(_))), "{text}");
            let bytes: i64 = p.params.iter().map(|t| i64::from(t.size(4).max(4))).sum();
            assert_eq!(windows_function(name), Some(bytes), "{text}");
        }
    }
}
