//! Runs the analysis in a restricted copy of this program.
//!
//! The file under study may be hostile. The main process only reads its bytes
//! and hands them to a worker, which can compute, use memory and answer, but
//! cannot open files, use the network or start programs.

use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
#[path = "sandbox/linux.rs"]
mod system;
#[cfg(windows)]
#[path = "sandbox/windows.rs"]
mod system;

/// Shared with the thread that waits for the analysis.
#[derive(Default)]
pub struct Watch {
    /// Set to give up before the end.
    pub stop: AtomicBool,
    /// What is done, out of 100.
    pub percent: AtomicU8,
}

#[derive(Clone)]
pub struct Limits {
    pub seconds: u64,
    pub megabytes: u64,
    pub isolated: bool,
    pub watch: Arc<Watch>,
}

/// A process that waits for what to do.
struct Started<P> {
    process: P,
    stdin: Box<dyn Write + Send>,
    stdout: Box<dyn Read + Send>,
}

/// First argument of a worker process.
pub const WORKER: &str = "--worker";

/// Takes the place of the size of an answer, before one byte: how much is done.
const PROGRESS: u64 = u64::MAX;

/// Most data a worker may answer with.
const MAX_ANSWER: u64 = 4 << 30;

/// Starts a worker, gives it the file, and returns what it answers.
pub fn run(args: &[String], input: Vec<u8>, limits: &Limits) -> Result<Vec<u8>, String> {
    Worker::start(args, limits)?.ask(input, limits)
}

/// A restricted process, which can answer several times. It ends with this.
pub struct Worker {
    process: system::Process,
    questions: Sender<Vec<u8>>,
    answers: Receiver<io::Result<Vec<u8>>>,
    percent: Arc<AtomicU8>,
    /// Whether an answer has still to come.
    late: bool,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.process.stop();
    }
}

impl Worker {
    pub fn start(args: &[String], limits: &Limits) -> Result<Worker, String> {
        let program = std::env::current_exe().map_err(|e| format!("cannot find this program: {e}"))?;
        let numbers = [limits.seconds.to_string(), limits.megabytes.to_string(), limits.isolated.to_string()];
        let args: Vec<String> = [WORKER.to_string()].into_iter().chain(numbers).chain(args.iter().cloned()).collect();
        let Started { process, mut stdin, mut stdout } =
            system::start(&program, &args, limits).map_err(|e| format!("cannot start the analysis process: {e}"))?;
        let (questions, asked) = mpsc::channel::<Vec<u8>>();
        // A worker that stops early closes the pipe; its exit status tells why.
        std::thread::spawn(move || asked.into_iter().try_for_each(|input| send(&mut stdin, &input)));
        let (sender, answers) = mpsc::channel();
        let percent = Arc::new(AtomicU8::new(0));
        let done = percent.clone();
        std::thread::spawn(move || {
            while let Some(answer) = receive(&mut stdout, MAX_ANSWER, Some(&done)).transpose() {
                let last = answer.is_err();
                if sender.send(answer).is_err() || last {
                    break;
                }
            }
        });
        Ok(Worker { process, questions, answers, percent, late: false })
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
        self.percent.store(0, Ordering::Relaxed);
        self.wait(limits)
    }

    fn wait(&mut self, limits: &Limits) -> Result<Vec<u8>, String> {
        let start = Instant::now();
        let answer = loop {
            let answer = self.answers.recv_timeout(Duration::from_millis(50));
            limits.watch.percent.store(self.percent.load(Ordering::Relaxed), Ordering::Relaxed);
            let late = start.elapsed() >= Duration::from_secs(limits.seconds) || limits.watch.stop.load(Ordering::Relaxed);
            if !matches!(answer, Err(RecvTimeoutError::Timeout)) || late {
                break answer;
            }
        };
        self.late &= answer.is_err();
        match answer {
            Ok(Ok(answer)) => Ok(answer),
            Ok(Err(e)) => Err(format!("cannot read the analysis result: {e}")),
            Err(RecvTimeoutError::Disconnected) => Err(self.reason(limits)),
            Err(_) if limits.watch.stop.load(Ordering::Relaxed) => Err("stopped".to_string()),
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
        match self.process.wait() {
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

/// Tells how much is done before the answer, out of 100.
pub fn send_progress(to: &mut impl Write, percent: u8) -> io::Result<()> {
    let mut all = PROGRESS.to_le_bytes().to_vec();
    all.push(percent);
    to.write_all(&all)?;
    to.flush()
}

/// Reads what `send` wrote, or nothing at the end. `percent` receives what comes
/// before from `send_progress`.
pub fn receive(from: &mut impl Read, most: u64, percent: Option<&AtomicU8>) -> io::Result<Option<Vec<u8>>> {
    let size = loop {
        let mut size = [0; 8];
        match from.read_exact(&mut size) {
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            read => read?,
        }
        match (u64::from_le_bytes(size), percent) {
            (PROGRESS, Some(percent)) => {
                let mut now = [0];
                from.read_exact(&mut now)?;
                percent.store(now[0].min(100), Ordering::Relaxed);
            }
            (size, _) => break size,
        }
    };
    if size > most {
        return Err(io::Error::other("it is too large"));
    }
    let mut out = Vec::new();
    from.take(size).read_to_end(&mut out)?;
    if out.len() as u64 == size { Ok(Some(out)) } else { Err(io::ErrorKind::UnexpectedEof.into()) }
}

const ISOLATION_FAILED: i32 = 77;

/// Worker side: gives up every right the analysis does not need, before it
/// reads the file. Returns the remaining arguments.
pub fn enter(mut args: impl Iterator<Item = String>) -> Vec<String> {
    let mut number = || args.next().and_then(|a| a.parse().ok()).unwrap_or(0);
    let (seconds, megabytes) = (number(), number());
    let isolated = args.next().as_deref() != Some("false");
    if isolated {
        if let Err(e) = system::confine_self(&Limits { seconds, megabytes, isolated, watch: Arc::default() }) {
            eprintln!("{e}");
            std::process::exit(ISOLATION_FAILED);
        }
    }
    args.collect()
}

/// What the main process gives next, if it still wants something.
pub fn next() -> io::Result<Option<Vec<u8>>> {
    receive(&mut io::stdin().lock(), u64::MAX, None)
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_comes_before_the_answer() {
        let mut pipe = Vec::new();
        send_progress(&mut pipe, 12).unwrap();
        send_progress(&mut pipe, 255).unwrap();
        send(&mut pipe, b"answer").unwrap();
        let percent = AtomicU8::new(0);
        let mut from = &pipe[..];
        assert_eq!(receive(&mut from, 100, Some(&percent)).unwrap().unwrap(), b"answer");
        assert_eq!(percent.load(Ordering::Relaxed), 100);
        assert!(receive(&mut from, 100, Some(&percent)).unwrap().is_none());
        // Cut in the middle, or where nobody expects it.
        assert!(receive(&mut &pipe[..8], 100, Some(&percent)).is_err());
        assert!(receive(&mut &pipe[..], 100, None).is_err());
    }
}
