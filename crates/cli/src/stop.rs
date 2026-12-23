//! Ctrl+C and polite requests to end: discard what is unfinished, then exit.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use enigmatrix_core::Queue;

static QUEUE: OnceLock<Arc<Queue>> = OnceLock::new();
static STOPPED: AtomicBool = AtomicBool::new(false);

/// Exit code after a stop, the one shells use for Ctrl+C.
pub const EXIT_CODE: u8 = 130;

pub fn requested() -> bool {
    STOPPED.load(Ordering::Relaxed)
}

/// Cancel every file.
pub fn stop(queue: &Queue) {
    STOPPED.store(true, Ordering::Relaxed);
    queue.cancel_all();
    queue.close();
}

/// Stop `queue` when the user or the system asks the program to end.
pub fn listen(queue: &Arc<Queue>) {
    if QUEUE.set(queue.clone()).is_ok() {
        install();
    }
}

fn interrupted() {
    if requested() {
        // Asked twice, so don't wait for a slow disk.
        std::process::exit(EXIT_CODE.into());
    }
    stop(QUEUE.get().expect("set before the handler"));
}

#[cfg(unix)]
fn install() {
    use signal_hook::consts::{SIGINT, SIGTERM};
    if let Ok(mut signals) = signal_hook::iterator::Signals::new([SIGINT, SIGTERM]) {
        std::thread::spawn(move || signals.forever().for_each(|_| interrupted()));
    }
}

#[cfg(windows)]
fn install() {
    use windows_sys::Win32::System::Console::{CTRL_CLOSE_EVENT, SetConsoleCtrlHandler};
    // Windows calls this on a thread of its own, so locking is fine.
    unsafe extern "system" fn handler(event: u32) -> windows_sys::core::BOOL {
        interrupted();
        if event >= CTRL_CLOSE_EVENT {
            // Windows ends the program when this returns, so leave time to clean up.
            std::thread::sleep(std::time::Duration::from_secs(10));
        }
        1
    }
    // SAFETY: the handler is a plain function that lives as long as the program.
    unsafe { SetConsoleCtrlHandler(Some(handler), 1) };
}
