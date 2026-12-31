//! Runs the analysis in a restricted copy of this program.
//!
//! The file under study may be hostile. The main process only reads its bytes
//! and hands them to a worker, which can compute, use memory and answer, but
//! cannot open files, use the network or start programs.

use std::io::{self, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct Limits {
    pub seconds: u64,
    pub megabytes: u64,
    pub isolated: bool,
    /// Set to give up before the end.
    pub stop: Arc<AtomicBool>,
}

/// First argument of a worker process.
pub const WORKER: &str = "--worker";

/// Most data a worker may answer with.
const MAX_ANSWER: u64 = 4 << 30;

/// Starts a worker, gives it the file, and returns what it answers.
pub fn run(args: &[String], input: Vec<u8>, limits: &Limits) -> Result<Vec<u8>, String> {
    Worker::start(args, limits)?.ask(input, limits)
}

/// A restricted process, which can answer several times. It ends with this.
pub struct Worker {
    child: Child,
    questions: Sender<Vec<u8>>,
    answers: Receiver<io::Result<Vec<u8>>>,
    /// Whether an answer has still to come.
    late: bool,
    _job: Option<system::Job>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        stop(&mut self.child);
    }
}

impl Worker {
    pub fn start(args: &[String], limits: &Limits) -> Result<Worker, String> {
        let program = std::env::current_exe().map_err(|e| format!("cannot find this program: {e}"))?;
        let mut command = Command::new(program);
        system::hide(&mut command);
        let mut child = command
            .arg(WORKER)
            .args([limits.seconds.to_string(), limits.megabytes.to_string(), limits.isolated.to_string()])
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("cannot start the analysis process: {e}"))?;
        // The worker waits for its input, so it is confined before it sees the file.
        let job = match limits.isolated.then(|| system::confine_child(&child, limits)).transpose() {
            Ok(job) => job,
            Err(e) => {
                stop(&mut child);
                return Err(format!("cannot isolate the analysis process: {e}"));
            }
        };
        let (Some(mut stdin), Some(mut stdout)) = (child.stdin.take(), child.stdout.take()) else {
            stop(&mut child);
            return Err("cannot talk to the analysis process".to_string());
        };
        let (questions, asked) = mpsc::channel::<Vec<u8>>();
        // A worker that stops early closes the pipe; its exit status tells why.
        std::thread::spawn(move || asked.into_iter().try_for_each(|input| send(&mut stdin, &input)));
        let (sender, answers) = mpsc::channel();
        std::thread::spawn(move || {
            while let Some(answer) = receive(&mut stdout, MAX_ANSWER).transpose() {
                let last = answer.is_err();
                if sender.send(answer).is_err() || last {
                    break;
                }
            }
        });
        Ok(Worker { child, questions, answers, late: false, _job: job })
    }

    /// Gives something to the worker, and waits for what it answers. After an
    /// error, the worker is only of use when `is_late` tells so.
    pub fn ask(&mut self, input: Vec<u8>, limits: &Limits) -> Result<Vec<u8>, String> {
        while self.late {
            self.wait(limits)?;
        }
        // Without a worker, there is no answer either: `wait` tells why.
        drop(self.questions.send(input));
        self.late = true;
        self.wait(limits)
    }

    fn wait(&mut self, limits: &Limits) -> Result<Vec<u8>, String> {
        let start = Instant::now();
        let answer = loop {
            let answer = self.answers.recv_timeout(Duration::from_millis(50));
            let late = start.elapsed() >= Duration::from_secs(limits.seconds) || limits.stop.load(Ordering::Relaxed);
            if !matches!(answer, Err(RecvTimeoutError::Timeout)) || late {
                break answer;
            }
        };
        self.late &= answer.is_err();
        match answer {
            Ok(Ok(answer)) => Ok(answer),
            Ok(Err(e)) => Err(format!("cannot read the analysis result: {e}")),
            Err(RecvTimeoutError::Disconnected) => Err(self.reason(limits)),
            Err(_) if limits.stop.load(Ordering::Relaxed) => Err("stopped".to_string()),
            Err(_) => Err(format!("the analysis took more than {} seconds. Use --time-limit to allow more", limits.seconds)),
        }
    }

    /// Whether the last question was given up, and the worker still answers it.
    #[cfg(feature = "window")]
    pub fn is_late(&self) -> bool {
        self.late
    }

    /// Why the worker stopped.
    fn reason(&mut self, limits: &Limits) -> String {
        match self.child.wait().map(|s| s.code()) {
            Err(e) => e.to_string(),
            Ok(Some(ISOLATION_FAILED)) => "this system refused to isolate the analysis process. \
                `--no-isolation` runs without protection: only use it on files you trust"
                .to_string(),
            Ok(_) => format!(
                "the analysis process stopped: it needed more than {} MB, or met a file it cannot handle. Your system was not affected. Use --memory-limit to allow more",
                limits.megabytes
            ),
        }
    }
}

/// Writes the size of something, then its bytes.
pub fn send(to: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    to.write_all(&(bytes.len() as u64).to_le_bytes())?;
    to.write_all(bytes)?;
    to.flush()
}

