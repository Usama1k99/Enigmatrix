//! Encrypting and decrypting a single file.

use std::ops::ControlFlow;
use std::path::Path;
use std::sync::Mutex;

use crate::queue::{Event, Limits, Outcome, Queue, Task};
use crate::{PublicKey, Result, Secret};

/// Called after each block with (blocks done, blocks in total), from a worker thread
/// but never from two at once. Return [`ControlFlow::Break`] to stop and discard the
/// output.
pub type Progress<'a> = &'a (dyn Fn(u64, u64) -> ControlFlow<()> + Sync);

/// How to run a file operation.
#[derive(Clone, Copy, Default)]
pub struct Options<'a> {
    /// Most threads to use; 0 allows every core. Fewer run when the disk is what
    /// limits the speed.
    pub threads: usize,
    pub progress: Option<Progress<'a>>,
}

/// Encrypt `input` into `output`. With `rsa`, the key is stored in the file for
/// the holder of the private key.
///
/// `output` appears (or is replaced) only once everything has been written.
pub fn encrypt_file(
    input: &Path,
    output: &Path,
    key: &[u8],
    rsa: Option<&PublicKey>,
    options: Options<'_>,
) -> Result<()> {
    run(Task::encrypt(input, output, key, rsa), options).map(drop)
}

/// Decrypt `input` into `output`, which appears only once everything has been written.
///
/// Fails if the key is wrong or the file damaged. Files of format 1 can't always tell,
/// so the [`Outcome`] says whether the output is known to be right.
pub fn decrypt_file(input: &Path, output: &Path, secret: Secret<'_>, options: Options<'_>) -> Result<Outcome> {
    run(Task::decrypt(input, output, secret), options)
}

/// Do one [`Task`], for its settings that the functions above don't have.
pub fn run(task: Task, options: Options<'_>) -> Result<Outcome> {
    let queue = Queue::new(Limits { threads: options.threads, ..Limits::default() });
    queue.add(task)?;
    queue.close();
    let result = Mutex::new(Err(crate::Error::Cancelled));
    queue.run(&|_, event| {
        match event {
            Event::Progress { done, total } => {
                return options.progress.map_or(ControlFlow::Continue(()), |report| report(done, total));
            }
            Event::Finished(outcome) => *result.lock().unwrap() = outcome,
            Event::Started { .. } => {}
        }
        ControlFlow::Continue(())
    });
    result.into_inner().unwrap()
}
