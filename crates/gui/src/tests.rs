//! The app end to end, without a window.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use enigmatrix_core as core;
use serde_json::json;

use crate::app::{ALERT_TIME, App, MeterState, WindowRequest};
use crate::services::{Field, Op, readable_size, readable_time, suggest_output};
use crate::settings::{Settings, UiMode, WindowMode};

struct Bench {
    app: App,
    dir: PathBuf,
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

impl std::ops::Deref for Bench {
    type Target = App;
    fn deref(&self) -> &App {
        &self.app
    }
}
impl std::ops::DerefMut for Bench {
    fn deref_mut(&mut self) -> &mut App {
        &mut self.app
    }
}

impl Bench {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("enigmatrix-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let config = json!({
            "rsa_directory": null,
            "preferences": {"cores": 2, "window_mode": "normal", "ui_mode": "gui", "motion": false},
            "benchmarks": {"2": 20.0},
            "benchmark_times": {"2": 0.2},
            "command_history": [],
            "something_else": 7,
        });
        fs::write(dir.join("config.json"), config.to_string()).unwrap();
        let settings = Settings::load(dir.join("config.json"));
        Bench { app: App::new(settings, dir.clone(), Arc::new(|| {})), dir }
    }

    fn wait(&mut self) {
        let started = Instant::now();
        loop {
            self.app.poll();
            if !self.app.busy() {
                return;
            }
            assert!(started.elapsed() < Duration::from_secs(120), "stuck");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Run a line and return what it printed.
    fn run(&mut self, line: &str) -> String {
        let before = self.app.screen.lines.len();
        self.app.submit(line);
        self.wait();
        let lines = &self.app.screen.lines;
        lines[before.min(lines.len())..].iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n")
    }

    fn plain(&self) -> Vec<u8> {
        let data: Vec<u8> =
            (0..3 * (1 << 20) + 12345u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 23) as u8).collect();
        fs::write(self.dir.join("plain.bin"), &data).unwrap();
        data
    }

    fn read(&self, name: &str) -> Vec<u8> {
        fs::read(self.dir.join(name)).unwrap_or_else(|e| panic!("{name}: {e}\n{}", self.app.screen.text()))
    }
}

#[test]
fn alerts_go_away() {
    let mut b = Bench::new("alerts");
    b.panel_generate_key();
    b.poll();
    assert!(b.toast.is_some());
    // Also with the panel folded, where they aren't drawn.
    b.ui_mode = UiMode::Terminal;
    b.toast.as_mut().unwrap().shown -= ALERT_TIME;
    b.poll();
    assert!(b.toast.is_none());
    assert_eq!(b.panel.key.len(), 24);
}

#[test]
fn help_and_basics() {
    let mut b = Bench::new("basics");
    assert!(b.run("help").contains("Encryption"));
    assert!(b.run("help encrypt").contains("usage  encrypt <input> <output> [key] [rsa]"));
    assert!(b.run("help misc").contains("ascii-art"));
    assert!(b.run("2**10").contains("1024"));
    assert!(b.run("1/0").contains("Division by zero"));
    assert!(b.run("encyrpt a b c").contains("Did you mean \"encrypt\""));
    assert!(b.run("say Hello, World!").contains("Hello, World!"));
    assert!(b.run("encrypt a").contains("missing <output>"));
    assert!(b.run("test a --b c").contains("\"b\": \"c\""));
    assert!(b.run("aliases enc").contains("encrypt | enc"));
    b.run("m --terminal");
    assert_eq!(b.ui_mode, UiMode::Terminal);
    b.run("mode --ui small");
    assert_eq!(b.ui_mode, UiMode::Gui);
    assert!(matches!(b.window.pop(), Some(WindowRequest::Mode(WindowMode::Small))));
    assert!(b.run("mode sideways").contains("Unknown mode: sideways"));
    b.run("exit");
    assert!(matches!(b.window.pop(), Some(WindowRequest::Close)));
}

#[test]
fn folders() {
    let mut b = Bench::new("folders");
    fs::create_dir_all(b.dir.join("one/two/three/four")).unwrap();
    fs::write(b.dir.join("one/file.txt"), "").unwrap();
    let start = b.cwd.clone();
    b.run("cd one/two/..");
    assert_eq!(b.cwd, start.join("one"));
    b.run("cd -");
    assert_eq!(b.cwd, start);
    assert!(b.run("cd nowhere").contains("No such folder: \"nowhere\""));
    let tree = b.run("tree one --depth 2");
    assert!(tree.contains("├── file.txt\n└── two/\n    └── three/\n        └── (More items hidden...)"), "{tree}");
}

