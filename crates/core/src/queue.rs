//! Many files on one pool of threads.
//!
//! A thread takes the next few blocks of a file, as many as the CPU hashes side by
//! side, and grows their subkeys. That is most of the work and needs no file access.
//! Then it reads, transforms and writes them one by one. Any number of threads can do
//! this for the same file, but its blocks are written in order: one that is early waits
//! in memory. Order matters on Windows, which first fills any gap that a write leaves
//! behind it with zeros.
//!
//! After that a thread looks for new work in any file, so threads move to where they
//! help and a changed limit takes effect within milliseconds.

use std::collections::{BTreeMap, VecDeque};
use std::fs::File;
use std::io;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::Scope;
use std::time::Instant;

use zeroize::Zeroizing;

use crate::cipher::thread_count;
use crate::file_cipher::{HARDENING_KIB, Keyring};
use crate::output::Output;
use crate::{
    BLOCK_SIZE, Cipher, Direction, Error, FileCipher, Format, Info, PrivateKey, PublicKey, Result, Secret, V2_BLOCK,
    Workspace,
};

/// Files at a time when the caller doesn't say.
const DEFAULT_FILES: usize = 4;
/// What the program needs besides its block buffers, most of it for a moment when it
/// opens a file.
const BASE_MEMORY: usize = (4 << 20) + (HARDENING_KIB as usize) * 1024;

/// How much a [`Queue`] may use at once.
#[derive(Clone, Copy, Debug, Default)]
pub struct Limits {
    /// Most threads for all files together; 0 allows every core.
    pub threads: usize,
    /// Most files at a time; 0 leaves it to the engine.
    pub files: usize,
    /// Roughly the most memory to use, in bytes; 0 for no limit.
    pub memory: usize,
}

/// Names a file in its [`Queue`].
pub type Id = u64;

/// One file to encrypt or decrypt.
pub struct Task {
    input: PathBuf,
    output: PathBuf,
    work: Work,
    format: Format,
    force: bool,
}

enum Work {
    Encrypt { key: Zeroizing<Vec<u8>>, rsa: Option<PublicKey> },
    DecryptWithKey(Zeroizing<Vec<u8>>),
    DecryptWithRsa(PrivateKey),
}

impl Task {
    /// See [`crate::encrypt_file`].
    pub fn encrypt(input: &Path, output: &Path, key: &[u8], rsa: Option<&PublicKey>) -> Self {
        let work = Work::Encrypt { key: key.to_vec().into(), rsa: rsa.cloned() };
        Self::new(input, output, work)
    }

    /// See [`crate::decrypt_file`].
    pub fn decrypt(input: &Path, output: &Path, secret: Secret<'_>) -> Self {
        let work = match secret {
            Secret::Key(key) => Work::DecryptWithKey(key.to_vec().into()),
            Secret::PrivateKey(rsa) => Work::DecryptWithRsa(rsa.clone()),
        };
        Self::new(input, output, work)
    }

    fn new(input: &Path, output: &Path, work: Work) -> Self {
        Task { input: input.into(), output: output.into(), work, format: Format::default(), force: false }
    }

    /// Encrypt into this format instead of the newest.
    pub fn format(mut self, format: Format) -> Self {
        self.format = format;
        self
    }

    /// Decrypt whatever can be decrypted, even if parts are damaged or missing. The
    /// [`Outcome`] says how many. A key that is surely wrong still fails.
    pub fn force(mut self) -> Self {
        self.force = true;
        self
    }
}

/// How a file that finished turned out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outcome {
    /// The output is known to be right. False for files of format 1, which have no sure
    /// check, and if [`Task::force`] made it go on after a failed one.
    pub verified: bool,
    /// Blocks that are wrong or missing. Only [`Task::force`] lets that pass.
    pub damaged_blocks: u64,
}

/// What happens to a file. Events of one file never overlap.
#[derive(Debug)]
pub enum Event {
    Started { blocks: u64 },
    Progress { done: u64, total: u64 },
    Finished(Result<Outcome>),
}

/// Told about every [`Event`], from the worker threads. Returning
/// [`ControlFlow::Break`] on progress cancels that file.
pub type Listener<'a> = &'a (dyn Fn(Id, Event) -> ControlFlow<()> + Sync);

/// Files to encrypt and decrypt with shared threads and memory.
///
/// Everything but [`Queue::run`] can be called at any time from any thread.
pub struct Queue {
    state: Mutex<State>,
    /// There may be something new to do.
    changed: Condvar,
    /// A block was written, which may let an early one go ahead.
    written: Condvar,
    plan: Plan,
    /// Write the blocks of a file in order. Windows needs it, others are faster without.
    ordered: bool,
    /// None if the system has no random numbers, which every file then reports.
    keyring: Option<Keyring>,
}

/// What follows from the memory limit.
struct Plan {
    /// Blocks of format 1 that a thread hashes side by side, with a subkey in memory for
    /// each.
    lanes: usize,
    /// While there are files of format 1.
    matrix: Share,
    /// While there are none. Those of format 2 need no subkeys.
    stream: Share,
    /// Passwords to turn into keys at a time.
    passwords: usize,
}

