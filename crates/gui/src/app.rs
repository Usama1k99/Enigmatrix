//! Everything the app knows and does, without drawing. The side panel and the
//! terminal both work through this.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use enigmatrix_core::{self as core, KeyKind};
use zeroize::{Zeroize, Zeroizing};

use crate::bulk::{Bulk, Content, Item, Outcome, Search, count, identify};
use crate::jobs::{End, FileBar, FileState, Files, Job, Reporter, Wake};
use crate::paths;
use crate::platform;
use crate::services::{self, Field, How, Op, Plan, Problem, RsaKey, readable_size, suggest_output};
use crate::settings::{Settings, UiMode, WindowMode};
use crate::terminal::history::History;
use crate::terminal::prompt::Prompt;
use crate::terminal::screen::{LiveId, Screen, Style, progress_bar};

pub enum WindowRequest {
    Mode(WindowMode),
    Close,
}

fn in_folder(file: &Path, folder: &Path) -> bool {
    file.extension().is_some_and(|x| x == "pem") && file.parent().is_some_and(|parent| paths::same_file(parent, folder))
}

/// The terminal's line for one of many files.
fn file_line(file: &FileBar) -> (String, Style) {
    let mut name = file.name.replace(['\n', '\r'], "?");
    if let Some((end, _)) = name.char_indices().nth(44) {
        name.replace_range(end.., "…");
    }
    let (note, style) = match file.state {
        FileState::Working => ("", Style::Muted),
        FileState::Done => ("", Style::Success),
        FileState::Failed => ("  failed", Style::Error),
        FileState::Cancelled => ("  cancelled", Style::Dim),
    };
    (format!("{}  {name}{note}", progress_bar((file.share * 1000.0) as u64, 1000)), style)
}

/// The file chosen in the panel.
pub struct Chosen {
    pub path: PathBuf,
    pub size: u64,
    /// For a file made by Enigmatrix: whether it needs a private RSA key.
    pub encrypted: Option<bool>,
}

impl Chosen {
    pub fn likely_op(&self) -> Op {
        if self.encrypted.is_some() { Op::Decrypt } else { Op::Encrypt }
    }
}

/// Several files chosen in the panel.
pub struct Many {
    pub items: Vec<Item>,
    /// Where the results go, if not next to each file.
    pub to: Option<PathBuf>,
    pub size: u64,
    pub encrypted: usize,
    /// How many of those can't be opened as they are.
    pub damaged: usize,
    /// How many need a private RSA key.
    pub needs_rsa: usize,
}

impl Many {
    fn new(items: Vec<Item>) -> Self {
        let number = |fits: fn(&Content) -> bool| items.iter().filter(|i| fits(&i.content)).count();
        Many {
            size: items.iter().map(|i| i.size).sum(),
            encrypted: number(|c| matches!(c, Content::Encrypted { .. } | Content::Damaged { .. })),
            damaged: number(|c| matches!(c, Content::Damaged { .. })),
            needs_rsa: number(|c| matches!(c, Content::Encrypted { needs_rsa: true })),
            to: None,
            items,
        }
    }
}

/// Looking for files on another thread.
struct Scan {
    found: Receiver<Result<Vec<Item>, String>>,
    stop: Arc<AtomicBool>,
    then: Then<Result<Vec<Item>, String>>,
}

#[derive(Default)]
pub struct Panel {
    pub key: Zeroizing<String>,
    pub show_key: bool,
    pub problems: Vec<Problem>,
    /// Waiting for the user to confirm.
    pub plan: Option<Plan>,
    /// The same for several files.
    pub bulk: Option<Bulk>,
    /// The name being typed for a new RSA pair, while that row is open.
    pub pair_name: Option<String>,
    overwrite: Option<String>,
    /// When a bad key was last refused, for the shake.
    pub refused: Option<Instant>,
}

impl Panel {
    pub fn problem(&self, field: Field) -> Option<&str> {
        self.problems.iter().find(|p| p.field == field).map(|p| p.message.as_str())
    }