#[test]
fn round_trip_matches_the_core() {
    let mut b = Bench::new("round-trip");
    let data = b.plain();
    b.run("encrypt plain.bin out.emx \"secret key\" -y");
    assert!(core::decrypt_bytes(b.read("out.emx"), core::Secret::Key(b"secret key"), 2).unwrap() == data);
    let done = b.run("decrypt out.emx back.bin \"secret key\" -y");
    assert!(b.read("back.bin") == data && !done.contains("no reliable check"), "{done}");

    b.run("encrypt plain.bin old.emx \"secret key\" -y --format 1");
    let expected = core::encrypt_bytes_as(core::Format::V1, data.clone(), b"secret key", None, 2).unwrap();
    assert!(b.read("old.emx") == expected, "differs from the core");
    let done = b.run("decrypt old.emx old.bin \"secret key\" -y");
    assert!(b.read("old.bin") == data && done.contains("no reliable check"), "{done}");
    let saved = fs::read_to_string(b.dir.join("config.json")).unwrap();
    assert!(saved.contains("<key>") && !saved.contains("secret key"));
}

#[test]
fn wrong_keys_and_damage() {
    let mut b = Bench::new("damage");
    let data = b.plain();
    b.run("encrypt plain.bin out.emx \"secret key\" -y");
    let wrong = b.run("decrypt out.emx back.bin \"other key\" -y");
    assert!(wrong.contains("Error: Wrong password") && !b.dir.join("back.bin").exists(), "{wrong}");
    let mut damaged = b.read("out.emx");
    damaged[2_000_000] ^= 1;
    fs::write(b.dir.join("out.emx"), &damaged).unwrap();
    let refused = b.run("decrypt out.emx back.bin \"secret key\" -y");
    assert!(refused.contains("damaged, at block 2") && refused.contains("--force"), "{refused}");
    assert!(!b.dir.join("back.bin").exists());
    let saved = b.run("decrypt out.emx back.bin \"secret key\" -y --force");
    assert!(saved.contains("1 damaged or missing blocks"), "{saved}");
    assert_eq!(b.read("back.bin").iter().zip(&data).filter(|(a, b)| a != b).count(), 1);
    fs::write(b.dir.join("out.emx"), &damaged[..3_000_000]).unwrap();
    let refused = b.run("decrypt out.emx back.bin \"secret key\" -y");
    assert!(refused.contains("damaged or incomplete") && refused.contains("--force"), "{refused}");
    b.run("decrypt out.emx back.bin \"secret key\" -y --force");
    assert_eq!(b.read("back.bin")[..1 << 20], data[..1 << 20]);
}

#[test]
fn keys_stay_out_of_the_saved_history() {
    let mut b = Bench::new("history");
    b.plain();
    b.run("encrypt my file.bin out.emx hunter22 --oops");
    b.run("encyrpt plain.bin out.emx hunter22");
    b.submit("encrypt plain.bin a.emx hunter22 -y");
    b.submit("encrypt plain.bin b.emx hunter22 -y");
    let shown = b.screen.text();
    assert!(shown.contains("Queued: encrypt plain.bin b.emx <key> -y"), "{shown}");
    b.wait();
    assert!(b.dir.join("b.emx").exists());
    // Still there to fix and retry.
    assert!(b.history.entries.iter().any(|e| e.contains("--oops")));
    let saved = fs::read_to_string(b.dir.join("config.json")).unwrap();
    assert!(!saved.contains("hunter22"), "{saved}");
}

#[test]
fn questions() {
    let mut b = Bench::new("questions");
    b.plain();
    assert!(b.run("encrypt plain.bin out.emx \"secret key\"").contains("Encrypt this file? (y/n)"));
    assert!(b.question.is_some());
    assert!(b.run("what").contains("Type y to continue"));
    assert!(b.run("n").contains("Operation cancelled."));
    assert!(b.question.is_none() && !b.dir.join("out.emx").exists());
    b.run("encrypt plain.bin out.emx \"secret key\"");
    b.run("y");
    assert!(b.dir.join("out.emx").exists());
    assert!(b.run("encrypt plain.bin out.emx \"secret key\"").contains("already exists and will be replaced"));
    b.cancel_question();
}

