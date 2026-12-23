//! Path handling for typed paths: `~`, `$VAR`, `%VAR%`, `..`.

use std::path::{Component, Path, PathBuf};

/// Remove `.` and `..` without touching the disk.
pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            part => out.push(part),
        }
    }
    out
}

pub fn absolute(path: &Path) -> PathBuf {
    normalize(&std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()))
}

/// Expand a leading `~` and environment variables; unknown variables stay as typed.
pub fn expand(path: &str) -> String {
    let mut text = path.to_owned();
    if let Some(rest) = path.strip_prefix('~')
        && (rest.is_empty() || rest.starts_with(['/', std::path::MAIN_SEPARATOR]))
        && let Some(home) = std::env::home_dir()
    {
        text = format!("{}{rest}", home.display());
    }
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some(at) = rest.find(if cfg!(windows) { ['$', '%'] } else { ['$', '$'] }) {
        out.push_str(&rest[..at]);
        let tail = &rest[at + 1..];
        let (name, used) = if rest[at..].starts_with('%') {
            tail.find('%').map_or(("", 0), |end| (&tail[..end], end + 1))
        } else if let Some(inner) = tail.strip_prefix('{') {
            inner.find('}').map_or(("", 0), |end| (&inner[..end], end + 2))
        } else {
            let end = tail.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(tail.len());
            (&tail[..end], end)
        };
        match std::env::var(name) {
            Ok(value) if !name.is_empty() => out.push_str(&value),
            _ => out.push_str(&rest[at..at + 1 + used]),
        }
        rest = &tail[used..];
    }
    out + rest
}

pub fn same_file(a: &Path, b: &Path) -> bool {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| absolute(p));
    real(a) == real(b)
}

pub fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// `path`, or `path (1)`, `path (2)`… if it's taken.
pub fn free(path: PathBuf) -> PathBuf {
    free_where(path, Path::exists)
}

pub fn free_where(path: PathBuf, taken: impl Fn(&Path) -> bool) -> PathBuf {
    if !taken(&path) {
        return path;
    }
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    (1..).map(|n| path.with_file_name(format!("{stem} ({n}){ext}"))).find(|p| !taken(p)).unwrap()
}