    fn show(&mut self, problem: Problem) {
        if problem.field == Field::Key {
            self.refused = Some(Instant::now());
        }
        self.problems = vec![problem];
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MeterState {
    Running,
    Done,
    Cancelled,
    Failed,
}

/// The last job that reported progress.
pub struct Meter {
    pub label: String,
    pub share: f32,
    pub state: MeterState,
    /// For a job with many files.
    pub files: Option<Files>,
    pub changed: Instant,
    pub seconds: f64,
}

/// How long anything that pops up stays.
pub const ALERT_TIME: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToastKind {
    Info,
    Success,
    Error,
}

pub struct Toast {
    pub text: String,
    pub kind: ToastKind,
    /// Offer to open this folder.
    pub folder: Option<PathBuf>,
    pub shown: Instant,
}

type Then<T> = Box<dyn FnOnce(&mut App, T)>;

pub struct Running {
    pub job: Job,
    live: Option<LiveId>,
    /// The bars of the files being worked on.
    bars: HashMap<usize, LiveId>,
    shown: (u64, u64, Option<Files>),
    then: Then<End>,
}

/// What to do once a yes/no question is answered yes.
pub type Answered = Box<dyn FnOnce(&mut App)>;

pub struct App {
    pub settings: Settings,
    pub motion: bool,

    pub screen: Screen,
    pub prompt: Prompt,
    pub history: History,
    pub cwd: PathBuf,
    pub previous_cwd: Option<PathBuf>,
    pub question: Option<Answered>,
    pub(crate) queue: VecDeque<(String, bool)>,

    pub job: Option<Running>,
    scan: Option<Scan>,
    pub meter: Option<Meter>,

    pub input: Option<Chosen>,
    /// Instead of `input`, when there are several.
    pub many: Option<Many>,
    pub output: Option<PathBuf>,
    output_is_auto: bool,
    pub keys: Vec<RsaKey>,
    pub rsa_file: Option<String>,
    /// A key picked from outside the RSA folder. It's listed first.
    picked_key: Option<PathBuf>,
    pub panel: Panel,
    pub ui_mode: UiMode,
    pub toast: Option<Toast>,
    /// For the window to carry out.
    pub window: Vec<WindowRequest>,
    wake: Wake,
}

impl App {
    pub fn new(settings: Settings, cwd: PathBuf, wake: Wake) -> Self {
        let mut app = App {
            motion: true,
            screen: Screen::default(),
            prompt: Prompt::default(),
            history: History::new(settings.history()),
            cwd,
            previous_cwd: None,
            question: None,
            queue: VecDeque::new(),
            job: None,
            scan: None,
            meter: None,
            input: None,
            many: None,
            output: None,
            output_is_auto: true,
            keys: vec![],
            rsa_file: None,
            picked_key: None,
            panel: Panel::default(),
            ui_mode: settings.ui_mode(),
            toast: None,
            window: vec![],
            settings,
            wake,
        };
        app.apply_motion();
        app.refresh_keys();
        app
    }

    /// The first thing in the terminal.
    pub fn welcome(&mut self) {
        self.show_banner(350.0, true);
        let cores = self.settings.cores();
        if self.settings.benchmark(cores).is_none() {
            self.screen.muted("Running a quick benchmark so Enigmatrix can estimate times.");
            self.run_later(format!("benchmark {cores}"));
        }
    }

    pub fn resolve(&self, typed: &str) -> PathBuf {
        paths::absolute(&self.cwd.join(paths::expand(typed)))
    }

    // -- jobs ---------------------------------------------------------------

    pub fn start_job(
        &mut self,
        label: String,
        tracked: bool,
        run: impl FnOnce(&Reporter) -> Result<(), String> + Send + 'static,
        then: impl FnOnce(&mut App, End) + 'static,
    ) {
        if let Some(running) = &self.job {
            let message = format!("Wait for \"{}\" to finish first", running.job.label);
            return self.screen.error(format!("Error: {message}"));
        }
        if tracked {
            self.meter = Some(Meter {
                label: label.clone(),
                share: 0.0,
                state: MeterState::Running,
                files: None,
                changed: Instant::now(),
                seconds: 0.0,
            });
        }
        let job = Job::start(label, tracked, self.wake.clone(), run);
        self.job = Some(Running { job, live: None, bars: HashMap::new(), shown: (0, 0, None), then: Box::new(then) });
    }

    /// Take in what has happened since the last frame.
    pub fn poll(&mut self) {
        self.poll_scan();
        if let Some(running) = &self.job {
            let end = running.job.poll();
            self.follow_job(end);
        }
        self.run_queued();
        // Here and not where it's drawn, which only happens while the panel is open.
        self.toast.take_if(|toast| toast.shown.elapsed() >= ALERT_TIME);
        if std::mem::take(&mut self.history.changed) {
            self.settings.save_history(&self.history.to_save());
        }
    }

    fn follow_job(&mut self, end: Option<End>) {
        let Some(running) = &mut self.job else { return };
        let (done, total) = running.job.progress();
        let now = (done, total, running.job.files());
        for bar in running.job.take_bars().into_values() {
            let (text, style) = file_line(&bar);
            // Each file keeps its line, below those of the files before it.
            let known = running.bars.get(&bar.index).copied();
            if !known.is_some_and(|id| self.screen.set_live(id, &text, style)) {
                running.bars.insert(bar.index, self.screen.live(&text, style));
            }
            if bar.state != FileState::Working {
                running.bars.remove(&bar.index);
            }
        }
        if running.job.tracked && total > 0 && running.shown != now {
            let bar = progress_bar(done, total);
            if let Some(files) = &now.2 {
                let failed = if files.failed > 0 { format!(", {} failed", files.failed) } else { String::new() };
                self.screen.pinned = Some(format!("Total  {bar}  {} of {}{failed}", files.done, count(files.count)));
            } else if !running.live.is_some_and(|id| self.screen.set_live(id, &bar, Style::Muted)) {
                running.live = Some(self.screen.live(&bar, Style::Muted));
            }
            if let Some(meter) = &mut self.meter {
                meter.share = done as f32 / total as f32;
                meter.files.clone_from(&now.2);
            }
            running.shown = now;
        }
        let Some(end) = end else { return };
        let Some(running) = self.job.take() else { return };
        if let Some(total) = self.screen.pinned.take() {
            self.screen.plain(total);
        }
        if running.job.tracked
            && let Some(meter) = &mut self.meter
        {
            meter.changed = Instant::now();
            meter.seconds = end.seconds;
            meter.state = match &end.result {
                Ok(()) => MeterState::Done,
                Err(_) if end.cancelled() => MeterState::Cancelled,
                Err(_) => MeterState::Failed,
            };
            if end.result.is_ok() {
                meter.share = 1.0;
            }
        }
        match &end.result {
            Ok(()) if running.job.tracked => {
                self.screen.muted(format!("Time taken for operation: {:.6} s", end.seconds));
            }
            Ok(()) => {}
            // With many files, some may be finished: `run_bulk` tells.
            Err(_) if end.cancelled() && running.job.files().is_some() => {}
            Err(_) if end.cancelled() => self.screen.muted("Cancelled. No output file was written."),
            Err(e) => self.screen.error(format!("Error: {e}")),
        }
        let note = end.note.clone();
        (running.then)(self, end);
        if let Some(note) = note {
            self.screen.line(&note, Style::Amber);
        }
    }

    pub fn cancel_job(&mut self) {
        if let Some(running) = &self.job {
            running.job.cancel();
        }
        if let Some(scan) = &self.scan {
            scan.stop.store(true, Relaxed);
        }
    }

    /// Whether what's typed has to wait.
    pub fn busy(&self) -> bool {
        self.job.is_some() || self.scan.is_some()
    }

    // -- many files ---------------------------------------------------------

    /// Find files without holding up the window, then go on with them.
    pub fn look(&mut self, search: Search, then: impl FnOnce(&mut App, Result<Vec<Item>, String>) + 'static) {
        if self.scan.is_some() {
            return self.notify(ToastKind::Info, "Still looking through the other files");
        }
        let stop = Arc::new(AtomicBool::new(false));
        let (sender, found) = mpsc::channel();
        let (stopped, wake) = (stop.clone(), self.wake.clone());
        std::thread::spawn(move || {
            let _ = sender.send(search.run(&stopped));
            drop(sender);
            wake();
        });
        self.scan = Some(Scan { found, stop, then: Box::new(then) });
    }

    pub fn looking(&self) -> bool {
        self.scan.is_some()
    }

    fn poll_scan(&mut self) {
        let Some(scan) = &self.scan else { return };
        let found = match scan.found.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("It stopped unexpectedly".into()),
            Ok(found) => found,
        };
        if let Some(scan) = self.scan.take() {
            (scan.then)(self, found);
        }
    }

    /// Run the files and print what became of them, then go on.
    pub fn run_bulk(&mut self, bulk: Bulk, then: impl FnOnce(&mut App, End) + 'static) {
        let (op, files, skipped) = (bulk.op, count(bulk.len()), bulk.skipped_note());
        let to = bulk.to.as_ref().map_or("next to each file".into(), |to| to.display().to_string());
        let outcome: Arc<Mutex<Outcome>> = bulk.outcome.clone();
        self.screen.muted(format!("{} {files}…", op.doing()));
        self.start_job(
            format!("{} {files}", op.verb()),
            true,
            move |job| bulk.run(job),
            move |app, end| {
                let outcome = std::mem::take(&mut *outcome.lock().unwrap());
                const LISTED: usize = 20;
                for (path, why) in outcome.failed.iter().take(LISTED) {
                    app.screen.error(format!("  {}: {why}", path.display()));
                }
                if outcome.failed.len() > LISTED {
                    app.screen.error(format!("  …and {} more", outcome.failed.len() - LISTED));
                }
                for (path, blocks) in outcome.salvaged.iter().take(LISTED) {
                    let text = format!("  {}: {blocks} damaged or missing blocks are wrong", path.display());
                    app.screen.line(&text, Style::Amber);
                }
                if outcome.salvaged.len() > LISTED {
                    app.screen.line(format!("  …and {} more", outcome.salvaged.len() - LISTED), Style::Amber);
                }
                if end.cancelled() {
                    let kept = count(outcome.done);
                    app.screen.muted(format!("Cancelled. {kept} finished before that, and nothing half done is left."));
                } else if outcome.done > 0 {
                    app.screen.success(format!("{} {}  →  {to}", op.done(), count(outcome.done)));
                }
                if let Some(note) = skipped {
                    app.screen.muted(format!("Skipped {note}."));
                }
                then(app, end);
            },
        );
    }

    /// Before closing: stop a running encryption and let it clean up after itself.
    pub fn shut_down(&mut self) {
        self.settings.save_history(&self.history.to_save());
        self.scan = None;
        if let Some(running) = self.job.take().filter(|r| r.job.tracked) {
            running.job.cancel();
            running.job.wait();
        }
    }

    // -- file ---------------------------------------------------------------

    /// False if it can't be read, with the reason under the file.
    pub fn set_input(&mut self, path: &Path) -> bool {
        let path = paths::absolute(path);
        self.panel.problems.clear();
        let meta = match path.metadata() {
            Ok(meta) => meta,
            Err(error) => {
                let text = match error.kind() {
                    std::io::ErrorKind::NotFound => format!("\"{}\" doesn't exist", paths::file_name(&path)),
                    _ => format!("Can't open \"{}\": {error}", paths::file_name(&path)),
                };
                self.panel.show(Problem::new(Field::File, text));
                return false;
            }
        };
        let encrypted = match identify(&path) {
            Content::Encrypted { needs_rsa } => Some(needs_rsa),
            // Decrypting tells what's wrong. Encrypting it again would only hide that.
            Content::Damaged { needs_rsa, .. } => Some(needs_rsa == Some(true)),
            _ => None,
        };
        let chosen = Chosen { path, size: meta.len(), encrypted };
        if self.output_is_auto {
            self.output = Some(suggest_output(&chosen.path, chosen.likely_op()));
        }
        self.input = Some(chosen);
        self.many = None;
        self.panel.bulk = None;
        true
    }

    /// A file the user just picked or dropped.
    pub fn use_file(&mut self, path: &Path) {
        self.output_is_auto = true;
        if self.set_input(path)
            && let Some(chosen) = &self.input
        {
            let (path, size) = (chosen.path.display().to_string(), readable_size(chosen.size));
            self.screen.muted(format!("Selected file: {path} ({size})"));
        }
    }

    /// What the user picked or dropped: files, or folders for everything in them.
    pub fn use_paths(&mut self, sources: Vec<PathBuf>) {
        if let [file] = sources.as_slice()
            && !file.is_dir()
        {
            return self.use_file(file);
        }
        self.panel.problems.clear();
        self.look(Search { sources, recursive: true, ..Search::default() }, |app, found| match found {
            Ok(items) if items.is_empty() => app.panel.show(Problem::new(Field::File, "There are no files there")),
            Ok(items) if items.len() == 1 => app.use_file(&items[0].path),
            Ok(items) => {
                let many = Many::new(items);
                let (files, size) = (count(many.items.len()), readable_size(many.size));
                app.clear_choice();
                app.screen.muted(format!("Selected {files} ({size})"));
                app.many = Some(many);
            }
            Err(why) if why == core::Error::Cancelled.to_string() => {}
            Err(why) => app.panel.show(Problem::new(Field::File, why)),
        });
    }

    /// Put the results of several files in this folder, or next to each file.
    pub fn use_output_folder(&mut self, folder: Option<&Path>) {
        if let Some(many) = &mut self.many {
            many.to = folder.map(paths::absolute);
            self.panel.problems.retain(|p| p.field != Field::File);
        }
    }

    pub fn has_input(&self) -> bool {
        self.input.is_some() || self.many.is_some()
    }

    pub fn likely_op(&self) -> Op {
        match (&self.many, &self.input) {
            (Some(many), _) if many.encrypted * 2 > many.items.len() => Op::Decrypt,
            (None, Some(input)) => input.likely_op(),
            _ => Op::Encrypt,
        }
    }

    /// Whether everything that's chosen opens with a private RSA key and nothing else.
    pub fn needs_only_rsa(&self) -> bool {
        match (&self.many, &self.input) {
            (Some(many), _) => many.needs_rsa == many.items.len(),
            (None, input) => input.as_ref().is_some_and(|i| i.encrypted == Some(true)),
        }
    }

    /// Whether encrypting what's chosen would use an RSA key, and so no password.
    pub fn encrypts_for_rsa(&self) -> bool {
        let plain = match (&self.many, &self.input) {
            (Some(many), _) => many.encrypted == 0,
            (None, input) => input.as_ref().is_some_and(|i| i.encrypted.is_none()),
        };
        plain && self.rsa_file.is_some()
    }

    /// Whether the user is being asked to confirm.
    pub fn confirming(&self) -> bool {
        self.panel.plan.is_some() || self.panel.bulk.is_some()
    }

    pub fn stop_confirming(&mut self) {
        self.panel.plan = None;
        self.panel.bulk = None;
    }

    /// Let go of the chosen file, keeping the key and the RSA selection.
    pub fn clear_input(&mut self) {
        self.clear_choice();
        self.screen.muted("No file selected.");
    }

    fn clear_choice(&mut self) {
        self.input = None;
        self.many = None;
        self.output = None;
        self.output_is_auto = true;
        self.stop_confirming();
        self.panel.problems.retain(|p| p.field != Field::File);
    }

    pub fn output_is_custom(&self) -> bool {
        self.output.is_some() && !self.output_is_auto
    }

    /// Go back to the suggested name, next to the input.
    pub fn suggest_output_again(&mut self) {
        self.output_is_auto = true;
        self.output = self.input.as_ref().map(|i| suggest_output(&i.path, i.likely_op()));
        self.panel.problems.retain(|p| p.field != Field::File);
    }

    pub fn use_output(&mut self, path: &Path) {
        let path = paths::absolute(path);
        if self.input.as_ref().is_some_and(|i| paths::same_file(&i.path, &path)) {
            return self.panel.show(Problem::new(Field::File, "Input and output can't be the same file"));
        }
        self.panel.problems.clear();
        self.screen.muted(format!("Output: {}", path.display()));
        self.output = Some(path);
        self.output_is_auto = false;
    }

    // -- RSA ----------------------------------------------------------------

    pub fn refresh_keys(&mut self) {
        self.keys = services::rsa_keys(self.settings.rsa_folder());
        if let Some(path) =
            self.picked_key.take_if(|p| !p.is_file() || self.settings.rsa_folder().is_some_and(|f| in_folder(p, f)))
        {
            // It's gone, or the folder lists it now.
            if self.rsa_file.as_deref() == Some(&*path.to_string_lossy()) {
                self.rsa_file = Some(paths::file_name(&path));
            }
        }
        if let Some(path) = &self.picked_key {
            let key = RsaKey { file: path.to_string_lossy().into_owned(), kind: services::detect(path) };
            self.keys.insert(0, key);
        }
        if !self.keys.iter().any(|k| Some(&k.file) == self.rsa_file.as_ref()) {
            self.rsa_file = None;
        }
    }

    pub fn set_rsa_folder(&mut self, folder: &Path) -> Result<(), Problem> {
        if !folder.is_dir() {
            return Err(Problem::new(Field::Rsa, format!("No such folder: \"{}\"", folder.display())));
        }
        self.settings.set_rsa_folder(folder);
        // A key of the same name in the new folder is another key.
        self.rsa_file.take_if(|file| !Path::new(file).is_absolute());
        self.refresh_keys();
        Ok(())
    }

    /// Select a key file from anywhere, whether or not there's an RSA folder.
    pub fn use_rsa_file(&mut self, path: &Path) {
        let path = paths::absolute(path);
        if services::detect(&path).is_none() {
            let text = format!("\"{}\" isn't an RSA key in PEM format", paths::file_name(&path));
            return self.panel.show(Problem::new(Field::Rsa, text));
        }
        self.rsa_file = Some(path.to_string_lossy().into_owned());
        self.picked_key = Some(path);
        self.refresh_keys();
        self.panel_select_rsa(self.rsa_file.clone());
    }

    /// Advice about the RSA selection for the chosen file, before anything is run.
    pub fn rsa_note(&self) -> Option<&'static str> {
        let chosen = self.keys.iter().find(|k| Some(&k.file) == self.rsa_file.as_ref());
        if let Some(many) = &self.many {
            return match chosen.map(|k| k.kind) {
                None if many.needs_rsa > 0 => Some("Choose the private key that opens these files."),
                Some(Some(KeyKind::Public)) if many.needs_rsa > 0 => {
                    Some("This is a public key. Decrypting needs the private one.")
                }
                Some(Some(KeyKind::Private)) if many.encrypted == 0 => {
                    Some("This is a private key. Encrypting needs a public one.")
                }
                _ => None,
            };
        }
        let input = self.input.as_ref()?;
        match (input.encrypted, chosen.map(|k| k.kind)) {
            (None, Some(Some(KeyKind::Private))) => Some("This is a private key. Encrypting needs a public one."),
            (Some(true), Some(Some(KeyKind::Public))) => Some("This is a public key. The file needs its private one."),
            (Some(true), None) => Some("Choose the private key that opens this file."),
            (Some(false), Some(_)) => Some("Not needed: this file opens with its key alone."),
            _ => None,
        }
    }