#[test]
fn mistakes_are_explained() {
    let mut b = Bench::new("mistakes");
    b.plain();
    for (line, message) in [
        ("encrypt nope.bin out.emx secret -y", "No such file"),
        ("encrypt plain.bin no/out.emx secret -y", "No such folder"),
        ("encrypt plain.bin ./plain.bin secret -y", "can't be the same file"),
        ("encrypt plain.bin out.emx abc -y", "Use at least 4 characters"),
        ("encrypt plain.bin out.emx <key> -y", "Replace <key> with your key"),
        ("decrypt plain.bin out.bin secret -y", "wasn't encrypted with Enigmatrix"),
        ("encrypt plain.bin out.emx secret nope -y", "RSA folder doesn't exist"),
        ("prefer --cores 0", "Core count must be between"),
        ("rsa new x", "Choose a folder for RSA keys first"),
    ] {
        let out = b.run(line);
        assert!(out.contains(message), "{line}: {out}");
    }
}

#[test]
fn rsa_round_trip() {
    let mut b = Bench::new("rsa");
    let data = b.plain();
    // Ready-made keys: generating 4096 bits is covered by the core's own tests.
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../core/tests/fixtures");
    fs::create_dir(b.dir.join("keys")).unwrap();
    for kind in ["public", "private"] {
        fs::copy(fixtures.join(format!("TEST_ONLY_{kind}.pem")), b.dir.join(format!("keys/t_{kind}.pem"))).unwrap();
    }
    let listed = b.run("rsa dir keys");
    assert!(listed.contains("prv  t_private.pem") && listed.contains("pub  t_public.pem"), "{listed}");
    b.run("encrypt plain.bin rsa.emx \"k3y!\" t_public -y");
    let refused = b.run("decrypt rsa.emx back.bin k3y! -y");
    assert!(refused.contains("Choose its private key"), "{refused}");
    let refused = b.run("decrypt rsa.emx back.bin --rsa t_public.pem -y");
    assert!(refused.contains("Decrypting needs a private key"), "{refused}");
    b.run("decrypt rsa.emx back.bin --rsa t_private.pem -y");
    assert!(b.read("back.bin") == data);
    // The key chosen in the panel is used when none is given.
    b.run("rsa use t_private");
    b.run("decrypt rsa.emx again.bin -y");
    assert!(b.read("again.bin") == data);
    // Replacing a pair is only ever done after asking.
    assert!(b.run("rsa new t").contains("already exists. Replace it?"));
    b.cancel_question();
}

#[test]
fn panel_flow() {
    let mut b = Bench::new("panel");
    let data = b.plain();
    b.panel_start(Op::Encrypt);
    assert_eq!(b.panel.problem(Field::File), Some("Choose a file first"));
    let input = b.dir.join("plain.bin");
    b.use_file(&input);
    assert_eq!(b.output, Some(b.dir.join("plain.bin.emx")));
    *b.panel.key = "ab".into();
    b.panel_start(Op::Encrypt);
    assert_eq!(b.panel.problem(Field::Key), Some("Use at least 4 characters"));
    b.panel_generate_key();
    let key = b.panel.key.to_string();
    assert_eq!(key.len(), 24);
    b.panel_start(Op::Encrypt);
    assert!(b.panel.plan.is_some());
    b.panel_run();
    b.wait();
    let encrypted = b.dir.join("plain.bin.emx");
    assert!(core::decrypt_bytes(b.read("plain.bin.emx"), core::Secret::Key(key.as_bytes()), 2).unwrap() == data);
    let meter = b.meter.as_ref().unwrap();
    assert_eq!((meter.state, meter.share), (MeterState::Done, 1.0));
    assert_eq!(b.toast.as_ref().unwrap().folder, Some(b.dir.clone()));
    // The next run won't overwrite it, and the encrypted file is recognised.
    assert_eq!(b.output, Some(b.dir.join("plain.bin (1).emx")));
    b.use_file(&encrypted);
    assert_eq!(b.input.as_ref().unwrap().likely_op(), Op::Decrypt);
    b.panel_start(Op::Decrypt);
    let output = b.panel.plan.as_ref().unwrap().output.clone();
    assert_eq!(output, b.dir.join("plain (1).bin"));
    b.panel_run();
    b.wait();
    assert!(fs::read(output).unwrap() == data);
    b.panel_reset();
    assert!(b.input.is_none() && b.panel.key.is_empty());
}

#[test]
fn letting_go_of_the_file() {
    let mut b = Bench::new("clear");
    b.plain();
    let input = b.dir.join("plain.bin");
    assert!(b.panel_is_empty());
    b.use_file(&input);
    *b.panel.key = "secret".into();
    let elsewhere = b.dir.join("other.emx");
    b.use_output(&elsewhere);
    assert!(b.output_is_custom());
    b.suggest_output_again();
    assert_eq!((b.output.clone(), b.output_is_custom()), (Some(b.dir.join("plain.bin.emx")), false));
    b.use_output(&elsewhere);
    b.panel_start(Op::Encrypt);
    b.clear_input();
    assert!(b.input.is_none() && b.output.is_none() && b.panel.plan.is_none());
    assert_eq!(b.panel.key.as_str(), "secret", "only the file is cleared");
    // The next file gets its own suggestion.
    b.use_file(&input);
    assert_eq!(b.output, Some(b.dir.join("plain.bin.emx")));
}

