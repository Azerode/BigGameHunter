//! How far the analysis of a program is, for those who wait.

use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

static LISTENER: OnceLock<fn(u8)> = OnceLock::new();
/// What was told last, out of 100.
static LAST: AtomicU8 = AtomicU8::new(0);
/// Held by the only thread that tells something.
static TELLING: Mutex<()> = Mutex::new(());
static COUNT: AtomicUsize = AtomicUsize::new(0);

/// A long part of the work, with what is done before it and after it, out of
/// 100. They come from the time that each part takes on large programs.
#[derive(Debug, Clone, Copy)]
pub struct Part(u8, u8);

pub const READ: Part = Part(0, 13);
pub const SIGNATURES: Part = Part(13, 32);
pub const RESULTS: Part = Part(32, 45);
pub const BODIES: Part = Part(45, 70);
pub const TYPES: Part = Part(70, 84);
pub const TEXT: Part = Part(84, 98);

impl Part {
    /// This many steps of the part are over, out of `total`.
    pub fn reached(self, steps: usize, total: usize) {
        let Some(listener) = LISTENER.get() else { return };
        let Part(from, to) = self;
        let now = from + (usize::from(to - from) * steps.min(total) / total.max(1)) as u8;
        // Some parts are done again, which must not look like going back.
        if LAST.load(Ordering::Relaxed) >= now {
            return;
        }
        let _telling = TELLING.lock().unwrap_or_else(|e| e.into_inner());
        if LAST.fetch_max(now, Ordering::Relaxed) < now {
            listener(now);
        }
    }

    /// Starts to count the steps of the part.
    pub fn start(self) {
        COUNT.store(0, Ordering::Relaxed);
        self.reached(0, 1);
    }

    /// One more step is over.
    pub fn step(self, total: usize) {
        self.reached(COUNT.fetch_add(1, Ordering::Relaxed) + 1, total);
    }
}

/// Calls this each time that one more part out of 100 is over.
pub fn listen(listener: fn(u8)) {
    // The first one stays.
    let _ = LISTENER.set(listener);
}

/// Another analysis starts.
pub fn restart() {
    LAST.store(0, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    static TOLD: Mutex<Vec<u8>> = Mutex::new(Vec::new());

    #[test]
    fn progress_never_goes_back() {
        listen(|n| TOLD.lock().unwrap().push(n));
        // Other tests analyse programs at the same time.
        for _ in 0..2 {
            BODIES.start();
            (0..1000).for_each(|_| BODIES.step(1000));
        }
        TEXT.reached(5, 0);
        TEXT.reached(1, 1);
        let told = TOLD.lock().unwrap();
        assert!(told.contains(&98) && told.iter().all(|n| *n <= 98));
        let once: std::collections::BTreeSet<&u8> = told.iter().collect();
        assert_eq!(once.len(), told.len());
    }
}