struct Share {
    threads: usize,
    /// Block buffers over all files, besides one for the next block of each.
    buffers: usize,
}

struct State {
    limits: Limits,
    waiting: VecDeque<(Id, Task)>,
    /// Files cancelled before they started.
    dropped: Vec<Id>,
    active: Vec<Active>,
    /// Files being opened or put in place, which still count as active.
    busy_files: Vec<(Id, PathBuf)>,
    cancelled: Vec<Id>,
    closed: bool,
    next_id: Id,
    working: usize,
    idle: usize,
    threads: usize,
    /// Block buffers in use, and spare ones.
    used: usize,
    buffers: Vec<Vec<u8>>,
    workspaces: Vec<Workspace>,
    panicked: bool,
}

struct Active {
    id: Id,
    job: Arc<Job>,
    /// Next block to hand out.
    next: u64,
    /// Blocks written, and those the listener knows of.
    written: u64,
    reported: u64,
    writing: bool,
    reporting: bool,
    /// Finished blocks waiting for their turn to be written.
    ready: BTreeMap<u64, Vec<u8>>,
    /// Threads working on this file.
    threads: usize,
    pace: Pace,
    /// Blocks that failed their check, if that's no reason to stop.
    damaged: u64,
    failure: Option<Error>,
}

struct Job {
    cipher: FileCipher,
    source: File,
    source_side: Side,
    output: Output,
    output_path: PathBuf,
    target_side: Side,
    blocks: u64,
    /// Blocks that were cut off.
    missing: u64,
}

/// Where the blocks are in one of the two files.
struct Side {
    start: u64,
    /// Bytes from one block to the next.
    stride: usize,
    /// Where the last block ends.
    end: u64,
}

impl Side {
    /// Where a block starts, and how much of it there is.
    fn block(&self, index: u64) -> (u64, usize) {
        let at = self.start + index * self.stride as u64;
        (at, self.end.saturating_sub(at).min(self.stride as u64) as usize)
    }
}

/// Seconds per block that reading, transforming and writing a file take, lately.
#[derive(Default)]
struct Pace([f64; 3]);

const READ: usize = 0;
const TRANSFORM: usize = 1;
const WRITE: usize = 2;

impl Pace {
    fn note(&mut self, stage: usize, seconds: f64) {
        let old = &mut self.0[stage];
        *old = if *old == 0.0 { seconds } else { *old * 0.9 + seconds * 0.1 };
    }

    /// Threads that keep the disk busy; more would only wait for it.
    fn threads(&self, ordered: bool) -> usize {
        let [read, transform, write] = self.0;
        if write == 0.0 {
            return 2; // enough to find out
        }
        let useful = ((read + transform + write) / read.max(write).max(1e-9)).ceil() as usize;
        // Where threads don't take turns to write, two can share the disk.
        if ordered { useful + 1 } else { 2 * useful + 1 }
    }
}

#[derive(Clone, Copy)]
enum Step {
    /// Transform the next blocks of this file.
    Blocks(Id),
    /// Open the first waiting file.
    Start,
    /// Tell the listener about a file cancelled before it started.
    Dropped(Id),
    /// Clear away a cancelled file that no thread works on.
    Clear(Id),
}

impl Queue {
    pub fn new(limits: Limits) -> Self {
        let plan = Plan::new(&limits);
        Queue {
            ordered: cfg!(windows),
            keyring: Keyring::new(plan.passwords).ok(),
            plan,
            changed: Condvar::new(),
            written: Condvar::new(),
            state: Mutex::new(State {
                limits,
                waiting: VecDeque::new(),
                dropped: Vec::new(),
                active: Vec::new(),
                busy_files: Vec::new(),
                cancelled: Vec::new(),
                closed: false,
                next_id: 0,
                working: 0,
                idle: 0,
                threads: 0,
                used: 0,
                buffers: Vec::new(),
                workspaces: Vec::new(),
                panicked: false,
            }),
        }
    }

    /// Add a file. It starts when there is room for it, in the order added.
    ///
    /// Fails if another unfinished file has the same output.
    pub fn add(&self, mut task: Task) -> Result<Id> {
        task.output = std::path::absolute(&task.output)?;
        let mut state = self.lock();
        if state.outputs().any(|path| same_path(path, &task.output)) {
            return Err(Error::OutputInUse);
        }
        let id = state.next_id;
        state.next_id += 1;
        state.waiting.push_back((id, task));
        drop(state);
        self.changed.notify_all();
        Ok(id)
    }

    /// Stop a file and discard its output. Files that already finished stay as they are.
    pub fn cancel(&self, id: Id) {
        let mut state = self.lock();
        if let Some(at) = state.waiting.iter().position(|(waiting, _)| *waiting == id) {
            state.waiting.remove(at);
            state.dropped.push(id);
        } else if let Some(file) = state.active.iter_mut().find(|f| f.id == id) {
            file.failure.get_or_insert(Error::Cancelled);
        } else if state.busy_files.iter().any(|(busy, _)| *busy == id) {
            state.cancelled.push(id);
        }
        drop(state);
        self.changed.notify_all();
        self.written.notify_all();
    }