#[test]
fn rsa_key_from_anywhere() {
    let mut b = Bench::new("any-key");
    let data = b.plain();
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../core/tests/fixtures");
    for folder in ["loose", "keys"] {
        fs::create_dir(b.dir.join(folder)).unwrap();
    }
    let copy = |b: &Bench, kind: &str, to: &str| {
        let to: PathBuf = b.dir.join(to).components().collect();
        fs::copy(fixtures.join(format!("TEST_ONLY_{kind}.pem")), &to).unwrap();
        to
    };
    let public = copy(&b, "public", "loose/public.pem");
    let private = copy(&b, "private", "loose/private.pem");
    let input = b.dir.join("plain.bin");
    let full = |path: &PathBuf| Some(path.to_string_lossy().into_owned());

    // Without an RSA folder.
    b.use_rsa_file(&input);
    assert!(b.panel.problem(Field::Rsa).unwrap().contains("isn't an RSA key") && b.rsa_file.is_none());
    b.use_file(&input);
    b.use_rsa_file(&private);
    assert!(b.rsa_note().unwrap().contains("Encrypting needs a public one"));
    b.use_rsa_file(&public);
    assert_eq!((b.rsa_file.clone(), b.keys.len(), b.rsa_note()), (full(&public), 1, None));
    *b.panel.key = "k3y!".into();
    b.panel_start(Op::Encrypt);
    b.panel_run();
    b.wait();

    // With a folder chosen as well: the folder's keys stay listed.
    copy(&b, "public", "keys/public.pem");
    let keys = b.dir.join("keys");
    b.set_rsa_folder(&keys).unwrap();
    assert_eq!((b.rsa_file.clone(), b.keys.len()), (full(&public), 2), "choosing a folder keeps the picked key");
    let encrypted = b.dir.join("plain.bin.emx");
    b.use_file(&encrypted);
    assert!(b.rsa_note().unwrap().contains("needs its private one"));
    b.use_rsa_file(&private);
    assert_eq!(b.rsa_note(), None);
    b.panel_start(Op::Decrypt);
    let output = b.panel.plan.as_ref().unwrap().output.clone();
    b.panel_run();
    b.wait();
    assert!(fs::read(output).unwrap() == data);

    // A key inside the folder isn't listed twice.
    let inside = b.dir.join("keys/public.pem");
    b.use_rsa_file(&inside);
    assert_eq!((b.rsa_file.as_deref(), b.keys.len()), (Some("public.pem"), 1));
    b.use_rsa_file(&private);
    fs::remove_file(&private).unwrap();
    b.refresh_keys();
    assert_eq!((b.rsa_file.clone(), b.keys.len()), (None, 1));
    b.use_rsa_file(&public);
    b.panel_reset();
    assert!(b.panel_is_empty() && b.keys.len() == 1);
}

#[test]
fn cancelling_leaves_nothing_behind() {
    let mut b = Bench::new("cancel");
    let big = fs::File::create(b.dir.join("big.bin")).unwrap();
    big.set_len(2 << 30).unwrap();
    b.submit("encrypt big.bin big.emx secret -y");
    std::thread::sleep(Duration::from_millis(50));
    b.cancel_job();
    b.wait();
    assert!(b.screen.text().contains("Cancelled. No output"), "{}", b.screen.text());
    b.submit("encrypt big.bin big.emx secret -y");
    std::thread::sleep(Duration::from_millis(50));
    b.shut_down();
    let mut left: Vec<_> = fs::read_dir(&b.dir).unwrap().map(|e| e.unwrap().file_name()).collect();
    left.sort();
    assert_eq!(left, ["big.bin", "config.json"]);
}

#[test]
fn preferences_and_benchmark() {
    let mut b = Bench::new("prefs");
    assert_eq!(b.settings.benchmark(2), Some(0.2), "old Python timings must not be used");
    let out = b.run("benchmark 1");
    assert!(out.contains("Saved benchmark for 1 cores."), "{out}");
    let one = b.settings.benchmark(1).unwrap();
    assert!(one > 0.0);
    b.run("prefer terminal maximize 1");
    b.run("motion on");
    let again = Settings::load(b.dir.join("config.json"));
    assert_eq!((again.ui_mode(), again.window_mode(), again.cores()), (UiMode::Terminal, WindowMode::Maximize, 1));
    assert!(again.motion());
    let config: serde_json::Value = serde_json::from_slice(&b.read("config.json")).unwrap();
    assert_eq!((&config["something_else"], &config["benchmarks"]["2"]), (&json!(7), &json!(20.0)));
    b.run("prefer --default");
    assert_eq!(b.ui_mode, UiMode::Gui);
}