    pub fn pair_exists(&self, name: &str) -> bool {
        self.settings.rsa_folder().is_some_and(|f| f.join(format!("{name}_private.pem")).exists())
    }

    pub fn generate_pair(&mut self, name: String) {
        let Some(folder) = self.settings.rsa_folder().map(Path::to_path_buf) else { return };
        self.screen.muted(format!("Generating a {}-bit RSA key pair…", core::RSA_KEY_BITS));
        let file_name = name.clone();
        let run = move |_: &Reporter| {
            std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
            let pair = core::KeyPair::generate(core::RSA_KEY_BITS).map_err(|e| e.to_string())?;
            pair.save(&folder, &file_name).map(drop).map_err(|e| e.to_string())
        };
        self.start_job(format!("RSA pair {name}"), false, run, move |app, end| {
            match end.result {
                Ok(()) => {
                    app.refresh_keys();
                    app.screen.success(format!("Created {name}_public.pem and {name}_private.pem"));
                    app.notify(ToastKind::Success, format!("Created RSA key pair \"{name}\""));
                }
                Err(e) => app.notify(ToastKind::Error, e),
            };
        });
    }

    // -- the side panel -----------------------------------------------------

    pub fn notify(&mut self, kind: ToastKind, text: impl Into<String>) {
        self.toast = Some(Toast { text: text.into(), kind, folder: None, shown: Instant::now() });
    }

