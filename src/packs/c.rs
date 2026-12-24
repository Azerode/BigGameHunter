//! The C language pack.

use super::*;
use crate::ctype::parse_prototype;
use crate::image::{Abi, Format};
use crate::x64::{Operand, RDI};

pub struct CPack;

/// Standard library functions, grouped by header.
const LIBRARY: &[(&str, &[&str])] = &[
    (
        "stdio.h",
        &[
            "int printf(const char *, ...)",
            "int fprintf(FILE *, const char *, ...)",
            "int sprintf(char *, const char *, ...)",
            "int snprintf(char *, size_t, const char *, ...)",
            "int scanf(const char *, ...)",
            "int fscanf(FILE *, const char *, ...)",
            "int sscanf(const char *, const char *, ...)",
            "int puts(const char *)",
            "FILE *__acrt_iob_func(unsigned int)",
            "int putchar(int)",
            "int putc(int, FILE *)",
            "int fputs(const char *, FILE *)",
            "int fputc(int, FILE *)",
            "int getchar(void)",
            "int getc(FILE *)",
            "int fgetc(FILE *)",
            "char *fgets(char *, int, FILE *)",
            "FILE *fopen(const char *, const char *)",
            "int fclose(FILE *)",
            "int fflush(FILE *)",
            "int feof(FILE *)",
            "int ferror(FILE *)",
            "size_t fread(void *, size_t, size_t, FILE *)",
            "size_t fwrite(const void *, size_t, size_t, FILE *)",
            "int fseek(FILE *, long, int)",
            "long ftell(FILE *)",
            "void rewind(FILE *)",
            "int remove(const char *)",
            "int ungetc(int, FILE *)",
            "int getc(FILE *)",
            "int rename(const char *, const char *)",
            "void perror(const char *)",
        ],
    ),
    (
        "stdlib.h",
        &[
            "void *malloc(size_t)",
            "void *calloc(size_t, size_t)",
            "void *realloc(void *, size_t)",
            "void free(void *)",
            "void exit(int)",
            "void abort(void)",
            "int atoi(const char *)",
            "long atol(const char *)",
            "double atof(const char *)",
            "long strtol(const char *, char **, int)",
            "unsigned long strtoul(const char *, char **, int)",
            "double strtod(const char *, char **)",
            "int abs(int)",
            "long labs(long)",
            "int rand(void)",
            "void srand(unsigned)",
            "char *getenv(const char *)",
            "int system(const char *)",
            "void qsort(void *, size_t, size_t, callback)",
            "void *bsearch(const void *, const void *, size_t, size_t, callback)",
            "int atexit(callback)",
        ],
    ),
    (
        "string.h",
        &[
            "size_t strlen(const char *)",
            "char *strcpy(char *, const char *)",
            "char *strncpy(char *, const char *, size_t)",
            "char *strcat(char *, const char *)",
            "char *strncat(char *, const char *, size_t)",
            "int strcmp(const char *, const char *)",
            "int strncmp(const char *, const char *, size_t)",
            "char *strchr(const char *, int)",
            "char *strrchr(const char *, int)",
            "char *strstr(const char *, const char *)",
            "char *strtok(char *, const char *)",
            "char *strdup(const char *)",
            "char *strerror(int)",
            "size_t strspn(const char *, const char *)",
            "size_t strcspn(const char *, const char *)",
            "void *memcpy(void *, const void *, size_t)",
            "void *memmove(void *, const void *, size_t)",
            "void *memset(void *, int, size_t)",
            "void *memchr(const void *, int, size_t)",
            "int memcmp(const void *, const void *, size_t)",
        ],
    ),
    (
        "ctype.h",
        &[
            "int isalpha(int)",
            "int isdigit(int)",
            "int isalnum(int)",
            "int isspace(int)",
            "int isupper(int)",
            "int islower(int)",
            "int ispunct(int)",
            "int isxdigit(int)",
            "int isprint(int)",
            "int toupper(int)",
            "int tolower(int)",
        ],
    ),
    (
        "math.h",
        &[
            "double sqrt(double)",
            "double pow(double, double)",
            "double sin(double)",
            "double cos(double)",
            "double tan(double)",
            "double atan(double)",
            "double atan2(double, double)",
            "double exp(double)",
            "double log(double)",
            "double log10(double)",
            "double floor(double)",
            "double ceil(double)",
            "double fabs(double)",
            "double fmod(double, double)",
            "double round(double)",
            "float sqrtf(float)",
            "float fabsf(float)",
        ],
    ),
    (
        "time.h",
        &["time_t time(time_t *)", "clock_t clock(void)", "double difftime(time_t, time_t)"],
    ),
];