    pub fn cancel_all(&self) {
        let state = self.lock();
        let ids: Vec<Id> = (state.waiting.iter().map(|(id, _)| *id))
            .chain(state.active.iter().map(|f| f.id))
            .chain(state.busy_files.iter().map(|(id, _)| *id))
            .collect();
        drop(state);
        ids.into_iter().for_each(|id| self.cancel(id));
    }

    /// Change the most threads for all files together, from the next chunk on; 0 allows
    /// every core.
    pub fn set_threads(&self, threads: usize) {
        self.lock().limits.threads = threads;
        self.changed.notify_all();
    }

    /// Change the most files at a time. Files that already started continue.
    pub fn set_files(&self, files: usize) {
        self.lock().limits.files = files;
        self.changed.notify_all();
    }

    /// Let [`Queue::run`] return once every file is done. Files can still be added
    /// until it does.
    pub fn close(&self) {
        self.lock().closed = true;
        self.changed.notify_all();
    }

    /// Work through the files, on this thread and as many others as help, until the
    /// queue is closed and empty.
    pub fn run(&self, listener: Listener<'_>) {
        self.lock().threads = 1;
        std::thread::scope(|scope| self.work(scope, listener));
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // A panic elsewhere ends `run`; the state itself is always consistent.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The most useful thing to do now, if a thread may do it.
    fn next(&self, state: &State) -> Option<Step> {
        if let Some(id) = state.dropped.first() {
            return Some(Step::Dropped(*id));
        }
        if let Some(file) = state.active.iter().find(|f| f.threads == 0 && f.failure.is_some()) {
            return Some(Step::Clear(file.id));
        }
        if state.working >= state.thread_limit(&self.plan) {
            return None;
        }
        let files = if state.limits.files == 0 { DEFAULT_FILES } else { state.limits.files };
        let open = state.active.len() + state.busy_files.len();
        let start = (open < files && !state.waiting.is_empty()).then_some(Step::Start);
        // Threads get in each other's way less on different files.
        if start.is_some() && open < state.thread_limit(&self.plan) {
            return start;
        }
        let next = (state.active.iter())
            .filter(|f| f.failure.is_none() && f.next < f.job.blocks && f.threads < f.pace.threads(self.ordered))
            .min_by_key(|f| f.threads);
        next.map(|file| Step::Blocks(file.id)).or(start)
    }

    /// Call after anything that may have made work available.
    fn wake<'s>(&'s self, state: &mut State, scope: &'s Scope<'s, '_>, listener: Listener<'s>) {
        if self.next(state).is_none() {
            return;
        }
        if state.idle > 0 {
            self.changed.notify_one();
        } else if state.threads < state.thread_limit(&self.plan) {
            state.threads += 1;
            scope.spawn(move || self.work(scope, listener));
        }
    }

