//! On Windows, the process has a token that opens nothing: each object must
//! accept both the user and a list of identities, and that list only has the one
//! of nobody. Only what was opened before stays usable, which is its two pipes.
//!
//! Windows itself needs rights to start a program. So the first thread borrows
//! those of the user until `confine_self`, before the file is read. A job also
//! limits the memory and forbids other processes.

use super::{Limits, Started};
use std::collections::HashSet;
use std::ffi::c_void;
use std::io::{Error, Result};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::{null, null_mut};

type Handle = *mut c_void;

#[repr(C)]
#[derive(Default)]
struct BasicLimits {
    process_time: i64,
    job_time: i64,
    flags: u32,
    minimum_working_set: usize,
    maximum_working_set: usize,
    active_processes: u32,
    affinity: usize,
    priority: u32,
    scheduling: u32,
}

#[repr(C)]
#[derive(Default)]
struct ExtendedLimits {
    basic: BasicLimits,
    io_counters: [u64; 6],
    process_memory: usize,
    job_memory: usize,
    peak_process_memory: usize,
    peak_job_memory: usize,
}

/// `STARTUPINFOEXW`
#[repr(C)]
struct StartupInfo {
    size: u32,
    reserved: *mut u16,
    desktop: *mut u16,
    title: *mut u16,
    place: [u32; 7],
    flags: u32,
    show: u16,
    more: u16,
    more_data: *mut u8,
    input: Handle,
    output: Handle,
    error: Handle,
    attributes: *mut c_void,
}

#[repr(C)]
struct ProcessInfo {
    process: Handle,
    thread: Handle,
    process_id: u32,
    thread_id: u32,
}

/// An identity, and how a token uses it.
#[repr(C)]
#[derive(Clone, Copy)]
struct Identity {
    sid: *const c_void,
    attributes: u32,
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateJobObjectW(security: *const c_void, name: *const u16) -> Handle;
    fn SetInformationJobObject(job: Handle, class: i32, info: *const c_void, length: u32) -> i32;
    fn AssignProcessToJobObject(job: Handle, process: Handle) -> i32;
    fn GetCurrentProcess() -> Handle;
    fn SetHandleInformation(handle: Handle, mask: u32, flags: u32) -> i32;
    fn InitializeProcThreadAttributeList(list: *mut c_void, count: u32, flags: u32, size: *mut usize) -> i32;
    fn UpdateProcThreadAttribute(list: *mut c_void, flags: u32, attribute: usize, value: *const c_void, size: usize, before: *mut c_void, returned: *mut usize) -> i32;
    fn DeleteProcThreadAttributeList(list: *mut c_void);
    fn CreateProcessW(program: *const u16, command: *mut u16, process: *const c_void, thread: *const c_void, inherit: i32, flags: u32, environment: *const c_void, folder: *const u16, startup: *const StartupInfo, out: *mut ProcessInfo) -> i32;
    fn ResumeThread(thread: Handle) -> u32;
    fn TerminateProcess(process: Handle, code: u32) -> i32;
    fn WaitForSingleObject(object: Handle, milliseconds: u32) -> u32;
    fn GetExitCodeProcess(process: Handle, code: *mut u32) -> i32;
}

#[link(name = "advapi32")]
extern "system" {
    fn OpenProcessToken(process: Handle, access: u32, token: *mut Handle) -> i32;
    fn GetTokenInformation(token: Handle, class: i32, info: *mut c_void, length: u32, needed: *mut u32) -> i32;
    fn CreateRestrictedToken(token: Handle, flags: u32, disabled: u32, disable: *const c_void, deleted: u32, delete: *const c_void, restricted: u32, restrict: *const Identity, out: *mut Handle) -> i32;
    fn DuplicateTokenEx(token: Handle, access: u32, security: *const c_void, level: i32, kind: i32, out: *mut Handle) -> i32;
    fn CreateProcessAsUserW(token: Handle, program: *const u16, command: *mut u16, process: *const c_void, thread: *const c_void, inherit: i32, flags: u32, environment: *const c_void, folder: *const u16, startup: *const StartupInfo, out: *mut ProcessInfo) -> i32;
    fn SetThreadToken(thread: *const Handle, token: Handle) -> i32;
    fn IsTokenRestricted(token: Handle) -> i32;
    fn RevertToSelf() -> i32;
}

const EXTENDED_LIMITS: i32 = 9;
const UI_RESTRICTIONS: i32 = 4;
const LIMIT_ACTIVE_PROCESSES: u32 = 0x8;
const LIMIT_PROCESS_MEMORY: u32 = 0x100;
const DIE_ON_CRASH: u32 = 0x400;
const KILL_WITH_JOB: u32 = 0x2000;
/// No clipboard, desktop, global atoms, shutdown or system settings.
const ALL_UI_RESTRICTIONS: u32 = 0xff;

