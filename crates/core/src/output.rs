//! Files that appear only once they are complete, and that the OS deletes if the
//! process dies before that.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::Result;

/// An output file being written. Dropping it before [`Output::finish`] discards it
/// and leaves whatever is at `path` alone.
pub(crate) struct Output {
    path: PathBuf,
    /// None while the file has no name (Linux).
    temp: Option<PathBuf>,
    file: Option<File>,
}

impl Output {
    pub(crate) fn create(path: &Path, size: u64) -> Result<Self> {
        // Replace what a symlink points at, not the link.
        let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if path.is_dir() {
            return Err(io::Error::new(io::ErrorKind::IsADirectory, "The output path is a folder").into());
        }
        let this = match unnamed(&path) {
            Some(file) => Output { path, temp: None, file: Some(file) },
            None => {
                let (temp, file) = temp_beside(&path)?;
                Output { path, temp: Some(temp), file: Some(file) }
            }
        };
        reserve(this.file(), size)?;
        Ok(this)
    }

    pub(crate) fn file(&self) -> &File {
        self.file.as_ref().expect("open until finished")
    }

    /// Put the complete file in place, replacing any older one.
    pub(crate) fn finish(mut self) -> Result<()> {
        #[cfg(target_os = "linux")]
        if self.temp.is_none() {
            self.temp = Some(give_name(self.file(), &self.path)?);
        }
        #[cfg(windows)]
        delete_on_close(self.file(), false)?;
        drop(self.file.take());
        let temp = self.temp.as_ref().expect("named by now");
        fs::rename(temp, &self.path)?;
        self.temp = None;
        Ok(())
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        // Windows deletes the file here already. This is for file systems that can't.
        drop(self.file.take());
        if let Some(temp) = &self.temp {
            let _ = fs::remove_file(temp);
        }
    }
}

/// An unused name next to `path`, claimed with `take`.
fn beside<T>(path: &Path, mut take: impl FnMut(&Path) -> io::Result<T>) -> Result<(PathBuf, T)> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut tries = 0;
    loop {
        let mut name = path.as_os_str().to_owned();
        name.push(format!(".{}-{}.part", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let temp = PathBuf::from(name);
        match take(&temp) {
            Ok(file) => return Ok((temp, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && tries < 1000 => tries += 1,
            Err(e) => return Err(e.into()),
        }
    }
}

fn temp_beside(path: &Path) -> Result<(PathBuf, File)> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Foundation::GENERIC_WRITE;
        use windows_sys::Win32::Storage::FileSystem::{DELETE, FILE_FLAG_SEQUENTIAL_SCAN};
        options.access_mode(GENERIC_WRITE | DELETE).custom_flags(FILE_FLAG_SEQUENTIAL_SCAN);
    }
    let made = beside(path, |temp| options.open(temp))?;
    #[cfg(windows)]
    let _ = delete_on_close(&made.1, true); // some network drives can't
    Ok(made)
}

/// Have Windows delete the file when its handle closes, which it also does when the
/// process is killed. Nothing else can open the file in the meantime.
#[cfg(windows)]
fn delete_on_close(file: &File, delete: bool) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_DISPOSITION_INFO, FileDispositionInfo, SetFileInformationByHandle,
    };
    let info = FILE_DISPOSITION_INFO { DeleteFile: delete };
    // SAFETY: the handle is open, and the pointer and size describe `info`.
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&raw const info).cast(),
            size_of_val(&info) as u32,
        )
    };
    if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

/// A file with no name yet, which vanishes with the process. Not every file system
/// has them.
#[cfg(target_os = "linux")]
fn unnamed(path: &Path) -> Option<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let folder = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    // Naming it later goes through /proc.
    Path::new("/proc/self/fd")
        .exists()
        .then(|| OpenOptions::new().write(true).custom_flags(libc::O_TMPFILE).open(folder).ok())
        .flatten()
}

#[cfg(not(target_os = "linux"))]
fn unnamed(_: &Path) -> Option<File> {
    None
}

#[cfg(target_os = "linux")]
fn give_name(file: &File, path: &Path) -> Result<PathBuf> {
    use std::ffi::CString;
    use std::os::{fd::AsRawFd, unix::ffi::OsStrExt};
    let source = CString::new(format!("/proc/self/fd/{}", file.as_raw_fd())).unwrap();
    let (temp, ()) = beside(path, |temp| {
        let target = CString::new(temp.as_os_str().as_bytes())?;
        // SAFETY: both paths are valid C strings.
        let result = unsafe {
            libc::linkat(
                libc::AT_FDCWD,
                source.as_ptr(),
                libc::AT_FDCWD,
                target.as_ptr(),
                libc::AT_SYMLINK_FOLLOW,
            )
        };
        if result == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
    })?;
    Ok(temp)
}

/// Claim the disk space up front, so a full disk shows at once.
fn reserve(file: &File, size: u64) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    if size > 0 {
        use std::os::fd::AsRawFd;
        // SAFETY: a plain system call on an open file.
        if unsafe { libc::fallocate(file.as_raw_fd(), 0, 0, size as libc::off_t) } == 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        if e.kind() == io::ErrorKind::StorageFull {
            return Err(e);
        }
    }
    file.set_len(size)
}