    pub fn panel_select_rsa(&mut self, file: Option<String>) {
        if let Some(key) = file.as_ref().and_then(|f| self.keys.iter().find(|k| k.file == *f)) {
            self.screen.muted(format!("RSA key: {} ({})", key.file, key.kind_name()));
        }
        self.rsa_file = file;
        self.panel.problems.retain(|p| p.field != Field::Rsa);
    }

    pub fn panel_generate_key(&mut self) {
        const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789!@#$%^&*-_=+";
        let mut key = Zeroizing::new(String::with_capacity(24));
        while key.len() < 24 {
            let mut random = Zeroizing::new([0u8; 64]);
            if getrandom::fill(random.as_mut()).is_err() {
                return self.panel.show(Problem::new(Field::Key, "The system couldn't provide random numbers"));
            }
            // Bytes past the last whole multiple would favour some characters.
            let fair = 256 / ALPHABET.len() * ALPHABET.len();
            let usable = random.iter().filter(|b| usize::from(**b) < fair);
            let missing = 24 - key.len();
            key.extend(usable.take(missing).map(|b| ALPHABET[usize::from(*b) % ALPHABET.len()] as char));
        }
        self.panel.key = key;
        self.panel.show_key = true;
        self.notify(ToastKind::Info, "Generated a 24-character key. Copy it somewhere safe.");
    }