#[test]
fn damaged_settings_are_set_aside() {
    let b = Bench::new("damaged");
    fs::write(b.dir.join("config.json"), "{ not json").unwrap();
    let settings = Settings::load(b.dir.join("config.json"));
    assert_eq!(settings.ui_mode(), UiMode::Gui);
    assert_eq!(b.read("config.json.bad"), b"{ not json");
}

#[test]
fn tab_completion() {
    let mut b = Bench::new("tab");
    fs::create_dir(b.dir.join("My Files")).unwrap();
    fs::write(b.dir.join("My Files/a.txt"), "").unwrap();
    fs::write(b.dir.join("notes.txt"), "").unwrap();
    let mut tab = |text: &str, times: usize| {
        b.prompt.set_line(text.into());
        (0..times).for_each(|_| b.prompt_complete(false));
        b.prompt.text.clone()
    };
    assert_eq!(tab("encr", 1), "encrypt ");
    assert_eq!(tab("tree --d", 1), "tree --depth ");
    assert_eq!(tab("encrypt no", 1), "encrypt notes.txt ");
    let sep = std::path::MAIN_SEPARATOR;
    assert_eq!(tab("cd my", 1), format!("cd \"My Files{sep}\""));
    assert_eq!(tab("mode f", 1), "mode fullscreen ");
    assert_eq!(tab("prefer --window m", 1), "prefer --window maximize ");
    assert_eq!(tab("say no", 1), "say no");
    // Several matches: fill what they share, then cycle in place.
    let seen: Vec<String> = (1..5).map(|n| tab("e", n)).collect();
    assert_eq!(seen, ["echo", "enc", "encrypt", "exit"]);
}

#[test]
fn previews_and_search() {
    let mut b = Bench::new("previews");
    b.run("echo preview check");
    b.plain();
    b.run("encrypt plain.bin a.emx \"secret key\" -y");
    let mut typed = |text: &str| {
        b.prompt.text = text.into();
        b.prompt.cursor = text.len();
        b.prompt_edited(true);
    };
    typed("echo pre");
    assert_eq!(b.prompt.ghost, "view check");
    b.prompt_tab();
    assert_eq!(b.prompt.text, "echo preview check");
    // Recalling an encryption selects the masked key, ready to type over.
    b.prompt.take();
    b.prompt_older();
    let (from, to) = b.prompt.moved.unwrap();
    assert_eq!(&b.prompt.text[from..to], "<key>");
    b.search_start();
    b.prompt.text = "PREV".into();
    b.prompt_edited(true);
    assert_eq!(b.prompt.search.as_ref().unwrap().found.as_deref(), Some("echo preview check"));
    b.search_end(true);
    assert_eq!(b.prompt.text, "echo preview check");
}

#[test]
fn names_and_numbers() {
    assert_eq!(readable_size(1536), "1.50 KB");
    assert_eq!(readable_time(0.4), "under a second");
    assert_eq!(readable_time(125.2), "about 2 min 5 s");
    let to = |name: &str, op| suggest_output(&PathBuf::from("/none").join(name), op).file_name().unwrap().to_owned();
    assert_eq!(to("a.pdf", Op::Encrypt), "a.pdf.emx");
    assert_eq!(to("a.pdf.emx", Op::Decrypt), "a.pdf");
    assert_eq!(to("a.pdf.EMX", Op::Decrypt), "a.pdf");
    assert_eq!(to("a.pdf.enx", Op::Decrypt), "a.pdf");
    assert_eq!(to("a.pdf", Op::Decrypt), "a (decrypted).pdf");
}

/// Files for the tests of many at once, by name and size.
fn make(b: &Bench, files: &[(&str, usize)]) {
    for (name, size) in files {
        let path = b.dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![name.len() as u8; *size]).unwrap();
    }
}