const WINDOWS_API: &[&str] = &[
    "void Sleep(unsigned int)",
    "unsigned int GetLastError(void)",
    "void ExitProcess(unsigned int)",
    "void *GetProcessHeap(void)",
    "void *GetModuleHandleA(const char *)",
    "void *LoadLibraryA(const char *)",
    "void *GetProcAddress(void *, const char *)",
    "void *CreateFileA(const char *, unsigned int, unsigned int, void *, unsigned int, unsigned int, void *)",
    "int CloseHandle(void *)",
    "int MessageBoxA(void *, const char *, const char *, unsigned int)",
];

const NEVER_RETURN: &[&str] = &[
    "exit", "_exit", "_Exit", "abort", "quick_exit", "__assert_fail", "_assert", "__stack_chk_fail", "longjmp",
    "ExitProcess", "__libc_start_main", "_cexit_and_exit", "err", "errx",
];

/// Names added by GCC, Clang, glibc and MinGW start-up code.
const RUNTIME: &[&str] = &[
    "_start", "_init", "__gcc_register_frame", "__gcc_deregister_frame", "register_frame_ctor", "__tlregdtor",
    "mingw_get_invalid_parameter_handler", "mingw_set_invalid_parameter_handler", "_fini", "deregister_tm_clones", "register_tm_clones", "__do_global_dtors_aux",
    "frame_dummy", "__libc_csu_init", "__libc_csu_fini", "_dl_relocate_static_pie", "mainCRTStartup",
    "WinMainCRTStartup", "__main", "atexit", "__do_global_dtors", "__do_global_ctors", "pre_c_init",
    "pre_cpp_init", "_setargv", "_matherr", "_fpreset", "fpreset", "__report_error", "mark_section_writable",
    "__security_init_cookie", "_decode_pointer", "_encode_pointer", "safe_flush", "TlsCallback",
    "DllEntryPoint", "DllMainCRTStartup", "printf", "fprintf", "sprintf", "snprintf", "vprintf", "vfprintf",
    "vsnprintf", "scanf", "sscanf", "fscanf", "_get_output_format", "_set_output_format", "wcsnlen", "strnlen",
    "_FindPESection", "_FindPESectionByName", "_FindPESectionExec", "_GetPEImageBase", "_IsNonwritableInCurrentImage",
    "_ValidateImageBase", "_gnu_exception_handler", "_pei386_runtime_relocator", "my_lconv_init", "_lock_file",
    "_unlock_file", "fesetenv", "wcrtomb", "mbrtowc", "wcsrtombs", "mbsrtowcs", "mbrlen", "sqrt", "pow", "fabs",
    "_initialize_onexit_table", "_register_onexit_function", "_execute_onexit_table", "_amsg_exit", "_onexit",
    "mingw_onexit", "duplicate_ppstrings", "_configthreadlocale", "_get_invalid_parameter_handler",
    "_set_invalid_parameter_handler", "_exit", "__chkstk", "___chkstk_ms",
    "rvOK", "sulp", "bigcomp", "decrease_scientific", "__strtold", "__strtodg", "optimize_alloc", "release_ptrs", "resize_wbuf", "cleanup_return", "in_ch", "back_ch", "__strtof", "get_va_nth", "strtod", "strtof", "log", "exp",
];

const RUNTIME_PREFIXES: &[&str] = &[
    "__mingw", "_mingw", "__gdtoa", "__pformat", "__tmainCRT", "__dyn_tls", "__w64", "__acrt", "__set_", "__p_",
    "__write_memory", "__setusermatherr", "__getmainargs", "__iob", "__b2d", "__d2b", "__Balloc", "__Bfree",
    "__mult", "__multadd", "__i2b", "__pow5mult", "__lshift", "__cmp_D2A", "__diff", "__lo0bits", "__trailz",
    "__rshift", "__quorem", "__freedtoa", "__nrv_alloc", "__rv_alloc", "__strcp", "__s2b", "__ratio", "__match",
    "__copybits", "__any_on", "__increment", "__decrement", "__set_ones", "__ULtod", "__gethex", "__hexnan",
    "__hexdig", "__sum_D2A", "__ulp", "__tens", "__isnan", "__fpclassify", "__mbrtowc", "__wcrtomb", "__lc_",
    "__ms_", "___", "dtoa_", "gnu_exception", "__C_specific", "__daemon", "__FrameHandler", "__stdio_common",
    "_dyn_tls", "tls_", "__do_", "__cxa", "__gmon",
];

