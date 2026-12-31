//! On Linux, the kernel refuses all system calls but a few.

use super::{Limits, Started};
use std::ffi::{c_int, c_ulong, c_void};
use std::io::{Error, Result};
use std::path::Path;
use std::process::{Child, Command, Stdio};

#[repr(C)]
struct RLimit {
    soft: u64,
    hard: u64,
}

/// One instruction of the kernel's packet filter language.
#[repr(C)]
#[derive(Clone, Copy)]
struct Filter {
    code: u16,
    yes: u8,
    no: u8,
    value: u32,
}

#[repr(C)]
struct Program {
    length: u16,
    filters: *const Filter,
}

extern "C" {
    fn setrlimit(resource: c_int, limit: *const RLimit) -> c_int;
    fn prctl(option: c_int, a: c_ulong, b: *const c_void, c: c_ulong, d: c_ulong) -> c_int;
}

const RLIMIT_CPU: c_int = 0;
const RLIMIT_FSIZE: c_int = 1;
/// Counts writable memory. The limit on address space would also count what
/// the allocator only reserves.
const RLIMIT_DATA: c_int = 2;
const RLIMIT_CORE: c_int = 4;
const PR_SET_SECCOMP: c_int = 22;
const PR_SET_NO_NEW_PRIVS: c_int = 38;
const SECCOMP_MODE_FILTER: c_ulong = 2;

const LOAD: u16 = 0x20;
const JUMP_IF_EQUAL: u16 = 0x15;
const RETURN: u16 = 0x06;
const ALLOW: u32 = 0x7fff_0000;
/// Forbidden calls fail with "operation not permitted".
const REFUSE: u32 = 0x0005_0000 | 1;
const KILL: u32 = 0x8000_0000;

// System calls for memory, threads, time, signals and open pipes.
#[cfg(target_arch = "x86_64")]
const ARCHITECTURE: u32 = 0xc000_003e;
#[cfg(target_arch = "x86_64")]
const ALLOWED: &[u32] = &[
    0, 1, 3, 5, 7, 8, 9, 10, 11, 12, 13, 14, 15, 19, 20, 24, 25, 28, 39, 56, 60, 131, 157, 186, 202, 204, 218,
    219, 228, 230, 231, 234, 273, 318, 334, 435,
];
#[cfg(target_arch = "aarch64")]
const ARCHITECTURE: u32 = 0xc000_00b7;
#[cfg(target_arch = "aarch64")]
const ALLOWED: &[u32] = &[
    57, 62, 63, 64, 65, 66, 73, 80, 93, 94, 96, 98, 99, 113, 115, 123, 124, 128, 131, 132, 134, 135, 139, 167,
    172, 178, 214, 215, 216, 220, 222, 226, 233, 278, 293, 435,
];

fn check(result: c_int) -> Result<()> {
    if result == 0 { Ok(()) } else { Err(Error::last_os_error()) }
}

fn limit(resource: c_int, value: u64) -> Result<()> {
    let limit = RLimit { soft: value, hard: value };
    // SAFETY: `limit` is a valid `struct rlimit` for the whole call.
    check(unsafe { setrlimit(resource, &limit) })
}

pub fn confine_self(limits: &Limits) -> Result<()> {
    limit(RLIMIT_DATA, limits.megabytes << 20)?;
    limit(RLIMIT_CPU, limits.seconds.saturating_mul(64))?;
    limit(RLIMIT_FSIZE, 0)?;
    limit(RLIMIT_CORE, 0)?;
    filter_system_calls()
}

/// Applies to this thread and to those it starts.
fn filter_system_calls() -> Result<()> {
    let step = |code, value, yes, no| Filter { code, yes, no, value };
    let mut filters = vec![
        step(LOAD, 4, 0, 0),
        step(JUMP_IF_EQUAL, ARCHITECTURE, 1, 0),
        step(RETURN, KILL, 0, 0),
        step(LOAD, 0, 0, 0),
    ];
    for &call in ALLOWED {
        filters.push(step(JUMP_IF_EQUAL, call, 0, 1));
        filters.push(step(RETURN, ALLOW, 0, 0));
    }
    filters.push(step(RETURN, REFUSE, 0, 0));
    let program = Program { length: filters.len() as u16, filters: filters.as_ptr() };
    // SAFETY: the kernel copies the program during the call, while both
    // `program` and `filters` are alive.
    unsafe {
        check(prctl(PR_SET_NO_NEW_PRIVS, 1, std::ptr::null(), 0, 0))?;
        check(prctl(PR_SET_SECCOMP, SECCOMP_MODE_FILTER, (&raw const program).cast(), 0, 0))
    }
}

/// The restricted process.
pub struct Process(Child);

pub fn start(program: &Path, args: &[String], _: &Limits) -> Result<Started<Process>> {
    // It gives up its rights itself, before it reads the file.
    let mut command = Command::new(program);
    let mut child = command.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err(Error::other("it has no pipes"));
    };
    Ok(Started { process: Process(child), stdin: Box::new(stdin), stdout: Box::new(stdout) })
}

impl Process {
    pub fn stop(&mut self) {
        drop(self.0.kill());
        drop(self.0.wait());
    }

    /// Waits for its end, and gives its exit code.
    pub fn wait(&mut self) -> Result<Option<i32>> {
        self.0.wait().map(|s| s.code())
    }
}

#[test]
fn a_confined_thread_can_only_compute() {
    use std::io::ErrorKind::PermissionDenied;
    let kinds = std::thread::spawn(|| {
        filter_system_calls().unwrap();
        let sum: u64 = std::thread::spawn(|| (0..1000u64).collect::<Vec<_>>().iter().sum()).join().unwrap();
        assert_eq!(sum, 499_500);
        [
            std::fs::File::open("/etc/passwd").err(),
            std::fs::write("/tmp/bgh-escape", "x").err(),
            std::net::TcpStream::connect("127.0.0.1:9").err(),
            std::process::Command::new("/bin/true").spawn().err(),
        ]
        .map(|e| e.map(|e| e.kind()))
    });
    assert_eq!(kinds.join().unwrap(), [Some(PermissionDenied); 4]);
}