const TOKEN_ASSIGN_PRIMARY: u32 = 1;
const TOKEN_DUPLICATE: u32 = 2;
const TOKEN_IMPERSONATE: u32 = 4;
const TOKEN_QUERY: u32 = 8;
const TOKEN_ADJUST_DEFAULT: u32 = 0x80;
const DISABLE_ALL_PRIVILEGES: u32 = 1;
const TOKEN_USER: i32 = 1;
const TOKEN_GROUPS: i32 = 2;
/// A level of trust, not a group.
const GROUP_INTEGRITY: u32 = 0x20;
/// `S-1-0-0`, that nobody has.
const NOBODY: [u32; 3] = [0x0101, 0, 0];

const HANDLE_FLAG_INHERIT: u32 = 1;
const ONLY_THESE_HANDLES: usize = 0x2_0002;
const USE_HANDLES: u32 = 0x100;
const SUSPENDED: u32 = 4;
/// Without this, a worker that the window starts opens a console.
const NO_CONSOLE: u32 = 8;
const EXTENDED_STARTUP: u32 = 0x8_0000;
const FOREVER: u32 = u32::MAX;

/// An error that says which function failed.
fn check(result: i32, what: &str) -> Result<()> {
    if result != 0 { Ok(()) } else { Err(Error::other(format!("{what}: {}", Error::last_os_error()))) }
}

/// Takes a handle that a function just made.
fn own(result: i32, handle: Handle, what: &str) -> Result<OwnedHandle> {
    check(i32::from(result != 0 && !handle.is_null()), what)?;
    // SAFETY: the handle is valid, and nothing else closes it.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// The process, which ends when this is dropped.
pub struct Process {
    process: OwnedHandle,
    _job: Option<OwnedHandle>,
}

impl Process {
    pub fn stop(&mut self) {
        // SAFETY: the handle stays open as long as `self`.
        unsafe { TerminateProcess(self.process.as_raw_handle(), 1) };
        drop(self.wait());
    }

    /// Waits for its end, and gives its exit code.
    pub fn wait(&mut self) -> Result<Option<i32>> {
        let mut code = 0;
        // SAFETY: the same, and `code` lives during the call.
        unsafe {
            WaitForSingleObject(self.process.as_raw_handle(), FOREVER);
            check(GetExitCodeProcess(self.process.as_raw_handle(), &mut code), "GetExitCodeProcess")?;
        }
        Ok(Some(code as i32))
    }
}

/// Limits memory and forbids new processes.
fn job(limits: &Limits) -> Result<OwnedHandle> {
    let info = ExtendedLimits {
        basic: BasicLimits {
            flags: LIMIT_ACTIVE_PROCESSES | LIMIT_PROCESS_MEMORY | DIE_ON_CRASH | KILL_WITH_JOB,
            active_processes: 1,
            ..BasicLimits::default()
        },
        process_memory: (limits.megabytes as usize) << 20,
        ..ExtendedLimits::default()
    };
    // SAFETY: every pointer refers to a live value of the documented layout.
    unsafe {
        let job = own(1, CreateJobObjectW(null(), null()), "CreateJobObject")?;
        let (size, ui) = (size_of::<ExtendedLimits>() as u32, ALL_UI_RESTRICTIONS);
        check(SetInformationJobObject(job.as_raw_handle(), EXTENDED_LIMITS, (&raw const info).cast(), size), "SetInformationJobObject")?;
        check(SetInformationJobObject(job.as_raw_handle(), UI_RESTRICTIONS, (&raw const ui).cast(), 4), "SetInformationJobObject")?;
        Ok(job)
    }
}

fn own_token(access: u32) -> Result<OwnedHandle> {
    let mut token = null_mut();
    // SAFETY: `token` lives during the call.
    let done = unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut token) };
    own(done, token, "OpenProcessToken")
}

/// What a token says about itself, with the alignment that pointers need.
fn information(token: &OwnedHandle, class: i32) -> Result<Vec<usize>> {
    let mut size = 0;
    // SAFETY: the first call only gives the size, and the second one writes at
    // most that many bytes.
    unsafe {
        GetTokenInformation(token.as_raw_handle(), class, null_mut(), 0, &mut size);
        let mut out = vec![0usize; (size as usize).div_ceil(size_of::<usize>()).max(4)];
        let room = (out.len() * size_of::<usize>()) as u32;
        check(GetTokenInformation(token.as_raw_handle(), class, out.as_mut_ptr().cast(), room, &mut size), "GetTokenInformation")?;
        Ok(out)
    }
}