/// Reads what `send` wrote, or nothing at the end.
pub fn receive(from: &mut impl Read, most: u64) -> io::Result<Option<Vec<u8>>> {
    let mut size = [0; 8];
    match from.read_exact(&mut size) {
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        read => read?,
    }
    let size = u64::from_le_bytes(size);
    if size > most {
        return Err(io::Error::other("it is too large"));
    }
    let mut out = Vec::new();
    from.take(size).read_to_end(&mut out)?;
    if out.len() as u64 == size { Ok(Some(out)) } else { Err(io::ErrorKind::UnexpectedEof.into()) }
}

fn stop(child: &mut Child) {
    drop(child.kill());
    drop(child.wait());
}

const ISOLATION_FAILED: i32 = 77;

/// Worker side: gives up every right the analysis does not need, before it
/// reads the file. Returns the remaining arguments.
pub fn enter(mut args: impl Iterator<Item = String>) -> Vec<String> {
    let mut number = || args.next().and_then(|a| a.parse().ok()).unwrap_or(0);
    let (seconds, megabytes) = (number(), number());
    let isolated = args.next().as_deref() != Some("false");
    if isolated {
        if let Err(e) = system::confine_self(&Limits { seconds, megabytes, isolated, stop: Arc::default() }) {
            eprintln!("{e}");
            std::process::exit(ISOLATION_FAILED);
        }
    }
    args.collect()
}

/// What the main process gives next, if it still wants something.
pub fn next() -> io::Result<Option<Vec<u8>>> {
    receive(&mut io::stdin().lock(), u64::MAX)
}

#[cfg(target_os = "linux")]
mod system {
    use super::Limits;
    use std::ffi::{c_int, c_ulong, c_void};
    use std::io::{Error, Result};
    use std::process::Child;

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

    /// Nothing to keep here.
    pub struct Job;

    pub fn confine_child(_: &Child, _: &Limits) -> Result<Job> {
        Ok(Job)
    }

    pub fn hide(_: &mut std::process::Command) {}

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
}

#[cfg(windows)]
mod system {
    use super::Limits;
    use std::ffi::c_void;
    use std::io::{Error, Result};
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;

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

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateJobObjectW(security: *const c_void, name: *const u16) -> Handle;
        fn SetInformationJobObject(job: Handle, class: i32, info: *const c_void, length: u32) -> i32;
        fn AssignProcessToJobObject(job: Handle, process: Handle) -> i32;
        fn CloseHandle(handle: Handle) -> i32;
    }

    const EXTENDED_LIMITS: i32 = 9;
    const UI_RESTRICTIONS: i32 = 4;
    const LIMIT_ACTIVE_PROCESSES: u32 = 0x8;
    const LIMIT_PROCESS_MEMORY: u32 = 0x100;
    const DIE_ON_CRASH: u32 = 0x400;
    const KILL_WITH_JOB: u32 = 0x2000;
    /// No clipboard, desktop, global atoms, shutdown or system settings.
    const ALL_UI_RESTRICTIONS: u32 = 0xff;

    /// The worker ends when this is dropped.
    pub struct Job(Handle);

    // SAFETY: any thread can use or close the handle of a job.
    unsafe impl Send for Job {}

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: the handle was created by `confine_child` and is closed once.
            unsafe { CloseHandle(self.0) };
        }
    }

    /// Limits memory and forbids new processes. Windows job objects do not
    /// restrict files or the network.
    pub fn confine_child(child: &Child, limits: &Limits) -> Result<Job> {
        let info = ExtendedLimits {
            basic: BasicLimits {
                flags: LIMIT_ACTIVE_PROCESSES | LIMIT_PROCESS_MEMORY | DIE_ON_CRASH | KILL_WITH_JOB,
                active_processes: 1,
                ..BasicLimits::default()
            },
            process_memory: (limits.megabytes as usize) << 20,
            ..ExtendedLimits::default()
        };
        // SAFETY: every pointer refers to a live value of the documented
        // layout, and the child's handle stays open while `child` exists.
        unsafe {
            let job = Job(CreateJobObjectW(std::ptr::null(), std::ptr::null()));
            if job.0.is_null() {
                return Err(Error::last_os_error());
            }
            let size = size_of::<ExtendedLimits>() as u32;
            let ui = ALL_UI_RESTRICTIONS;
            let done = SetInformationJobObject(job.0, EXTENDED_LIMITS, (&raw const info).cast(), size) != 0
                && SetInformationJobObject(job.0, UI_RESTRICTIONS, (&raw const ui).cast(), 4) != 0
                && AssignProcessToJobObject(job.0, child.as_raw_handle()) != 0;
            if done { Ok(job) } else { Err(Error::last_os_error()) }
        }
    }

    pub fn confine_self(_: &Limits) -> Result<()> {
        Ok(())
    }

    /// Without this, a worker that the window starts opens a console.
    pub fn hide(command: &mut std::process::Command) {
        use std::os::windows::process::CommandExt;
        const NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(NO_WINDOW);
    }
}