    fn work<'s>(&'s self, scope: &'s Scope<'s, '_>, listener: Listener<'s>) {
        /// Lets the other threads end if this one panics.
        struct Alarm<'q>(&'q Queue);
        impl Drop for Alarm<'_> {
            fn drop(&mut self) {
                if std::thread::panicking() {
                    self.0.lock().panicked = true;
                    self.0.changed.notify_all();
                    self.0.written.notify_all();
                }
            }
        }
        let _alarm = Alarm(self);

        let mut state = self.lock();
        loop {
            if state.panicked || state.finished() {
                self.changed.notify_all();
                return;
            }
            let Some(step) = self.next(&state) else {
                state.idle += 1;
                state = self.changed.wait(state).unwrap_or_else(|e| e.into_inner());
                state.idle -= 1;
                continue;
            };
            state.working += 1;
            match step {
                Step::Blocks(id) => {
                    let file = state.file(id);
                    let first = file.next;
                    file.next = (first + file.job.cipher.batch() as u64).min(file.job.blocks);
                    file.threads += 1;
                    self.wake(&mut state, scope, listener);
                    self.blocks(state, id, first, listener);
                }
                Step::Start => {
                    let (id, task) = state.waiting.pop_front().expect("`next` saw it");
                    state.busy_files.push((id, task.output.clone()));
                    self.wake(&mut state, scope, listener);
                    drop(state);
                    self.start(id, task, listener);
                }
                Step::Dropped(id) => {
                    state.dropped.retain(|dropped| *dropped != id);
                    self.wake(&mut state, scope, listener);
                    drop(state);
                    let _ = listener(id, Event::Finished(Err(Error::Cancelled)));
                }
                Step::Clear(id) => self.retire(state, id, listener),
            }
            state = self.lock();
            state.working -= 1;
            self.wake(&mut state, scope, listener);
        }
    }

    fn start(&self, id: Id, task: Task, listener: Listener<'_>) {
        let keyring = self.keyring.as_ref().ok_or_else(|| io::Error::other("No random numbers").into());
        let job = keyring.and_then(|keyring| Job::open(task, self.plan.lanes, keyring));
        if let Ok(job) = &job {
            let _ = listener(id, Event::Started { blocks: job.blocks });
        }
        let mut state = self.lock();
        if state.closed && state.waiting.is_empty() {
            self.keyring.iter().for_each(Keyring::last_file);
        }
        let failure = state.take_cancelled(id).then_some(Error::Cancelled);
        match job {
            Ok(job) if failure.is_none() && job.blocks > 0 => {
                state.busy_files.retain(|(busy, _)| *busy != id);
                state.active.push(Active {
                    id,
                    job: Arc::new(job),
                    next: 0,
                    written: 0,
                    reported: 0,
                    writing: false,
                    reporting: false,
                    ready: BTreeMap::new(),
                    threads: 0,
                    pace: Pace::default(),
                    damaged: 0,
                    failure: None,
                });
            }
            job => {
                drop(state);
                self.finish(id, job.and_then(|job| failure.map_or(Ok((job, 0)), Err)), listener);
            }
        }
    }

    /// Take the next batch of blocks through.
    fn blocks(&self, mut state: MutexGuard<'_, State>, id: Id, first: u64, listener: Listener<'_>) {
        let job = state.file(id).job.clone();
        if !state.any_matrix() {
            state.workspaces.clear(); // the others hardly need any
        }
        let workspace = state.workspaces.pop();
        drop(state);

        let count = (job.blocks - first).min(job.cipher.batch() as u64) as usize;
        let mut workspace = workspace.unwrap_or_default();
        let mut index = first;
        let begun = Instant::now();
        let mut hashing = None;
        // The only failure is that the file has failed elsewhere, which it remembers.
        let _ = job.cipher.each_subkey(first, count, &mut workspace, |subkey| {
            let hashed = *hashing.get_or_insert_with(|| begun.elapsed().as_secs_f64() / count as f64);
            let mut data = self.buffer(id, index)?;
            data.resize(job.cipher.stored_len(index), 0);
            let begun = Instant::now();
            let result = job.read(index, &mut data);
            let read = begun.elapsed().as_secs_f64();
            let result = result.and_then(|()| job.cipher.block(index, &mut data, subkey));
            let transform = begun.elapsed().as_secs_f64() - read + hashed;

            let mut state = self.lock();
            let file = state.file(id);
            file.pace.note(READ, read);
            file.pace.note(TRANSFORM, transform);
            match result {
                Ok(intact) => file.damaged += !intact as u64,
                Err(e) => drop(file.failure.get_or_insert(e)),
            }
            if self.ordered {
                file.ready.insert(index, data);
                self.write_ready(state, id, &job, listener);
            } else {
                drop(self.write(state, id, &job, index, data, listener));
            }
            index += 1;
            Ok(())
        });

        let mut state = self.lock();
        state.workspaces.push(workspace);
        let file = state.file(id);
        file.threads -= 1;
        drop(job);
        let over = file.failure.is_some() || file.reported == file.job.blocks;
        if file.threads == 0 && over {
            self.retire(state, id, listener);
        }
    }

    /// A buffer for block `index`. Waits if too many are in use, unless this block is
    /// the next to be written and so the one that frees others.
    fn buffer(&self, id: Id, index: u64) -> Result<Vec<u8>> {
        let mut state = self.lock();
        loop {
            let file = state.file(id);
            if file.failure.is_some() {
                return Err(Error::Cancelled);
            }
            let next = file.written == index || !self.ordered;
            if next || state.used < state.buffer_limit(&self.plan) {
                break;
            }
            state = self.written.wait(state).unwrap_or_else(|e| e.into_inner());
            if state.panicked {
                return Err(Error::Cancelled);
            }
        }
        state.used += 1;
        let buffer = state.buffers.pop();
        drop(state);
        Ok(buffer.unwrap_or_default())
    }

    /// Write a block, unless the file failed, and report the progress.
    fn write<'q>(
        &'q self,
        mut state: MutexGuard<'q, State>,
        id: Id,
        job: &Job,
        index: u64,
        data: Vec<u8>,
        listener: Listener<'_>,
    ) -> MutexGuard<'q, State> {
        if state.file(id).failure.is_none() {
            drop(state);
            let begun = Instant::now();
            let result = job.write(index, &data);
            let took = begun.elapsed().as_secs_f64();
            state = self.lock();
            let file = state.file(id);
            file.pace.note(WRITE, took);
            match result {
                Ok(()) => file.written += 1,
                Err(e) => drop(file.failure.get_or_insert(e)),
            }
        }
        state.used -= 1;
        state.buffers.push(data);
        self.written.notify_all();

        if state.file(id).reporting {
            return state;
        }
        state.file(id).reporting = true;
        while state.file(id).reported < state.file(id).written && state.file(id).failure.is_none() {
            let file = state.file(id);
            file.reported += 1;
            let progress = Event::Progress { done: file.reported, total: job.blocks };
            drop(state);
            let answer = listener(id, progress);
            state = self.lock();
            if answer.is_break() {
                state.file(id).failure.get_or_insert(Error::Cancelled);
            }
        }
        state.file(id).reporting = false;
        state
    }

    /// Write the blocks whose turn it is, unless another thread is doing that. It will
    /// see the ones this thread added.
    fn write_ready<'q>(&'q self, mut state: MutexGuard<'q, State>, id: Id, job: &Job, listener: Listener<'_>) {
        if state.file(id).writing {
            return;
        }
        state.file(id).writing = true;
        loop {
            let file = state.file(id);
            let failed = file.failure.is_some();
            let index = file.written;
            let next = if failed { file.ready.pop_first().map(|(_, data)| data) } else { file.ready.remove(&index) };
            let Some(data) = next else { break };
            state = self.write(state, id, job, index, data, listener);
        }
        state.file(id).writing = false;
    }

    /// Take a file that no thread works on any more off the list and finish it.
    fn retire(&self, mut state: MutexGuard<'_, State>, id: Id, listener: Listener<'_>) {
        let at = state.active.iter().position(|f| f.id == id).expect("still active");
        let file = state.active.remove(at);
        state.used -= file.ready.len();
        state.busy_files.push((id, file.job.output_path.clone()));
        drop(state);
        let job = Arc::into_inner(file.job).expect("no thread is left on it");
        self.finish(id, file.failure.map_or(Ok((job, file.damaged)), Err), listener);
    }

    fn finish(&self, id: Id, job: Result<(Job, u64)>, listener: Listener<'_>) {
        let result = job.and_then(|(job, damaged)| {
            let damaged_blocks = damaged + job.missing;
            let verified = job.cipher.trusted() && damaged_blocks == 0;
            job.output.finish().map(|()| Outcome { verified, damaged_blocks })
        });
        let mut state = self.lock();
        state.busy_files.retain(|(busy, _)| *busy != id);
        state.take_cancelled(id);
        drop(state);
        // Last, so that the listener can add a file with the same output.
        let _ = listener(id, Event::Finished(result));
    }
}

