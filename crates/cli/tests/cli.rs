//! The command line other programs depend on.

use std::io::{BufRead, BufReader, Lines, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Output, Stdio};
use std::time::Duration;
use std::{env, fs, process, thread};

use serde_json::{Value, json};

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
    let (plain, encrypted, back) = (dir.join("a b.bin"), dir.join("a.emx"), dir.join("back.bin"));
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
    let (plain, encrypted, progress) = (dir.join("a.mp4"), dir.join("a.emx"), dir.join("progress"));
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

const KEY: &str = "pässwörd ключ 鍵";

/// A batch under the test's control.
struct Batch {
    child: Child,
    events: Lines<BufReader<ChildStdout>>,
}

impl Batch {
    fn start(args: &[&str]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_enigmatrix-cli"))
            .arg("batch")
            .args(args)
            .env("ENIGMATRIX_KEY", KEY)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let events = BufReader::new(child.stdout.take().unwrap()).lines();
        Batch { child, events }
    }
    fn send(&mut self, command: Value) {
        writeln!(self.child.stdin.as_mut().unwrap(), "{command}").unwrap();
    }
    fn add(&mut self, id: &str, mode: &str, input: &Path, output: &Path) {
        self.send(json!({"command": "add", "id": id, "mode": mode, "input": input, "output": output}));
    }
    /// The next event of this kind, skipping others.
    fn wait(&mut self, event: &str) -> Value {
        loop {
            let line = self.events.next().expect("more events").unwrap();
            let found: Value = serde_json::from_str(&line).unwrap();
            if found["event"] == event {
                return found;
            }
        }
    }
    /// Close the input and collect the rest.
    fn end(mut self) -> (Vec<Value>, Option<i32>) {
        drop(self.child.stdin.take());
        let events = self.events.map(|line| serde_json::from_str(&line.unwrap()).unwrap()).collect();
        (events, self.child.wait().unwrap().code())
    }
}

fn finished<'a>(events: &'a [Value], id: &str) -> &'a Value {
    let mut found = events.iter().filter(|e| e["event"] == "finished" && e["id"] == id);
    let event = found.next().unwrap_or_else(|| panic!("no result for {id}"));
    assert!(found.next().is_none(), "two results for {id}");
    event
}