    pub fn panel_create_pair(&mut self) {
        let Some(name) = self.panel.pair_name.as_ref().map(|n| n.trim().to_owned()) else { return };
        if let Err(problem) = services::check_pair_name(&name) {
            return self.panel.show(problem);
        }
        if self.pair_exists(&name) && self.panel.overwrite.as_ref() != Some(&name) {
            let message = format!("\"{name}\" already exists. Press Create again to replace it.");
            self.panel.overwrite = Some(name);
            return self.panel.show(Problem::new(Field::Rsa, message));
        }
        self.panel.overwrite = None;
        self.panel.pair_name = None;
        self.panel.problems.clear();
        self.generate_pair(name);
    }

    pub fn panel_is_empty(&self) -> bool {
        !self.has_input() && self.panel.key.is_empty() && self.rsa_file.is_none() && self.panel.problems.is_empty()
    }

    /// Check the inputs and, if they're fine, ask for confirmation.
    pub fn panel_start(&mut self, op: Op) {
        self.panel.problems.clear();
        if let Some(many) = &self.many {
            let rsa = self.rsa_file.as_deref();
            match Bulk::new(&self.settings, op, &many.items, many.to.as_deref(), &self.panel.key, rsa, How::default()) {
                Ok(bulk) => {
                    self.panel.bulk = Some(bulk);
                    self.toast = None;
                }
                Err(problem) => self.panel.show(problem),
            }
            return;
        }
        let input = self.input.as_ref().map(|i| i.path.as_path());
        let output = match (&self.output, input) {
            (Some(output), _) if !self.output_is_auto => Some(output.clone()),
            (_, input) => input.map(|i| suggest_output(i, op)),
        };
        let rsa = self.rsa_file.as_deref();
        match Plan::new(&self.settings, op, input, output.as_deref(), &self.panel.key, rsa, How::default()) {
            Ok(plan) => {
                self.panel.plan = Some(plan);
                // It would cover the buttons.
                self.toast = None;
            }
            Err(problem) => self.panel.show(problem),
        }
    }