/// The token with fewer rights: objects must also accept one of `only`.
fn restricted(token: &OwnedHandle, flags: u32, only: &[Identity]) -> Result<OwnedHandle> {
    let mut out = null_mut();
    // SAFETY: the identities, and what they lead to, live during the call.
    let done = unsafe { CreateRestrictedToken(token.as_raw_handle(), flags, 0, null(), 0, null(), only.len() as u32, only.as_ptr(), &mut out) };
    own(done, out, "CreateRestrictedToken")
}

/// The token of the process, and the one that its first thread borrows.
fn tokens() -> Result<(OwnedHandle, OwnedHandle)> {
    let token = own_token(TOKEN_ASSIGN_PRIMARY | TOKEN_DUPLICATE | TOKEN_IMPERSONATE | TOKEN_QUERY | TOKEN_ADJUST_DEFAULT)?;
    let nobody = restricted(&token, DISABLE_ALL_PRIVILEGES, &[Identity { sid: NOBODY.as_ptr().cast(), attributes: 0 }])?;
    // Windows only lets a restricted process borrow a token that is restricted
    // too. This one keeps all the identities of the user.
    let (user, groups) = (information(&token, TOKEN_USER)?, information(&token, TOKEN_GROUPS)?);
    // SAFETY: Windows wrote one identity in the first one, and in the second one
    // a number, then as many identities, aligned like pointers.
    let all: Vec<Identity> = unsafe {
        let count = groups.as_ptr().cast::<u32>().read() as usize;
        let groups = std::slice::from_raw_parts(groups.as_ptr().add(1).cast::<Identity>(), count);
        let user = user.as_ptr().cast::<Identity>().read();
        groups.iter().copied().filter(|g| g.attributes & GROUP_INTEGRITY == 0).chain([user]).map(|i| Identity { attributes: 0, ..i }).collect()
    };
    let same = restricted(&token, 0, &all)?;
    let mut borrowed = null_mut();
    const IMPERSONATION: i32 = 2;
    // SAFETY: `borrowed` lives during the call.
    let done = unsafe { DuplicateTokenEx(same.as_raw_handle(), TOKEN_IMPERSONATE | TOKEN_QUERY, null(), IMPERSONATION, IMPERSONATION, &mut borrowed) };
    Ok((nobody, own(done, borrowed, "DuplicateTokenEx")?))
}

/// The arguments on one line, in the way that programs read it.
fn command_line(program: &Path, args: &[String]) -> Result<Vec<u16>> {
    let mut line: Vec<u16> = [u16::from(b'"')].into_iter().chain(program.as_os_str().encode_wide()).chain([u16::from(b'"')]).collect();
    args.iter().for_each(|a| line.extend(format!(" {}", quoted(a)).encode_utf16()));
    if line.contains(&0) {
        return Err(Error::other("an argument has a null character"));
    }
    line.push(0);
    Ok(line)
}

/// A `\` only has a special meaning before `"`.
fn quoted(arg: &str) -> String {
    let mut out = String::from("\"");
    let mut before = 0;
    for c in arg.chars() {
        if c == '"' {
            out.push_str(&"\\".repeat(before + 1));
        }
        before = if c == '\\' { before + 1 } else { 0 };
        out.push(c);
    }
    out.push_str(&"\\".repeat(before));
    out.push('"');
    out
}

/// The list of the only handles that a new process receives.
struct Attributes(Vec<usize>);

impl Attributes {
    fn new(handles: &[Handle]) -> Result<Attributes> {
        let mut size = 0;
        // SAFETY: the first call only gives the size. `handles` lives as long as
        // the list is used: see `start`.
        unsafe {
            InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size);
            let mut list = vec![0usize; size.div_ceil(size_of::<usize>())];
            check(InitializeProcThreadAttributeList(list.as_mut_ptr().cast(), 1, 0, &mut size), "InitializeProcThreadAttributeList")?;
            let mut list = Attributes(list);
            let done = UpdateProcThreadAttribute(list.0.as_mut_ptr().cast(), 0, ONLY_THESE_HANDLES, handles.as_ptr().cast(), size_of_val(handles), null_mut(), null_mut());
            check(done, "UpdateProcThreadAttribute")?;
            Ok(list)
        }
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: `new` made the list.
        unsafe { DeleteProcThreadAttributeList(self.0.as_mut_ptr().cast()) };
    }
}

