//! Encrypting and decrypting whole files.
//!
//! Every block's place in both files is known up front, so each worker thread
//! reads, transforms and writes its own blocks at their offsets. There is no
//! queue and no reordering, and memory stays the same for any file size: per
//! thread, one block of data plus one subkey per SIMD lane.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::cipher::{Batches, thread_count};
use crate::header::Info;
use crate::{BLOCK_SIZE, Cipher, Direction, Error, Header, PublicKey, Result, Secret};

/// Called after each block with (blocks done, blocks in total), from any worker
/// thread. Return [`ControlFlow::Break`] to stop and discard the output.
pub type Progress<'a> = &'a (dyn Fn(u64, u64) -> ControlFlow<()> + Sync);

/// How to run a file operation.
#[derive(Clone, Copy, Default)]
pub struct Options<'a> {
    /// Worker threads; 0 uses every core.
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
    let source = File::open(input)?;
    let size = source.metadata()?.len();
    let header = Header::for_plaintext(size, rsa.map(|r| r.wrap(key)).transpose()?).to_bytes();
    let job = Job {
        cipher: &Cipher::new(key),
        direction: Direction::Encrypt,
        source: &source,
        source_start: 0,
        source_size: size,
        target_start: header.len() as u64,
        target_size: header.len() as u64 + size.next_multiple_of(BLOCK_SIZE as u64),
        blocks: size.div_ceil(BLOCK_SIZE as u64),
    };
    write_atomically(output, |target| {
        target.set_len(job.target_size)?;
        write_at(target, &header, 0)?;
        job.run(target, options)
    })
}

/// Decrypt `input` into `output`, which appears only once everything has been written.
///
/// The format has no checksum: a wrong key gives garbage, not an error.
pub fn decrypt_file(input: &Path, output: &Path, secret: Secret<'_>, options: Options<'_>) -> Result<()> {
    let source = File::open(input)?;
    let info = Info::of(&source)?;
    let start = info.header.len() as u64;
    let job = Job {
        cipher: &secret.cipher(&info.header)?,
        direction: Direction::Decrypt,
        source: &source,
        source_start: start,
        source_size: start + info.blocks * BLOCK_SIZE as u64,
        target_start: 0,
        target_size: info.plain_size,
        blocks: info.blocks,
    };
    write_atomically(output, |target| {
        target.set_len(job.target_size)?;
        job.run(target, options)
    })
}

struct Job<'a> {
    cipher: &'a Cipher,
    direction: Direction,
    source: &'a File,
    source_start: u64,
    source_size: u64,
    target_start: u64,
    target_size: u64,
    blocks: u64,
}

impl Job<'_> {
    fn run(&self, target: &File, options: Options<'_>) -> Result<()> {
        let threads = thread_count(options.threads);
        // Whole SIMD batches for big files, but let a small file still use its threads.
        let batch = self.cipher.batch().min((self.blocks as usize).div_ceil(threads)).max(1);
        let batches = Batches::new(self.blocks as usize, batch);
        let threads = threads.min((self.blocks as usize).div_ceil(batch));

        let done = AtomicU64::new(0);
        let stop = AtomicBool::new(false);
        let failure = Mutex::new(None);
        let worker = || {
            if let Err(e) = self.work(target, &batches, batch, &stop, &done, options.progress) {
                stop.store(true, Ordering::Relaxed);
                failure.lock().unwrap().get_or_insert(e);
            }
        };
        std::thread::scope(|s| {
            for _ in 1..threads {
                s.spawn(worker);
            }
            worker();
        });
        failure.into_inner().unwrap().map_or(Ok(()), Err)
    }

    fn work(
        &self,
        target: &File,
        batches: &Batches,
        batch: usize,
        stop: &AtomicBool,
        done: &AtomicU64,
        progress: Option<Progress<'_>>,
    ) -> Result<()> {
        let Some(mut range) = batches.take() else { return Ok(()) };
        let mut data = vec![0u8; BLOCK_SIZE];
        let mut work = self.cipher.workspace(batch);
        let transform = self.cipher.transform(self.direction);
        loop {
            let (first, count) = range;
            let mut index = first as u64;
            self.cipher.each_subkey(first as u64, count, &mut work, |key, scratch| {
                if stop.load(Ordering::Relaxed) {
                    return Ok(());
                }
                let offset = index * BLOCK_SIZE as u64;
                let from = self.source_start + offset;
                let have = (self.source_size - from).min(BLOCK_SIZE as u64) as usize;
                read_at(self.source, &mut data[..have], from)?;
                data[have..].fill(0);
                transform.apply(&mut data, key, scratch);
                let to = self.target_start + offset;
                let keep = (self.target_size - to).min(BLOCK_SIZE as u64) as usize;
                write_at(target, &data[..keep], to)?;
                index += 1;
                let done = done.fetch_add(1, Ordering::Relaxed) + 1;
                match progress.map(|p| p(done, self.blocks)) {
                    Some(ControlFlow::Break(())) => Err(Error::Cancelled),
                    _ => Ok(()),
                }
            })?;
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            match batches.take() {
                Some(next) => range = next,
                None => return Ok(()),
            }
        }
    }
}

/// Write through a temporary file next to `path`, so a failed or cancelled run
/// never leaves half a file or destroys the one it was replacing.
fn write_atomically(path: &Path, write: impl FnOnce(&File) -> Result<()>) -> Result<()> {
    // Replace what a symlink points at, not the link.
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if path.is_dir() {
        return Err(io::Error::new(io::ErrorKind::IsADirectory, "The output path is a folder").into());
    }
    let (temp, file) = temp_beside(&path)?;
    let result = write(&file);
    drop(file);
    let result = result.and_then(|()| Ok(fs::rename(&temp, &path)?));
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn temp_beside(path: &Path) -> Result<(PathBuf, File)> {
    let mut n = 0;
    loop {
        let mut name = path.as_os_str().to_owned();
        name.push(format!(".{}-{n}.part", std::process::id()));
        let temp = PathBuf::from(name);
        match OpenOptions::new().write(true).create_new(true).open(&temp) {
            Ok(file) => return Ok((temp, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && n < 1000 => n += 1,
            Err(e) => return Err(e.into()),
        }
    }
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