    pub fn panel_run(&mut self) {
        if let Some(bulk) = self.panel.bulk.take() {
            return self.panel_run_bulk(bulk);
        }
        let Some(plan) = self.panel.plan.take() else { return };
        self.screen.mark();
        self.screen.muted(format!("{} {}…", plan.op.doing(), plan.input.display()));
        let label = format!("{} {}", plan.op.verb(), paths::file_name(&plan.input));
        let (op, input, output) = (plan.op, plan.input.clone(), plan.output.clone());
        self.start_job(
            label,
            true,
            move |job| plan.run(job),
            move |app, end| match end.result {
                Ok(()) => {
                    app.screen.success(format!("{} {}  →  {}", op.done(), input.display(), output.display()));
                    let text = format!("{} {} in {:.1} s", op.done(), paths::file_name(&output), end.seconds);
                    app.notify(ToastKind::Success, text);
                    if let Some(toast) = &mut app.toast {
                        toast.folder = output.parent().map(Path::to_path_buf);
                    }
                    app.output_is_auto = true;
                    if let Some(path) = app.input.as_ref().map(|i| i.path.clone()) {
                        app.set_input(&path);
                    }
                }
                Err(_) if end.cancelled() => {}
                Err(e) => {
                    app.notify(ToastKind::Error, e.clone());
                    app.panel.show(Problem::new(Field::General, e));
                }
            },
        );
    }