fn names(dir: &Path) -> Vec<String> {
    // Antivirus programs make copies that are gone within a millisecond, but still listed.
    let files = fs::read_dir(dir).unwrap().map(Result::unwrap).filter(|f| f.path().exists());
    let mut names: Vec<_> = files.map(|f| f.file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

#[test]
fn batch_of_many_files() {
    let dir = folder("batch");
    let sizes = [0, 1, (1 << 20) - 1, 1 << 20, (1 << 20) + 1, 9 << 20, (17 << 20) + 5];
    let mut encrypt = Batch::start(&["--cores", "3", "--files", "2", "--max-memory", "40M"]);
    for size in sizes {
        let plain = dir.join(format!("{size}"));
        fs::write(&plain, (0..size).map(|i| ((i * 7) >> 3) as u8).collect::<Vec<_>>()).unwrap();
        encrypt.add(&size.to_string(), "encrypt", &plain, &dir.join(format!("{size}.emx")));
    }
    encrypt.add("missing", "encrypt", &dir.join("missing"), &dir.join("missing.emx"));
    encrypt.add("plain", "decrypt", &dir.join("1"), &dir.join("plain.out"));
    encrypt.send(json!({"command": "threads", "value": 1}));
    encrypt.send(json!({"command": "files", "value": 5}));
    encrypt.send(json!({"command": "dance"}));
    encrypt.send(json!(7));
    let (events, code) = encrypt.end();
    assert_eq!(code, Some(1), "two files failed");
    assert_eq!(finished(&events, "missing")["code"], "input_not_found");
    assert_eq!(finished(&events, "plain")["code"], "not_encrypted");
    assert_eq!(events.iter().filter(|e| e["event"] == "error" && e["code"] == "bad_command").count(), 2);
    assert_eq!(events.last().unwrap(), &json!({"event": "end", "succeeded": 7, "failed": 2, "cancelled": 0}));
    let percents: Vec<u64> =
        (events.iter().filter(|e| e["event"] == "progress" && e["id"] == json!(sizes[6].to_string())))
            .map(|e| e["percent"].as_u64().unwrap())
            .collect();
    assert!(percents.is_sorted() && percents.last() == Some(&100), "{percents:?}");

    let mut decrypt = Batch::start(&[]);
    for size in sizes {
        decrypt.add(&size.to_string(), "decrypt", &dir.join(format!("{size}.emx")), &dir.join(format!("{size}.out")));
    }
    let (events, code) = decrypt.end();
    assert_eq!(code, Some(0));
    for size in sizes {
        let result = finished(&events, &size.to_string());
        assert_eq!(result["status"], "ok", "{result}");
        let out = dir.join(format!("{size}.out"));
        assert_eq!(result["output"], json!(out));
        assert!(fs::read(out).unwrap() == fs::read(dir.join(format!("{size}"))).unwrap(), "{size} bytes");
    }
    assert!(!names(&dir).iter().any(|name| name.ends_with(".part")));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn batch_cancel_and_stop() {
    let dir = folder("cancel");
    let (big, small, old) = (dir.join("big"), dir.join("small"), dir.join("2.emx"));
    fs::File::create(&big).unwrap().set_len(3 << 30).unwrap();
    fs::write(&small, b"small").unwrap();
    fs::write(&old, b"finished earlier").unwrap();

    let mut batch = Batch::start(&["--files", "1"]);
    batch.add("1", "encrypt", &big, &dir.join("1.emx"));
    batch.add("waiting", "encrypt", &big, &dir.join("waiting.emx"));
    batch.wait("progress");
    batch.add("1", "encrypt", &small, &dir.join("x.emx"));
    assert_eq!(batch.wait("error")["code"], "bad_command", "that id is taken");
    batch.add("same", "encrypt", &small, &dir.join("1.emx"));
    assert_eq!(batch.wait("finished")["code"], "output_in_use");
    for id in ["waiting", "1"] {
        batch.send(json!({"command": "cancel", "id": id}));
        let result = batch.wait("finished");
        assert_eq!((&result["id"], &result["code"]), (&json!(id), &json!("cancelled")));
    }
    // Files can be added while it runs, here with their own key.
    batch.send(
        json!({"command": "add", "mode": "encrypt", "input": small, "output": dir.join("1.emx"), "key": "test key"}),
    );
    assert_eq!(batch.wait("finished")["id"], json!(dir.join("1.emx")), "the output is the default id");
    assert!(
        run(&["decrypt", "-i", text(&dir.join("1.emx")), "-o", text(&dir.join("s")), "-k", "test key"])
            .status
            .success()
    );
    assert_eq!(fs::read(dir.join("s")).unwrap(), b"small");

    batch.add("2", "encrypt", &big, &old);
    batch.wait("progress");
    batch.send(json!({"command": "stop"}));
    let (events, code) = batch.end();
    assert_eq!((code, &finished(&events, "2")["code"]), (Some(130), &json!("cancelled")));
    assert_eq!(fs::read(&old).unwrap(), b"finished earlier");
    assert_eq!(names(&dir), ["1.emx", "2.emx", "big", "s", "small"]);
    fs::remove_dir_all(dir).unwrap();
}

/// For programs that can't write to a running child, like mpv scripts.
#[test]
fn batch_through_files() {
    let dir = folder("files");
    let (plain, commands, events) = (dir.join("a"), dir.join("commands"), dir.join("events"));
    fs::write(&plain, b"video").unwrap();
    let exe = env!("CARGO_BIN_EXE_enigmatrix-cli");
    let mut child = Command::new(exe)
        .args(["batch", "--key", "test key", "--commands", text(&commands), "--events", text(&events)])
        .spawn()
        .unwrap();
    let mut file = fs::File::create(&commands).unwrap();
    let add = json!({"command": "add", "id": "a", "mode": "encrypt", "input": plain, "output": dir.join("a.emx")});
    let add = format!("{add}\r\n");
    let (start, rest) = add.split_at(20);
    file.write_all(start.as_bytes()).unwrap();
    thread::sleep(Duration::from_millis(250));
    file.write_all(rest.as_bytes()).unwrap();
    thread::sleep(Duration::from_millis(250));
    writeln!(file, "{}", json!({"command": "close"})).unwrap();
    assert!(child.wait().unwrap().success());
    let events = fs::read_to_string(events).unwrap();
    assert!(events.lines().last().unwrap().contains(r#""succeeded":1"#), "{events}");
    fs::remove_dir_all(dir).unwrap();
}

/// However it ends, an unfinished run leaves nothing behind and the old output alone.
#[test]
fn interrupted() {
    let dir = folder("interrupted");
    let (big, output) = (dir.join("big"), dir.join("out"));
    fs::File::create(&big).unwrap().set_len(3 << 30).unwrap();
    fs::write(&output, b"finished earlier").unwrap();
    let start = || {
        let progress = dir.join("progress");
        let child = Command::new(env!("CARGO_BIN_EXE_enigmatrix-cli"))
            .args(["encrypt", "--json", "-k", KEY, "-i", text(&big), "-o", text(&output), "--commands", "-"])
            .args(["--progress-file", text(&progress)])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        while fs::read_to_string(&progress).map_or(true, |p| p.trim() == "0") {
            thread::sleep(Duration::from_millis(5));
        }
        child
    };
    let check = |child: Child, how: &str| {
        let out = child.wait_with_output().unwrap();
        assert_eq!(fs::read(&output).unwrap(), b"finished earlier", "{how}");
        (out.status.code(), String::from_utf8(out.stdout).unwrap())
    };

    let mut child = start();
    writeln!(child.stdin.as_mut().unwrap(), "{}", json!({"command": "stop"})).unwrap();
    let (code, json) = check(child, "stop");
    assert!(code == Some(130) && json.contains(r#""code":"cancelled""#), "{code:?} {json}");
    assert_eq!(names(&dir), ["big", "out"]);

    #[cfg(unix)]
    for signal in ["-INT", "-TERM"] {
        let child = start();
        Command::new("kill").args([signal, &child.id().to_string()]).status().unwrap();
        assert_eq!(check(child, signal).0, Some(130));
        assert_eq!(names(&dir), ["big", "out"]);
    }

    // Killed outright, only the progress file stays. macOS can't delete the rest.
    let mut child = start();
    child.kill().unwrap();
    check(child, "kill");
    if cfg!(any(windows, target_os = "linux")) {
        assert_eq!(names(&dir), ["big", "out", "progress"]);
    }
    fs::remove_dir_all(dir).unwrap();
}

/// Each failure has its own exit code, and none touches an older output.
#[test]
fn wrong_passwords_and_damage() {
    let dir = folder("checks");
    let [plain, enc, out] = ["plain", "enc", "out"].map(|name| dir.join(name));
    let pem = |kind| format!("{}/../core/tests/fixtures/TEST_ONLY_{kind}.pem", env!("CARGO_MANIFEST_DIR"));
    let data: Vec<u8> = (0..(3 << 20) + 5).map(|i| ((i * 7) >> 3) as u8).collect();
    fs::write(&plain, &data).unwrap();
    fs::write(&out, b"finished earlier").unwrap();
    let json = |args: &[&str]| {
        let out = run(&[args, &["--json"]].concat());
        (out.status.code().unwrap(), serde_json::from_slice::<Value>(&out.stdout).unwrap())
    };
    let encrypt = |more: &[&str]| {
        let (code, result) =
            json(&[&["encrypt", "-i", text(&plain), "-o", text(&enc), "-k", "test key"], more].concat());
        assert!(code == 0 && result.get("verified").is_none(), "{result}");
        fs::read(&enc).unwrap()
    };
    let decrypt = |more: &[&str]| json(&[&["decrypt", "-i", text(&enc), "-o", text(&out)], more].concat());
    let refused = |more: &[&str], exit: i32, code: &str, block: Option<u64>| {
        let (status, result) = decrypt(more);
        assert_eq!((status, &result["code"], result["block"].as_u64()), (exit, &json!(code), block), "{result}");
        assert_eq!(result["status"], "error");
        assert_eq!(fs::read(&out).unwrap(), b"finished earlier");
    };

    let good = encrypt(&[]);
    assert_eq!(json(&["info", "-i", text(&enc)]).1["format"], 2);
    refused(&["-k", "TEST key"], 3, "wrong_password", None);
    refused(&["-k", "TEST key", "--force"], 3, "wrong_password", None);
    let mut damaged = good.clone();
    damaged[2_500_000] ^= 1;
    fs::write(&enc, &damaged).unwrap();
    refused(&["-k", "test key"], 4, "damaged", Some(3));
    for len in [good.len() - 1, good.len() - (1 << 20) - 16, 50] {
        fs::write(&enc, &good[..len]).unwrap();
        refused(&["-k", "test key"], 4, "damaged", None);
    }
    refused(&["-k", "test key", "--format", "3"], 1, "bad_arguments", None);

    // Many at once report the same.
    let events = dir.join("events");
    fs::write(&enc, &damaged).unwrap();
    let mut batch = Batch::start(&["--key", "test key"]);
    batch.add("damaged", "decrypt", &enc, &out);
    batch.send(
        json!({"command": "add", "id": "wrong", "mode": "decrypt", "input": enc, "output": events, "key": "TEST key"}),
    );
    batch.send(json!({"command": "add", "id": "forced", "mode": "decrypt", "input": enc, "output": dir.join("forced"), "force": true}));
    batch.send(json!({"command": "add", "id": "old", "mode": "encrypt", "input": plain, "output": dir.join("old"), "format": 1}));
    batch.send(json!({"command": "add", "id": "none", "mode": "encrypt", "input": plain, "output": dir.join("none"), "format": 9}));
    let (all, code) = batch.end();
    assert_eq!(code, Some(1));
    assert_eq!(
        (&finished(&all, "damaged")["code"], &finished(&all, "damaged")["block"]),
        (&json!("damaged"), &json!(3))
    );
    assert_eq!(finished(&all, "wrong")["code"], "wrong_password");
    let forced = finished(&all, "forced");
    assert_eq!((&forced["verified"], &forced["damaged_blocks"]), (&json!(false), &json!(1)), "{forced}");
    assert_eq!(finished(&all, "none")["code"], "bad_arguments");
    assert_eq!(fs::read(&out).unwrap(), b"finished earlier");
    assert_eq!(names(&dir), ["enc", "forced", "old", "out", "plain"]);

    encrypt(&["--rsa", &pem("public")]);
    let other = dir.join("other_private.pem");
    let bits = 2048; // the quickest that counts
    fs::write(&other, enigmatrix_core::KeyPair::generate(bits).unwrap().private_pem.as_bytes()).unwrap();
    refused(&["--rsa", text(&other)], 5, "wrong_rsa_key", None);
    let (code, result) = decrypt(&["--rsa", &pem("private")]);
    assert!(code == 0 && result["verified"] == true && fs::read(&out).unwrap() == data, "{result}");

    fs::write(&out, b"finished earlier").unwrap();
    assert!(encrypt(&["--format", "1"]) == fs::read(dir.join("old")).unwrap());
    assert_eq!(json(&["info", "-i", text(&enc)]).1["format"], 1);
    refused(&["-k", "TEST key"], 3, "wrong_password", None);
    let (code, result) = decrypt(&["-k", "test key"]);
    assert!(code == 0 && result["verified"] == false && fs::read(&out).unwrap() == data, "{result}");
    fs::remove_dir_all(dir).unwrap();
}