/// What is in a folder.
fn names(folder: PathBuf) -> Vec<String> {
    let entries = fs::read_dir(folder).unwrap().map(Result::unwrap);
    // Antivirus programs make copies that are gone within a millisecond, but still listed.
    let mut names: Vec<_> =
        entries.filter(|e| e.path().exists()).map(|e| e.file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

#[test]
fn many_files_round_trip() {
    let mut b = Bench::new("many");
    let files = [("in/a.txt", 5), ("in/empty.txt", 0), ("in/big.bin", 5 << 20), ("in/sub/a.txt", 1 << 20)];
    make(&b, &files);
    let asked = b.run("encrypt in out \"secret key\" --recursive");
    assert!(asked.contains("Encrypt 4 files? (y/n)"), "{asked}");
    assert!(asked.lines().any(|l| l.contains("At a time") && l.ends_with("2 files")), "one for each core: {asked}");
    assert!(!b.dir.join("out").exists(), "nothing happens before the answer");
    let out = b.run("y");
    // Every file keeps its own bar, and the total comes last.
    let bars: Vec<_> = out.lines().filter(|l| l.contains('█')).collect();
    assert_eq!(bars.len(), 5, "{out}");
    for (name, _) in files {
        let name = name.rsplit('/').next().unwrap();
        assert!(bars[..4].iter().any(|l| l.ends_with(&format!("100%  {name}"))), "{name}: {out}");
    }
    assert!(bars[4].starts_with("Total ") && bars[4].ends_with("100%  4 of 4 files"), "{out}");
    assert!(b.screen.pinned.is_none());
    assert_eq!(names(b.dir.join("out")), ["a.txt.emx", "big.bin.emx", "empty.txt.emx", "sub"]);
    let opened = core::decrypt_bytes(b.read("out/big.bin.emx"), core::Secret::Key(b"secret key"), 2).unwrap();
    assert!(opened == b.read("in/big.bin"), "differs from the core");
    b.run("decrypt out back \"secret key\" -r -y");
    for (name, _) in files {
        assert!(b.read(&name.replace("in/", "back/")) == b.read(name), "{name}");
    }
    let saved = fs::read_to_string(b.dir.join("config.json")).unwrap();
    assert!(!saved.contains("secret key"), "{saved}");
}

#[test]
fn many_files_replace_nothing() {
    let mut b = Bench::new("many-names");
    make(&b, &[("one/a.txt", 3), ("two/a.txt", 4), ("out/a.txt.emx", 5), ("c.jpg", 6), ("d.JPG", 7), ("e.png", 8)]);
    // The same file twice, and two that want the same name as one that exists.
    let (one, two) = (b.dir.join("one/a.txt"), b.dir.join("two/a.txt"));
    b.use_paths(vec![one.clone(), two.clone(), one.clone()]);
    b.wait();
    assert_eq!(b.many.as_ref().unwrap().items.len(), 2);
    let folder = b.dir.join("out");
    b.use_output_folder(Some(&folder));
    *b.panel.key = "secret".into();
    b.panel_start(Op::Encrypt);
    // Another program takes a name while the question is open.
    make(&b, &[("out/a.txt (1).emx", 9)]);
    b.panel_run();
    b.wait();
    assert_eq!((b.read("out/a.txt.emx").len(), b.read("out/a.txt (1).emx").len()), (5, 9));
    assert_eq!(names(folder).len(), 4, "{}", b.screen.text());
    let meter = b.meter.as_ref().unwrap();
    assert_eq!((meter.state, meter.share), (MeterState::Done, 1.0));

    // A pattern takes only what fits, and running it again skips what's encrypted.
    b.run("encrypt *.jpg . secret -y");
    let made: Vec<_> = names(b.dir.clone()).into_iter().filter(|n| n.ends_with(".emx")).collect();
    assert_eq!(made, ["c.jpg.emx", "d.JPG.emx"]);
    let again = b.run("encrypt *.jpg* new secret -y");
    assert!(again.contains("Skipped 2 files already encrypted."), "{again}");
}

#[test]
fn one_bad_file_does_not_stop_the_others() {
    let mut b = Bench::new("many-bad");
    make(&b, &[("in/a.txt", 3), ("in/b.txt", 4), ("in/c.txt", 5)]);
    let folder = b.dir.join("in");
    b.use_paths(vec![folder]);
    b.wait();
    *b.panel.key = "secret".into();
    b.panel_start(Op::Encrypt);
    fs::remove_file(b.dir.join("in/b.txt")).unwrap();
    b.panel_run();
    b.wait();
    assert_eq!(names(b.dir.join("in")), ["a.txt", "a.txt.emx", "c.txt", "c.txt.emx"]);
    let shown = b.screen.text();
    assert!(shown.contains("b.txt: ") && shown.contains("Encrypted 2 files"), "{shown}");
    assert!(shown.contains("0%  b.txt  failed") && shown.contains("2 of 3 files, 1 failed"), "{shown}");
    assert!(b.panel.problem(Field::General).unwrap().contains("1 of 3 files couldn't be encrypted"));
    assert_eq!(b.meter.as_ref().unwrap().state, MeterState::Failed);
}

#[test]
fn cancelling_many_keeps_the_finished_ones() {
    let mut b = Bench::new("many-cancel");
    make(&b, &[("in/a.txt", 3)]);
    for name in ["b.bin", "c.bin", "d.bin", "e.bin", "f.bin", "g/h.bin"] {
        let path = b.dir.join("in").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::File::create(path).unwrap().set_len(1 << 30).unwrap();
    }
    b.submit("encrypt in out secret -r -y");
    let started = Instant::now();
    while !b.dir.join("out/a.txt.emx").exists() {
        assert!(started.elapsed() < Duration::from_secs(60), "{}", b.screen.text());
        b.poll();
        std::thread::sleep(Duration::from_millis(1));
    }
    // Some of the big ones are under way, each in a place of its own.
    let started = Instant::now();
    while b.meter.as_ref().unwrap().files.as_ref().is_none_or(|f| f.active.len() < 2) {
        assert!(started.elapsed() < Duration::from_secs(60), "{}", b.screen.text());
        b.poll();
        std::thread::sleep(Duration::from_millis(1));
    }
    let mut slots: Vec<_> = b.meter.as_ref().unwrap().files.as_ref().unwrap().active.iter().map(|f| f.slot).collect();
    slots.sort();
    slots.dedup();
    assert!(slots == [0, 1], "{slots:?}");
    assert!(b.screen.pinned.as_ref().unwrap().starts_with("Total "));
    // Clearing the terminal doesn't lose the bars of the files under way.
    b.screen.clear();
    b.cancel_job();
    b.wait();
    let shown = b.screen.text();
    assert!(shown.contains("Cancelled. 1 file finished before that"), "{shown}");
    assert!(shown.contains(".bin  cancelled") && b.screen.pinned.is_none(), "{shown}");
    assert_eq!(names(b.dir.join("out")), ["a.txt.emx"], "no halves and no empty folders");
}

#[test]
fn many_files_with_rsa() {
    let mut b = Bench::new("many-rsa");
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../core/tests/fixtures");
    fs::create_dir(b.dir.join("keys")).unwrap();
    for kind in ["public", "private"] {
        fs::copy(fixtures.join(format!("TEST_ONLY_{kind}.pem")), b.dir.join(format!("keys/{kind}.pem"))).unwrap();
    }
    make(&b, &[("in/a.txt", 3), ("in/b.txt", 4)]);
    b.run("rsa dir keys");
    b.run("encrypt in/a.txt mixed.emx secret -y");
    // Which needs no password in the new format, but does in the old one.
    let refused = b.run("encrypt in old --rsa public --format 1 -y");
    assert!(refused.contains("Enter a key"), "{refused}");
    b.run("encrypt in locked --rsa public -y");
    fs::rename(b.dir.join("mixed.emx"), b.dir.join("locked/c.txt.emx")).unwrap();
    // Some open with the private key and one with the password.
    let refused = b.run("decrypt locked back secret -y");
    assert!(refused.contains("2 files were encrypted with an RSA key"), "{refused}");
    b.run("decrypt locked back secret --rsa private -y");
    assert!(b.read("back/a.txt") == b.read("in/a.txt") && b.read("back/b.txt") == b.read("in/b.txt"));
    assert!(b.read("back/c.txt") == b.read("in/a.txt"));
}

#[test]
fn mistakes_with_many_files_are_explained() {
    let mut b = Bench::new("many-mistakes");
    make(&b, &[("in/a.txt", 3), ("file.txt", 3)]);
    fs::create_dir(b.dir.join("empty")).unwrap();
    for (line, message) in [
        ("encrypt empty out secret -y", "There are no files there"),
        ("encrypt *.mp4 out secret -y", "There are no files there"),
        ("encrypt no/*.txt out secret -y", "No such folder"),
        ("encrypt i*/a.txt out secret -y", "only work in the last part"),
        ("encrypt in file.txt secret -y", "need a folder to go to"),
        ("encrypt in out abc -y", "Use at least 4 characters"),
        ("decrypt in out secret -y", "None of these files were encrypted"),
    ] {
        let out = b.run(line);
        assert!(out.contains(message), "{line}: {out}");
    }
    assert!(!b.dir.join("out").exists());
}

#[test]
fn many_damaged_files() {
    let mut b = Bench::new("many-damaged");
    make(&b, &[("in/a.bin", 3 << 20), ("in/b.bin", 2 << 20), ("in/c.bin", 9), ("in/d.bin", 2 << 20)]);
    b.run("encrypt in vault secret -y");
    b.run("encrypt in/d.bin vault/old.enx secret -y --format 1");
    let mut flipped = b.read("vault/a.bin.emx");
    flipped[1_500_000] ^= 1;
    fs::write(b.dir.join("vault/a.bin.emx"), &flipped).unwrap();
    let half = b.read("vault/b.bin.emx");
    fs::write(b.dir.join("vault/b.bin.emx"), &half[..1_500_000]).unwrap();
    // Only its name shows what this was.
    let half = b.read("vault/old.enx");
    fs::write(b.dir.join("vault/old.enx"), &half[..1_500_000]).unwrap();

    // Encrypting doesn't take the damaged ones for plain files.
    make(&b, &[("vault/new.txt", 5)]);
    let out = b.run("encrypt vault again secret -y");
    assert!(out.contains("b.bin.emx: This file is damaged") && out.contains("old.enx: "), "{out}");
    assert_eq!(names(b.dir.join("again")), ["new.txt.emx"]);
    let folder = b.dir.join("vault");
    b.use_paths(vec![folder]);
    b.wait();
    assert_eq!(b.many.as_ref().unwrap().damaged, 2);
    let single = b.dir.join("vault/b.bin.emx");
    b.use_file(&single);
    assert_eq!(b.input.as_ref().unwrap().likely_op(), Op::Decrypt);

    let out = b.run("decrypt vault back secret -y");
    assert!(out.contains("a.bin.emx: This file is damaged, at block 2") && out.contains("--force"), "{out}");
    assert!(out.contains("3 of 5 files couldn't be decrypted"), "{out}");
    assert_eq!(names(b.dir.join("back")), ["c.bin", "d.bin"]);

    let out = b.run("decrypt vault saved secret -y --force");
    assert_eq!(names(b.dir.join("saved")), ["a.bin", "b.bin", "c.bin", "d.bin", "old"], "{out}");
    assert!(out.contains("a.bin.emx: 1 damaged or missing blocks"), "{out}");
    assert!(b.read("saved/b.bin")[..1 << 20] == b.read("in/b.bin")[..1 << 20]);
    let wrong = b.run("decrypt vault none wrong-key -y");
    assert!(wrong.contains("c.bin.emx: Wrong password") && !b.dir.join("none").exists(), "{wrong}");
}

#[test]
fn many_files_of_the_old_format() {
    let mut b = Bench::new("many-old");
    make(&b, &[("in/a.txt", 3), ("in/b.txt", 2 << 20)]);
    b.run("encrypt in old secret -y --format 1");
    let expected = core::encrypt_bytes_as(core::Format::V1, b.read("in/b.txt"), b"secret", None, 2).unwrap();
    assert!(b.read("old/b.txt.emx") == expected, "differs from the core");
    fs::rename(b.dir.join("old/a.txt.emx"), b.dir.join("old/a.txt.enx")).unwrap();
    let out = b.run("decrypt old back secret -y");
    assert!(out.contains("2 files of the old format can't be checked reliably"), "{out}");
    assert!(b.read("back/a.txt") == b.read("in/a.txt") && b.read("back/b.txt") == b.read("in/b.txt"));
    // Options that make no sense are refused.
    for (line, message) in [
        ("encrypt in x secret -y --force", "Unknown option --force"),
        ("decrypt old x secret -y --format 1", "Unknown option --format"),
        ("encrypt in x secret -y --format 3", "format"),
    ] {
        let out = b.run(line);
        let out = out.split_once('\n').unwrap().1;
        assert!(out.contains(message) && !b.dir.join("x").exists(), "{line}: {out}");
    }
}

#[test]
fn many_files_in_the_panel_with_rsa() {
    let mut b = Bench::new("many-panel-rsa");
    make(&b, &[("in/a.txt", 3), ("in/b.txt", 4)]);
    let key = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../core/tests/fixtures/TEST_ONLY_public.pem");
    let folder = b.dir.join("in");
    b.use_paths(vec![folder]);
    b.wait();
    b.panel_start(Op::Encrypt);
    assert!(b.panel.problem(Field::Key).is_some() && !b.encrypts_for_rsa());
    b.use_rsa_file(&key);
    assert!(b.encrypts_for_rsa());
    b.panel_start(Op::Encrypt);
    b.panel_run();
    b.wait();
    assert_eq!(names(b.dir.join("in")), ["a.txt", "a.txt.emx", "b.txt", "b.txt.emx"], "{}", b.screen.text());
}