impl State {
    fn any_matrix(&self) -> bool {
        self.active.iter().any(|file| file.job.cipher.header().format() == Format::V1)
    }

    fn share<'p>(&self, plan: &'p Plan) -> &'p Share {
        if self.any_matrix() { &plan.matrix } else { &plan.stream }
    }

    fn thread_limit(&self, plan: &Plan) -> usize {
        thread_count(self.limits.threads).min(self.share(plan).threads)
    }

    fn buffer_limit(&self, plan: &Plan) -> usize {
        // More of them made nothing faster.
        self.thread_limit(plan).min(self.share(plan).buffers)
    }

    fn finished(&self) -> bool {
        self.closed
            && self.waiting.is_empty()
            && self.dropped.is_empty()
            && self.active.is_empty()
            && self.busy_files.is_empty()
    }

    fn outputs(&self) -> impl Iterator<Item = &Path> {
        (self.waiting.iter().map(|(_, task)| task.output.as_path()))
            .chain(self.active.iter().map(|f| f.job.output_path.as_path()))
            .chain(self.busy_files.iter().map(|(_, path)| path.as_path()))
    }

    fn file(&mut self, id: Id) -> &mut Active {
        self.active.iter_mut().find(|f| f.id == id).expect("a file stays while a thread works on it")
    }

    fn take_cancelled(&mut self, id: Id) -> bool {
        let before = self.cancelled.len();
        self.cancelled.retain(|c| *c != id);
        self.cancelled.len() != before
    }
}

impl Plan {
    /// The fastest arrangement within the memory limit.
    fn new(limits: &Limits) -> Self {
        let all = || Share { threads: usize::MAX, buffers: usize::MAX };
        if limits.memory == 0 {
            let lanes = Cipher::lane_counts().last().expect("at least one");
            return Plan { lanes, matrix: all(), stream: all(), passwords: DEFAULT_FILES };
        }
        let cores = thread_count(0);
        let password = HARDENING_KIB as usize * 1024;
        let memory = limits.memory.saturating_sub(BASE_MEMORY);
        // Only what the threads leave goes to more passwords at a time.
        let spare = memory.saturating_sub(cores * 2 * V2_BLOCK) / password;
        let more_passwords = spare.min(DEFAULT_FILES - 1);
        let memory = memory - more_passwords * password;

        let threads = (memory / (2 * V2_BLOCK)).clamp(1, cores);
        let stream = Share { threads, buffers: memory / V2_BLOCK };
        let blocks = memory / BLOCK_SIZE;
        let shares = Cipher::lane_counts().filter_map(|lanes| {
            let threads = (blocks / (lanes + 2)).min(cores);
            (threads > 0).then(|| (lanes, Share { threads, buffers: blocks - threads * lanes }))
        });
        // A thread with 1, 4 or 8 lanes does about 300, 600 or 1000 MB/s.
        let speed = |(lanes, share): &(usize, Share)| share.threads.min(thread_count(limits.threads)) * (lanes + 2);
        let (lanes, matrix) = shares.max_by_key(speed).unwrap_or((1, Share { threads: 1, buffers: 0 }));
        Plan { lanes, matrix, stream, passwords: 1 + more_passwords }
    }
}