impl CPack {
    fn declaration(&self, name: &str) -> Option<(&'static str, &'static str)> {
        let matches = |text: &&&str| {
            let head = text.split('(').next().unwrap_or_default();
            head.rsplit([' ', '*']).next() == Some(name)
        };
        for (header, functions) in LIBRARY {
            if let Some(text) = functions.iter().find(matches) {
                return Some((header, text));
            }
        }
        WINDOWS_API.iter().find(matches).map(|text| ("windows.h", *text))
    }
}

impl LanguagePack for CPack {
    fn manifest(&self) -> Manifest {
        Manifest {
            name: "C",
            version: "0.1.0",
            contract: CONTRACT,
            architectures: &["x64"],
            systems: &["Windows", "Linux"],
        }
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

    fn prototype(&self, name: &str, image: &Image) -> Option<Prototype> {
        // MinGW wraps the printf family in functions with a prefix.
        let plain = name.strip_prefix("__mingw_").unwrap_or(name);
        let hardened = match name {
            "__printf_chk" => "int __printf_chk(int, const char *, ...)",
            "__fprintf_chk" => "int __fprintf_chk(FILE *, int, const char *, ...)",
            "__sprintf_chk" => "int __sprintf_chk(char *, int, size_t, const char *, ...)",
            "__snprintf_chk" => "int __snprintf_chk(char *, size_t, int, size_t, const char *, ...)",
            "__strcpy_chk" => "char *__strcpy_chk(char *, const char *, size_t)",
            "__strncpy_chk" => "char *__strncpy_chk(char *, const char *, size_t, size_t)",
            "__strcat_chk" => "char *__strcat_chk(char *, const char *, size_t)",
            "__strncat_chk" => "char *__strncat_chk(char *, const char *, size_t, size_t)",
            "__memcpy_chk" => "void *__memcpy_chk(void *, const void *, size_t, size_t)",
            "__memmove_chk" => "void *__memmove_chk(void *, const void *, size_t, size_t)",
            "__memset_chk" => "void *__memset_chk(void *, int, size_t, size_t)",
            _ => "",
        };
        if !hardened.is_empty() {
            return parse_prototype(hardened, image.abi);
        }
        let plain = self.unchecked(plain).map_or(plain, |u| u.0);
        let (_, text) = self.declaration(plain)?;
        let mut p = parse_prototype(text, image.abi)?;
        p.name = plain.to_string();
        Some(p)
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
            "__isoc99_scanf" | "__isoc23_scanf" => ("scanf", &[]),
            "__isoc99_sscanf" | "__isoc23_sscanf" => ("sscanf", &[]),
            "__isoc99_fscanf" | "__isoc23_fscanf" => ("fscanf", &[]),
            "__isoc23_strtol" => ("strtol", &[]),
            "__isoc23_strtoul" => ("strtoul", &[]),
            _ => return None,
        })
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

    fn library_object(&self, name: &str) -> Option<&'static str> {
        match name {
            "stdin" | "stdout" | "stderr" => Some("stdio.h"),
            _ => None,
        }
    }

    fn is_runtime(&self, name: &str) -> bool {
        let name = name.split("_constprop_").next().unwrap_or(name);
        name.ends_with("_D2A") || RUNTIME.contains(&name) || RUNTIME_PREFIXES.iter().any(|p| name.starts_with(p))
    }

    fn is_invisible(&self, name: &str) -> bool {
        matches!(name, "___chkstk_ms" | "__main" | "__chkstk" | "__alloca_probe")
    }

    fn never_returns(&self, name: &str) -> bool {
        NEVER_RETURN.contains(&name)
    }

    fn find_functions(&self, program: &Program) -> Vec<(u64, String)> {
        let mut out = Vec::new();
        let image = &program.image;
        // push rcx; push rax; cmp rax, 0x1000
        const GCC_STACK_PROBE: &[u8] = &[0x51, 0x50, 0x48, 0x3d, 0x00, 0x10, 0x00, 0x00];
        for &addr in program.functions.keys() {
            if image.bytes_at(addr).starts_with(GCC_STACK_PROBE) {
                out.push((addr, "___chkstk_ms".to_string()));
            }
        }
        let Some(entry) = image.entry.filter(|_| image.format == Format::Elf && image.abi == Abi::SysV) else {
            return out;
        };
        let Some(start) = program.functions.get(&entry) else { return out };
        out.push((entry, "_start".to_string()));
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