pub fn start(program: &Path, args: &[String], limits: &Limits) -> Result<Started<Process>> {
    let ((input, stdin), (stdout, output)) = (std::io::pipe()?, std::io::pipe()?);
    let handles = [input.as_raw_handle(), output.as_raw_handle()];
    for h in handles {
        // SAFETY: the pipes are open.
        check(unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) }, "SetHandleInformation")?;
    }
    let mut attributes = Attributes::new(&handles)?;
    let startup = StartupInfo {
        size: size_of::<StartupInfo>() as u32,
        reserved: null_mut(),
        desktop: null_mut(),
        title: null_mut(),
        place: [0; 7],
        flags: USE_HANDLES,
        show: 0,
        more: 0,
        more_data: null_mut(),
        input: handles[0],
        output: handles[1],
        error: null_mut(),
        attributes: attributes.0.as_mut_ptr().cast(),
    };
    let path: Vec<u16> = program.as_os_str().encode_wide().chain([0]).collect();
    let mut line = command_line(program, args)?;
    let mut made = ProcessInfo { process: null_mut(), thread: null_mut(), process_id: 0, thread_id: 0 };
    let flags = SUSPENDED | NO_CONSOLE | EXTENDED_STARTUP;
    let tokens = limits.isolated.then(tokens).transpose()?;
    // SAFETY: every pointer refers to a live value of the documented layout, and
    // both texts end with a zero.
    let (process, thread) = unsafe {
        let done = match &tokens {
            Some((token, _)) => CreateProcessAsUserW(token.as_raw_handle(), path.as_ptr(), line.as_mut_ptr(), null(), null(), 1, flags, null(), null(), &startup, &mut made),
            None => CreateProcessW(path.as_ptr(), line.as_mut_ptr(), null(), null(), 1, flags, null(), null(), &startup, &mut made),
        };
        (own(done, made.process, "CreateProcess")?, own(done, made.thread, "CreateProcess")?)
    };
    let mut process = Process { process, _job: None };
    if let Err(e) = confine(&mut process, &thread, tokens.as_ref().map(|t| &t.1), limits) {
        process.stop();
        return Err(e);
    }
    Ok(Started { process, stdin: Box::new(stdin), stdout: Box::new(stdout) })
}

/// Lets the process run, with its limits.
fn confine(process: &mut Process, thread: &OwnedHandle, borrowed: Option<&OwnedHandle>, limits: &Limits) -> Result<()> {
    // SAFETY: all the handles are open.
    unsafe {
        if let Some(token) = borrowed {
            let job = job(limits)?;
            check(AssignProcessToJobObject(job.as_raw_handle(), process.process.as_raw_handle()), "AssignProcessToJobObject")?;
            process._job = Some(job);
            check(SetThreadToken(&thread.as_raw_handle(), token.as_raw_handle()), "SetThreadToken")?;
        }
        check(i32::from(ResumeThread(thread.as_raw_handle()) != u32::MAX), "ResumeThread")
    }
}

/// Gives back what the first thread borrowed to start.
pub fn confine_self(_: &Limits) -> Result<()> {
    // Random numbers open something the first time.
    drop(HashSet::from([0]));
    let token = own_token(TOKEN_QUERY)?;
    // SAFETY: the token is open.
    unsafe {
        if IsTokenRestricted(token.as_raw_handle()) == 0 {
            return Err(Error::other("this process has all the rights of the user"));
        }
        check(RevertToSelf(), "RevertToSelf")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    /// Runs in the restricted process of the test below.
    #[test]
    #[ignore = "only for a restricted process"]
    fn probe() {
        let sum: u64 = std::thread::spawn(|| (0..1000u64).collect::<HashSet<_>>().iter().sum()).join().unwrap();
        let file = std::env::temp_dir().join("bgh-escape");
        let own = std::env::current_exe().unwrap();
        let socket = std::panic::catch_unwind(|| std::net::UdpSocket::bind("127.0.0.1:0").is_ok()).unwrap_or(false);
        let can = [std::fs::File::open(own).is_ok(), std::fs::write(file, "x").is_ok(), socket, std::process::Command::new("cmd").arg("/c").spawn().is_ok()];
        println!("probe {sum} {can:?} end");
    }

    #[test]
    fn a_confined_process_can_only_compute() {
        let args = ["probe", "--ignored", "--nocapture", "--test-threads=2"].map(String::from);
        let run = |isolated| {
            let limits = Limits { seconds: 60, megabytes: 1024, isolated, watch: Default::default() };
            let mut started = start(&std::env::current_exe().unwrap(), &args, &limits).unwrap();
            let mut text = String::new();
            started.stdout.read_to_string(&mut text).unwrap();
            assert_eq!(started.process.wait().unwrap(), Some(0), "{text}");
            text
        };
        let (free, confined) = (run(false), run(true));
        assert!(free.contains("probe 499500 [true, true, true, true] end"), "{free}");
        assert!(confined.contains("probe 499500 [false, false, false, false] end"), "{confined}");
    }

    #[test]
    fn arguments_are_read_as_they_were_written() {
        assert_eq!(quoted(r"a b"), r#""a b""#);
        assert_eq!(quoted(r#"say "x""#), r#""say \"x\"""#);
        assert_eq!(quoted(r#"C:\a\"b"#), r#""C:\a\\\"b""#);
        assert_eq!(quoted(r"C:\a b\"), r#""C:\a b\\""#);
    }
}