impl Job {
    fn open(task: Task, lanes: usize, keyring: &Keyring) -> Result<Self> {
        let source = File::open(&task.input)?;
        let force = task.force;
        let (cipher, missing) = match &task.work {
            Work::Encrypt { key, rsa } => {
                let size = source.metadata()?.len();
                let rsa = rsa.as_ref();
                (FileCipher::encrypt_with(size, key, rsa, task.format, keyring, Some(lanes))?, 0)
            }
            Work::DecryptWithKey(key) => Self::decryption(&source, Secret::Key(key), force, lanes, keyring)?,
            Work::DecryptWithRsa(rsa) => Self::decryption(&source, Secret::PrivateKey(rsa), force, lanes, keyring)?,
        };
        let blocks = cipher.blocks();
        let plain = Side { start: 0, stride: cipher.block_size(), end: cipher.plain_size() };
        // If the first block is a shorter one, there is no other.
        let stride = (cipher.offset(1.min(blocks)) - cipher.offset(0)) as usize;
        let encrypted = |end| Side { start: cipher.offset(0), stride, end };
        let encrypting = cipher.direction() == Direction::Encrypt;
        let (source_side, target_side) = if encrypting {
            (plain, encrypted(cipher.offset(blocks)))
        } else {
            // Shorter than its blocks if it was cut off.
            (encrypted(cipher.offset(blocks).min(source.metadata()?.len())), plain)
        };
        let output = Output::create(&task.output, target_side.end)?;
        if encrypting {
            write_at(output.file(), &cipher.header().to_bytes(), 0)?;
        }
        Ok(Job { cipher, source, source_side, output, output_path: task.output, target_side, blocks, missing })
    }

    fn decryption(
        source: &File,
        secret: Secret<'_>,
        force: bool,
        lanes: usize,
        keyring: &Keyring,
    ) -> Result<(FileCipher, u64)> {
        let info = Info::of(source, force)?;
        let cipher = FileCipher::decrypt_with(&info, secret, force, keyring, Some(lanes))?;
        if cipher.last_block_tells() && !force {
            let mut last = vec![0; BLOCK_SIZE];
            read_at(source, &mut last, cipher.offset(info.blocks - 1))?;
            cipher.check_last_block(&mut last)?;
        }
        Ok((cipher, info.missing))
    }

    /// Read a block, with zeros after the end of the file.
    fn read(&self, index: u64, data: &mut [u8]) -> Result<()> {
        let (at, have) = self.source_side.block(index);
        read_at(&self.source, &mut data[..have], at)?;
        data[have..].fill(0);
        Ok(())
    }

    fn write(&self, index: u64, data: &[u8]) -> Result<()> {
        let (at, keep) = self.target_side.block(index);
        Ok(write_at(self.output.file(), &data[..keep], at)?)
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    let fold = |p: &Path| p.to_string_lossy().to_lowercase();
    if cfg!(windows) { fold(a) == fold(b) } else { a == b }
}

#[cfg(unix)]
fn read_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, buf, offset)
}

#[cfg(unix)]
fn write_at(file: &File, buf: &[u8], offset: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::write_all_at(file, buf, offset)
}

#[cfg(windows)]
fn read_at(file: &File, mut buf: &mut [u8], mut offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        match file.seek_read(buf, offset) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                buf = &mut buf[n..];
                offset += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(windows)]
