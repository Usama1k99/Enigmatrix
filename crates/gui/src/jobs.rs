//! Long work on its own thread, reporting back to the window.

use std::fs::File;
use std::io::Write;
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use enigmatrix_core as core;

/// Tells the window there's something new to draw.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

pub struct End {
    pub result: Result<(), String>,
    /// What to know about a result that isn't as good as it looks.
    pub note: Option<String>,
    pub seconds: f64,
}

impl End {
    pub fn cancelled(&self) -> bool {
        self.result.as_ref().is_err_and(|e| *e == enigmatrix_core::Error::Cancelled.to_string())
    }
}

/// How far a job with many files is.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Files {
    pub count: usize,
    pub done: usize,
    pub failed: usize,
    /// The file being worked on, and how much of it is done.
    pub name: String,
    pub share: f32,
}

/// The side of a job its thread sees.
#[derive(Default)]
pub struct Reporter {
    done: AtomicU64,
    total: AtomicU64,
    cancelled: AtomicBool,
    files: Mutex<Option<Files>>,
    note: Mutex<Option<String>>,
}

impl Reporter {
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Relaxed)
    }

    /// For many files: how far all of them are together, and which one is next.
    pub fn show(&self, done: u64, total: u64, files: Files) {
        let mut shown = self.files.lock().unwrap();
        self.total.store(total, Relaxed);
        self.done.store(done, Relaxed);
        *shown = Some(files);
    }

    pub fn note(&self, text: String) {
        *self.note.lock().unwrap() = Some(text);
    }

    pub fn progress(&self) -> impl Fn(u64, u64) -> ControlFlow<()> + Sync + '_ {
        |done, total| {
            self.total.store(total, Relaxed);
            // Threads can report out of order.
            self.done.fetch_max(done, Relaxed);
            if self.cancelled.load(Relaxed) { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
        }
    }
}

pub struct Job {
    pub label: String,
    /// Whether it reports blocks, and stops when cancelled.
    pub tracked: bool,
    pub started: Instant,
    reporter: Arc<Reporter>,
    end: Receiver<End>,
}

impl Job {
    pub fn start(
        label: String,
        tracked: bool,
        wake: Wake,
        run: impl FnOnce(&Reporter) -> Result<(), String> + Send + 'static,
    ) -> Self {
        let reporter = Arc::new(Reporter::default());
        let (sender, end) = mpsc::channel();
        let shared = reporter.clone();
        std::thread::spawn(move || {
            let started = Instant::now();
            let result = run(&shared);
            let note = shared.note.lock().unwrap().take();
            let _ = sender.send(End { result, note, seconds: started.elapsed().as_secs_f64() });
            drop(sender);
            wake();
        });
        Job { label, tracked, started: Instant::now(), reporter, end }
    }

    pub fn progress(&self) -> (u64, u64) {
        (self.reporter.done.load(Relaxed), self.reporter.total.load(Relaxed))
    }

    pub fn files(&self) -> Option<Files> {
        self.reporter.files.lock().unwrap().clone()
    }

    pub fn cancel(&self) {
        self.reporter.cancelled.store(true, Relaxed);
    }

    /// The outcome, once it has finished.
    pub fn poll(&self) -> Option<End> {
        match self.end.try_recv() {
            Ok(end) => Some(end),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(self.crashed()),
        }
    }

    pub fn wait(&self) -> End {
        self.end.recv().unwrap_or_else(|_| self.crashed())
    }

    fn crashed(&self) -> End {
        End { result: Err("It stopped unexpectedly".into()), note: None, seconds: self.started.elapsed().as_secs_f64() }
    }
}

struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Seconds to encrypt a 100 MB file.
pub fn benchmark(job: &Reporter, threads: usize) -> Result<f64, String> {
    let file =
        |kind| TempFile(std::env::temp_dir().join(format!("enigmatrix-benchmark-{}.{kind}", std::process::id())));
    let (input, output) = (file("bin"), file("emx"));
    let run = || -> core::Result<f64> {
        let mut data = File::create(&input.0)?;
        // What's in the file makes no difference to the time.
        let block: Vec<u8> = (0..1u32 << 20).map(|i| (i.wrapping_mul(0x9E37_79B1) >> 24) as u8).collect();
        for _ in 0..100 {
            data.write_all(&block)?;
        }
        drop(data);
        let started = Instant::now();
        let options = core::Options { threads, progress: Some(&job.progress()) };
        core::encrypt_file(&input.0, &output.0, b"testing@123", None, options)?;
        Ok(started.elapsed().as_secs_f64())
    };
    run().map_err(|e| e.to_string())
}