    fn panel_run_bulk(&mut self, bulk: Bulk) {
        self.screen.mark();
        let (op, files, folder) = (bulk.op, count(bulk.len()), bulk.folder());
        self.run_bulk(bulk, move |app, end| {
            match &end.result {
                Ok(()) => app.notify(ToastKind::Success, format!("{} {files} in {:.1} s", op.done(), end.seconds)),
                Err(_) if end.cancelled() => return,
                Err(e) => {
                    app.notify(ToastKind::Error, e.clone());
                    app.panel.show(Problem::new(Field::General, format!("{e}. The terminal lists why.")));
                }
            }
            if let Some(toast) = &mut app.toast {
                toast.folder = folder;
            }
        });
    }

    pub fn panel_reset(&mut self) {
        self.panel.key.zeroize();
        self.panel = Panel::default();
        self.clear_choice();
        self.rsa_file = None;
        self.picked_key = None;
        self.refresh_keys();
        self.screen.line("Reset the file, key and RSA selection.", Style::Muted);
    }

    // -- modes --------------------------------------------------------------

    pub fn apply_motion(&mut self) {
        self.motion = self.settings.motion() && platform::animations_enabled();
        self.screen.typing_effect = self.motion;
    }

    pub fn apply_preferences(&mut self) {
        self.window.push(WindowRequest::Mode(self.settings.window_mode()));
        self.ui_mode = self.settings.ui_mode();
        self.apply_motion();
    }
}