fn write_at(file: &File, mut buf: &[u8], mut offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        match file.seek_write(buf, offset) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => {
                buf = &buf[n..];
                offset += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::fs;

    use super::*;
    use crate::decrypt_bytes;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("enigmatrix-queue-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn any_order_limit_and_memory_give_the_same_files() {
        let dir = folder("same");
        let sizes = [0, 1, BLOCK_SIZE - 1, BLOCK_SIZE, BLOCK_SIZE + 1, 13 * BLOCK_SIZE + 5];
        for ordered in [true, false] {
            for (threads, files, memory) in [(1, 1, 1), (3, 2, 30 << 20), (8, 9, 60 << 20), (0, 0, 0)] {
                let mut queue = Queue::new(Limits { threads, files, memory });
                queue.ordered = ordered;
                let mut names = HashMap::new();
                for size in sizes {
                    let (input, output) = (dir.join(format!("{size}")), dir.join(format!("{size}.emx")));
                    fs::write(&input, (0..size).map(|i| ((i * 7) >> 3) as u8).collect::<Vec<_>>()).unwrap();
                    let format = if size % 2 == 0 { Format::V2 } else { Format::V1 };
                    let task = Task::encrypt(&input, &output, b"test key", None).format(format);
                    names.insert(queue.add(task).unwrap(), size);
                }
                queue.close();
                let done = Mutex::new(HashMap::new());
                queue.run(&|id, event| {
                    let mut done = done.lock().unwrap();
                    match event {
                        Event::Started { blocks } => assert_eq!(done.insert(id, (0, blocks)), None),
                        Event::Progress { done: now, total } => {
                            let before = done.insert(id, (now, total)).unwrap();
                            assert_eq!(before, (now - 1, total), "every block is reported once, in order");
                        }
                        Event::Finished(result) => {
                            result.unwrap();
                            assert_eq!(done[&id].0, done[&id].1);
                        }
                    }
                    ControlFlow::Continue(())
                });
                assert_eq!(done.into_inner().unwrap().len(), sizes.len());
                for size in sizes {
                    let encrypted = fs::read(dir.join(format!("{size}.emx"))).unwrap();
                    let plain = decrypt_bytes(encrypted, Secret::Key(b"test key"), 0).unwrap();
                    assert!(plain == fs::read(dir.join(format!("{size}"))).unwrap(), "{size} bytes");
                }
            }
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_slow_disk_gets_few_threads() {
        let threads = |read, transform, write| Pace([read, transform, write]).threads(true);
        assert_eq!(threads(0.010, 0.001, 0.010), 4, "the disk takes most of the time");
        assert_eq!(threads(0.0001, 0.0009, 0.0002), 7, "the CPU does");
        assert_eq!(threads(0.001, 0.0, 0.0), 2, "not known yet");
    }

    #[test]
    fn memory_limits() {
        for megabytes in 1..200 {
            let plan = Plan::new(&Limits { memory: megabytes << 20, ..Limits::default() });
            assert!(plan.matrix.threads > 0);
            // The three blocks are the least that works.
            assert!(plan.stream.threads > 0);
            let left = (megabytes << 20usize).saturating_sub(BASE_MEMORY + (plan.passwords - 1) * (19 << 20));
            let matrix = plan.matrix.threads * plan.lanes + plan.matrix.buffers;
            assert!(matrix * BLOCK_SIZE <= left.max(3 * BLOCK_SIZE), "{megabytes} MB");
            assert!(plan.stream.buffers * V2_BLOCK <= left, "{megabytes} MB");
        }
    }

    #[test]
    fn limits_change_while_it_runs() {
        let dir = folder("limits");
        let input = dir.join("big");
        File::create(&input).unwrap().set_len(400 * BLOCK_SIZE as u64).unwrap();
        let queue = Queue::new(Limits { threads: 1, ..Limits::default() });
        queue.add(Task::encrypt(&input, &dir.join("out"), b"test key", None)).unwrap();
        queue.close();
        let working = Mutex::new((0, 0));
        queue.run(&|_, event| {
            if let Event::Progress { done, .. } = event {
                let now = queue.lock().working;
                let mut most = working.lock().unwrap();
                match done {
                    ..100 => most.0 = now.max(most.0),
                    100 => queue.set_threads(3),
                    101..250 => most.1 = now.max(most.1),
                    250 => queue.set_threads(1),
                    // By now the others have finished what they had.
                    300.. => assert_eq!(now, 1),
                    _ => {}
                }
            }
            ControlFlow::Continue(())
        });
        assert_eq!(working.into_inner().unwrap(), (1, thread_count(3)));
        fs::remove_dir_all(dir).unwrap();
    }

    /// Decrypt one file with a queue of its own.
    fn decrypt(ordered: bool, input: &Path, output: &Path, key: &[u8], force: bool) -> Result<Outcome> {
        let task = Task::decrypt(input, output, Secret::Key(key));
        let mut queue = Queue::new(Limits::default());
        queue.ordered = ordered;
        queue.add(if force { task.force() } else { task }).unwrap();
        queue.close();
        let result = Mutex::new(None);
        queue.run(&|_, event| {
            if let Event::Finished(outcome) = event {
                *result.lock().unwrap() = Some(outcome);
            }
            ControlFlow::Continue(())
        });
        result.into_inner().unwrap().unwrap()
    }

    /// Antivirus programs make copies that are gone within a millisecond, but still listed.
    fn files_in(dir: &Path) -> usize {
        fs::read_dir(dir).unwrap().filter(|f| f.as_ref().unwrap().path().exists()).count()
    }

    #[test]
    fn wrong_passwords_and_damage() {
        let dir = folder("damage");
        let [plain, enc, bad, out] = ["plain", "enc", "bad", "out"].map(|name| dir.join(name));
        let data: Vec<u8> = (0..20 * V2_BLOCK + 77).map(|i| ((i * 7) >> 3) as u8).collect();
        fs::write(&plain, &data).unwrap();
        fs::write(&out, b"finished earlier").unwrap();
        let encrypt = |format| {
            let queue = Queue::new(Limits::default());
            queue.add(Task::encrypt(&plain, &enc, b"test key", None).format(format)).unwrap();
            queue.close();
            queue.run(&|_, _| ControlFlow::Continue(()));
            fs::read(&enc).unwrap()
        };
        let stored = V2_BLOCK + 16;
        for ordered in [true, false] {
            let good = encrypt(Format::V2);
            let decrypt = |key: &[u8], force| decrypt(ordered, &bad, &out, key, force);
            fs::write(&bad, &good).unwrap();
            for force in [false, true] {
                assert!(matches!(decrypt(b"wrong key", force), Err(Error::WrongPassword)));
            }

            let mut changed = good.clone();
            changed[96 + 13 * stored + 1000] ^= 1;
            fs::write(&bad, &changed).unwrap();
            assert!(matches!(decrypt(b"test key", false), Err(Error::Damaged { block: Some(14) })));
            fs::write(&bad, &good[..96 + 18 * stored + 500]).unwrap();
            assert!(matches!(decrypt(b"test key", false), Err(Error::Damaged { block: None })));
            assert_eq!(fs::read(&out).unwrap(), b"finished earlier");

            // Forced, one wrong byte costs one byte, and a cut file keeps what's there.
            fs::write(&bad, &changed).unwrap();
            assert_eq!(decrypt(b"test key", true).unwrap(), Outcome { verified: false, damaged_blocks: 1 });
            let saved = fs::read(&out).unwrap();
            assert_eq!((saved.len(), saved.iter().zip(&data).filter(|(a, b)| a != b).count()), (data.len(), 1));
            fs::write(&bad, &good[..96 + 18 * stored + 500]).unwrap();
            assert_eq!(decrypt(b"test key", true).unwrap(), Outcome { verified: false, damaged_blocks: 3 });
            let saved = fs::read(&out).unwrap();
            // What is there of the block that was cut is right too.
            let left = 18 * V2_BLOCK + 500;
            assert!(saved.len() == left && saved == data[..left]);
            // Damage in the header: to the size, to the key check, and to the checksum.
            for at in [9, 13, 60, 80, 90] {
                let mut changed = good.clone();
                changed[at] ^= 0x40;
                fs::write(&bad, &changed).unwrap();
                assert!(matches!(decrypt(b"test key", false), Err(Error::Damaged { block: None })));
                assert_eq!(decrypt(b"test key", true).unwrap(), Outcome { verified: false, damaged_blocks: 0 });
                assert!(fs::read(&out).unwrap()[..data.len()] == data, "byte {at}");
            }
            fs::write(&bad, &good).unwrap();
            assert_eq!(decrypt(b"test key", true).unwrap(), Outcome { verified: true, damaged_blocks: 0 });

            fs::write(&bad, encrypt(Format::V1)).unwrap();
            assert!(matches!(decrypt(b"wrong key", false), Err(Error::WrongPasswordOrDamaged)));
            assert!(fs::read(&out).unwrap() == data);
            assert_eq!(decrypt(b"wrong key", true).unwrap(), Outcome { verified: false, damaged_blocks: 0 });
            assert!(fs::read(&out).unwrap() != data);
            assert_eq!(decrypt(b"test key", false).unwrap(), Outcome { verified: false, damaged_blocks: 0 });
            assert!(fs::read(&out).unwrap() == data);
            fs::write(&bad, &encrypt(Format::V1)[..9 + 2 * BLOCK_SIZE + 5]).unwrap();
            assert!(matches!(decrypt(b"test key", false), Err(Error::NotEncrypted)));
            assert_eq!(decrypt(b"test key", true).unwrap(), Outcome { verified: false, damaged_blocks: 1 });
            let saved = fs::read(&out).unwrap();
            assert!(saved.len() == 3 * BLOCK_SIZE && saved[..2 * BLOCK_SIZE] == data[..2 * BLOCK_SIZE]);
            fs::write(&out, b"finished earlier").unwrap();
        }
        assert_eq!(files_in(&dir), 4, "no temporary files");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failure_or_cancelled_file_leaves_the_others_alone() {
        let dir = folder("failure");
        let input = dir.join("big");
        File::create(&input).unwrap().set_len(60 * BLOCK_SIZE as u64).unwrap();
        for ordered in [true, false] {
            let mut queue = Queue::new(Limits { files: 3, ..Limits::default() });
            queue.ordered = ordered;
            let add = |input: &Path, output| queue.add(Task::encrypt(input, &dir.join(output), b"test key", None));
            let good = add(&input, "good").unwrap();
            let cancelled = add(&input, "cancelled").unwrap();
            let missing = add(&dir.join("missing"), "missing.emx").unwrap();
            let waiting = add(&input, "waiting").unwrap();
            assert!(matches!(add(&input, "good"), Err(Error::OutputInUse)));
            queue.close();
            queue.cancel(waiting);
            let results = Mutex::new(HashMap::new());
            queue.run(&|id, event| {
                if let Event::Finished(result) = event {
                    results.lock().unwrap().insert(id, result.map(drop).map_err(|e| e.code()));
                } else if matches!(event, Event::Progress { done: 5, .. }) && id == cancelled {
                    return ControlFlow::Break(());
                }
                ControlFlow::Continue(())
            });
            let results = results.into_inner().unwrap();
            assert_eq!(results[&good], Ok(()));
            assert_eq!(results[&cancelled], Err("cancelled"));
            assert_eq!(results[&waiting], Err("cancelled"));
            assert_eq!(results[&missing], Err("io"));
            assert_eq!(files_in(&dir), 2, "only the input and the good output");
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
