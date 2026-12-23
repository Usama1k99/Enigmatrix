//! The command line other programs depend on.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::{env, fs, process};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_enigmatrix-cli")).args(args).env_remove("ENIGMATRIX_KEY").output().unwrap()
}

fn folder(name: &str) -> PathBuf {
    let path = env::temp_dir().join(format!("enigmatrix-cli-{name}-{}", process::id()));
    fs::create_dir_all(&path).unwrap();
    path
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

#[test]
fn round_trip() {
    let dir = folder("round-trip");
    let (plain, encrypted, back) = (dir.join("a b.bin"), dir.join("a.enx"), dir.join("back.bin"));
    fs::write(&plain, vec![7; 1 << 20]).unwrap();
    let out = run(&["encrypt", "-i", text(&plain), "-o", text(&encrypted), "-k", "test key"]);
    assert!(out.status.success(), "{out:?}");
    assert!(run(&["decrypt", "-i", text(&encrypted), "-o", text(&back), "-k", "test key"]).status.success());
    assert_eq!(fs::read(&plain).unwrap(), fs::read(&back).unwrap());
    fs::remove_dir_all(dir).unwrap();
}

/// The form the mpv script uses: one line of JSON, and exit code 1 on failure.
#[test]
fn bridge_mode() {
    let dir = folder("bridge");
    let (plain, encrypted, progress) = (dir.join("a.mp4"), dir.join("a.enx"), dir.join("progress"));
    fs::write(&plain, b"video").unwrap();
    let args = |mode, input, key| -> Vec<String> {
        let common = ["--output", text(&encrypted), "--cores", "2", "--progress-file", text(&progress)];
        ["--mode", mode, "--input", input, "--key", key].iter().chain(&common).map(|s| s.to_string()).collect()
    };
    let run = |args: Vec<String>| {
        let out = run(&args.iter().map(String::as_str).collect::<Vec<_>>());
        (out.status.code(), String::from_utf8(out.stdout).unwrap())
    };
    let (code, json) = run(args("encrypt", text(&plain), "test key"));
    assert!(code == Some(0) && json.trim_end().lines().count() == 1, "{json}");
    assert!(json.contains(r#""status":"ok""#), "{json}");
    assert!(encrypted.exists() && !progress.exists());

    let (code, json) = run(args("encrypt", text(&plain), "abc"));
    assert!(code == Some(1) && json.contains(r#""status":"error""#), "{json}");
    fs::remove_dir_all(dir).unwrap();
}
