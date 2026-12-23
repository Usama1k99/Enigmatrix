//! Many files in one go: finding them, planning where each result goes, and running
//! them on the engine's queue.
//!
//! Nothing here replaces a file, and one file that fails doesn't stop the others.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use enigmatrix_core::{self as core, Event, Limits, Queue, Secret, Task};
use zeroize::Zeroizing;

use crate::jobs::{FileBar, FileState, Files, Reporter};
use crate::paths;
use crate::services::{
    Field, How, Op, Problem, check_key, has_encrypted_name, output_name, readable_size, readable_time, rsa_path,
};
use crate::settings::Settings;

/// More than this is likely a whole drive chosen by accident.
const MOST_FILES: usize = 100_000;

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Content {
    Plain,
    /// Made by Enigmatrix.
    Encrypted {
        needs_rsa: bool,
    },
    /// Encrypted, but something is wrong or missing. Never taken for a plain file.
    Damaged {
        why: String,
        /// None if not even that can be told.
        needs_rsa: Option<bool>,
    },
    Unreadable(String),
}

pub fn identify(path: &Path) -> Content {
    match core::Info::read(path) {
        Ok(info) => Content::Encrypted { needs_rsa: info.needs_private_key() },
        // The old format has nothing to recognise a cut-off file by but its name.
        Err(core::Error::NotEncrypted) if !has_encrypted_name(path) => Content::Plain,
        Err(e @ (core::Error::NotEncrypted | core::Error::Damaged { .. })) => {
            let header = File::open(path).map_err(Into::into).and_then(|mut file| core::Header::read(&mut file));
            Content::Damaged { why: e.to_string(), needs_rsa: header.ok().map(|h| h.wrapped_key.is_some()) }
        }
        Err(e) => Content::Unreadable(e.to_string()),
    }
}

/// A file that was found.
#[derive(Clone, Debug)]
pub struct Item {
    pub path: PathBuf,
    pub size: u64,
    pub content: Content,
    /// The folder it goes to, inside the one for all results.
    under: PathBuf,
}

/// Where to look for files.
#[derive(Clone, Default)]
pub struct Search {
    /// Files, and folders to take the files of.
    pub sources: Vec<PathBuf>,
    /// Only names like this, with `*` and `?`.
    pub pattern: Option<String>,
    /// Look in the folders inside folders too.
    pub recursive: bool,
    /// Leave out this folder, where the results go.
    pub except: Option<PathBuf>,
}

pub fn has_wildcard(path: &Path) -> bool {
    path.to_string_lossy().contains(['*', '?'])
}

/// Whether a file name fits a pattern, ignoring case.
fn fits(name: &str, pattern: &str) -> bool {
    let lower = |text: &str| text.to_lowercase().chars().collect::<Vec<_>>();
    let (name, pattern) = (lower(name), lower(pattern));
    let (mut n, mut p) = (0, 0);
    // Where to go on if what follows the last `*` doesn't fit after all.
    let mut retry = None;
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                retry = Some((p + 1, n));
                p += 1;
            }
            Some(c) if *c == '?' || *c == name[n] => (n, p) = (n + 1, p + 1),
            _ => {
                let Some((after, from)) = retry else { return false };
                retry = Some((after, from + 1));
                (p, n) = (after, from + 1);
            }
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}

/// Equal for paths that could be the same file on some system, where case may not count.
fn same_key(path: &Path) -> String {
    paths::absolute(path).to_string_lossy().to_lowercase()
}

impl Search {
    /// The files, each once. Slow for big folders, so call it from another thread.
    pub fn run(&self, stop: &AtomicBool) -> Result<Vec<Item>, String> {
        let mut found = Found { search: self, stop, seen: HashSet::new(), items: vec![] };
        for source in &self.sources {
            if !source.is_dir() {
                found.add(source, Path::new(""))?;
                continue;
            }
            // Folders with files of the same name stay apart.
            let several = self.sources.len() > 1;
            let under = source.file_name().filter(|_| several).map(PathBuf::from).unwrap_or_default();
            if let Err(e) = source.read_dir() {
                return Err(format!("Can't open \"{}\": {e}", source.display()));
            }
            found.folder(source, &under)?;
        }
        Ok(found.items)
    }
}

struct Found<'a> {
    search: &'a Search,
    stop: &'a AtomicBool,
    seen: HashSet<PathBuf>,
    items: Vec<Item>,
}

impl Found<'_> {
    fn folder(&mut self, folder: &Path, under: &Path) -> Result<(), String> {
        let entries = match folder.read_dir() {
            Ok(entries) => entries,
            Err(e) => {
                // The rest can go on. It's listed with the files that failed.
                let content = Content::Unreadable(e.to_string());
                self.items.push(Item { path: folder.into(), size: 0, content, under: under.into() });
                return Ok(());
            }
        };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|e| e.file_name().to_string_lossy().to_lowercase());
        for entry in entries {
            let path = entry.path();
            // Links to folders aren't followed: they can lead in circles.
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                let except = self.search.except.as_ref().is_some_and(|e| same_key(e) == same_key(&path));
                if self.search.recursive && !except {
                    self.folder(&path, &under.join(entry.file_name()))?;
                }
            } else if path.is_file()
                && self.search.pattern.as_ref().is_none_or(|p| fits(&entry.file_name().to_string_lossy(), p))
            {
                self.add(&path, under)?;
            }
        }
        Ok(())
    }

    fn add(&mut self, path: &Path, under: &Path) -> Result<(), String> {
        if self.stop.load(Relaxed) {
            return Err(core::Error::Cancelled.to_string());
        }
        // Elsewhere, names that differ in case can be two files.
        let key = if cfg!(windows) { same_key(path).into() } else { paths::absolute(path) };
        if !self.seen.insert(key) {
            return Ok(());
        }
        if self.items.len() >= MOST_FILES {
            return Err(format!("There are more than {MOST_FILES} files. Choose fewer at a time."));
        }
        let content = identify(path);
        let size = path.metadata().map_or(0, |m| m.len());
        self.items.push(Item { path: path.into(), size, content, under: under.into() });
        Ok(())
    }
}

struct Entry {
    input: PathBuf,
    output: PathBuf,
    /// Its share of the work: bytes on the encrypted side.
    weight: u64,
    needs_rsa: bool,
}

/// What became of the files.
#[derive(Default)]
pub struct Outcome {
    pub done: usize,
    pub failed: Vec<(PathBuf, String)>,
    /// Results with this many blocks that are wrong, which only `force` lets pass.
    pub salvaged: Vec<(PathBuf, u64)>,
    /// Results that may be wrong, as the old format can't tell.
    unverified: usize,
    damaged: bool,
}

/// Files that are ready to run, with a free name for each result.
pub struct Bulk {
    pub op: Op,
    entries: Vec<Entry>,
    /// Encrypted ones when encrypting, others when decrypting.
    pub skipped: usize,
    /// They count as failed.
    unusable: Vec<(PathBuf, String)>,
    how: How,
    damaged: bool,
    /// The folder for the results; None puts each next to its file.
    pub to: Option<PathBuf>,
    key: Zeroizing<String>,
    pub rsa: Option<PathBuf>,
    pub cores: usize,
    pub size: u64,
    pub seconds: Option<f64>,
    pub outcome: Arc<Mutex<Outcome>>,
}

pub fn count(files: usize) -> String {
    format!("{files} file{}", if files == 1 { "" } else { "s" })
}

impl Bulk {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        settings: &Settings,
        op: Op,
        items: &[Item],
        to: Option<&Path>,
        key: &str,
        rsa: Option<&str>,
        how: How,
    ) -> Result<Self, Problem> {
        if let Some(to) = to.filter(|to| to.exists() && !to.is_dir()) {
            let text = format!("Several files need a folder to go to, and \"{}\" is a file", to.display());
            return Err(Problem::new(Field::File, text));
        }
        let (mut entries, mut unusable, mut skipped, mut size, mut damaged) = (vec![], vec![], 0, 0, false);
        let mut taken = HashSet::new();
        for item in items {
            let needs_rsa = match (&item.content, op) {
                (Content::Damaged { needs_rsa: Some(needs_rsa), .. }, Op::Decrypt) if how.force => *needs_rsa,
                (Content::Damaged { why, .. } | Content::Unreadable(why), _) => {
                    damaged |= matches!(item.content, Content::Damaged { .. });
                    unusable.push((item.path.clone(), why.clone()));
                    continue;
                }
                (Content::Plain, Op::Encrypt) => false,
                (Content::Encrypted { needs_rsa }, Op::Decrypt) => *needs_rsa,
                _ => {
                    skipped += 1;
                    continue;
                }
            };
            let name = output_name(&item.path, op);
            let wanted = match to {
                Some(to) => to.join(&item.under).join(paths::file_name(&name)),
                None => name,
            };
            let output = paths::free_where(wanted, |p| p.exists() || taken.contains(&same_key(p)));
            taken.insert(same_key(&output));
            let weight = if op == Op::Encrypt { how.format.encrypted_size(item.size) } else { item.size };
            size += item.size;
            entries.push(Entry { input: item.path.clone(), output, weight, needs_rsa });
        }
        if entries.is_empty() {
            let text = match (items.is_empty(), unusable.first(), op) {
                (true, ..) => "There are no files there".into(),
                (_, Some((path, why)), _) => {
                    let more =
                        if unusable.len() > 1 { format!(" (and {} more)", unusable.len() - 1) } else { String::new() };
                    format!("Can't use \"{}\"{more}: {why}", paths::file_name(path))
                }
                (.., Op::Encrypt) => "All of these files are encrypted already".into(),
                (.., Op::Decrypt) => "None of these files were encrypted with Enigmatrix".into(),
            };
            return Err(Problem::new(Field::File, text));
        }

        let locked = entries.iter().filter(|e| e.needs_rsa).count();
        if locked > 0 && rsa.is_none() {
            let text = format!("{} encrypted with an RSA key. Choose its private key.", were(locked));
            return Err(Problem::new(Field::Rsa, text));
        }
        // With RSA, format 2 uses a random key.
        let for_rsa = op == Op::Encrypt && rsa.is_some() && how.format == core::Format::V2;
        if locked < entries.len() && !for_rsa {
            check_key(key)?;
        }
        // Files that open with the key alone have no use for a private key.
        let rsa = rsa.filter(|_| op == Op::Encrypt || locked > 0).map(|rsa| rsa_path(settings, rsa, op)).transpose()?;
        let cores = settings.cores();
        let work: u64 = entries.iter().map(|e| e.weight).sum();
        let seconds = settings.benchmark(cores).map(|bm| work as f64 / (100 << 20) as f64 * bm * 1.25);
        Ok(Bulk {
            op,
            entries,
            skipped,
            unusable,
            how,
            damaged,
            to: to.map(Path::to_path_buf),
            key: Zeroizing::new(key.to_owned()),
            rsa,
            cores,
            size,
            seconds,
            outcome: Arc::default(),
        })
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Files at a time: one for each core that may be used. When few are left, the engine
    /// gives them the cores that are free.
    fn at_once(&self) -> usize {
        self.cores.clamp(1, self.len().max(1))
    }

    /// The folder to show once it's done.
    pub fn folder(&self) -> Option<PathBuf> {
        self.to.clone().or_else(|| Some(self.entries.first()?.output.parent()?.to_path_buf()))
    }

    pub fn skipped_note(&self) -> Option<String> {
        let why = if self.op == Op::Encrypt { "already encrypted" } else { "not encrypted" };
        (self.skipped > 0).then(|| format!("{} {why}", count(self.skipped)))
    }

    pub fn rows(&self) -> Vec<(&'static str, String)> {
        let mut rows = vec![("Files", self.len().to_string()), ("Size", readable_size(self.size))];
        if self.op == Op::Encrypt {
            let after = self.entries.iter().map(|e| e.weight).sum();
            rows.push(("Size after", format!("about {}", readable_size(after))));
        }
        let to = self.to.as_ref().map_or("next to each file".into(), |to| to.display().to_string());
        rows.push(("Output", to));
        if let Some(rsa) = &self.rsa {
            rows.push(("RSA key", paths::file_name(rsa)));
        }
        rows.push(("Cores", self.cores.to_string()));
        rows.push(("At a time", count(self.at_once())));
        if let Some(seconds) = self.seconds {
            rows.push(("Time", readable_time(seconds)));
        }
        rows.extend(self.skipped_note().map(|note| ("Skipping", note)));
        if !self.unusable.is_empty() {
            rows.push(("Can't use", count(self.unusable.len())));
        }
        rows
    }

    /// Work through the files. An error says how many failed; `outcome` has the reasons.
    pub fn run(&self, job: &Reporter) -> Result<(), String> {
        let pem = self.rsa.as_ref().map(std::fs::read_to_string).transpose().map_err(|e| e.to_string())?;
        let pem = pem.map(Zeroizing::new);
        let pem = pem.as_ref().map(|pem| pem.as_str());
        let (public, private) = match self.op {
            Op::Encrypt => (pem.map(core::PublicKey::from_pem).transpose().map_err(|e| e.to_string())?, None),
            Op::Decrypt => (None, pem.map(core::PrivateKey::from_pem).transpose().map_err(|e| e.to_string())?),
        };
        self.outcome().failed.clone_from(&self.unusable);
        self.outcome().damaged = self.damaged;

        let total: u64 = self.entries.iter().map(|e| e.weight).sum();
        let files = Files { count: self.len(), at_once: self.at_once(), ..Files::default() };
        let live = Mutex::new(Live { files, active: BTreeMap::new(), work: 0 });
        job.show(0, total, live.lock().unwrap().files.clone(), None);

        let queue = Queue::new(Limits { threads: self.cores, files: self.at_once(), ..Limits::default() });
        let made = self.make_folders();
        let mut ids = HashMap::new();
        let mut planned: HashSet<_> = self.entries.iter().map(|e| same_key(&e.output)).collect();
        for (index, entry) in self.entries.iter().enumerate() {
            // Something may have taken the name while the user was deciding.
            let mut output = entry.output.clone();
            if output.exists() {
                output = paths::free_where(output, |p| p.exists() || planned.contains(&same_key(p)));
                planned.insert(same_key(&output));
            }
            let task = match &private {
                Some(rsa) if entry.needs_rsa => Task::decrypt(&entry.input, &output, Secret::PrivateKey(rsa)),
                _ if self.op == Op::Decrypt => Task::decrypt(&entry.input, &output, Secret::Key(self.key.as_bytes())),
                _ => Task::encrypt(&entry.input, &output, self.key.as_bytes(), public.as_ref()).format(self.how.format),
            };
            let task = if self.how.force { task.force() } else { task };
            match queue.add(task) {
                Ok(id) => drop(ids.insert(id, index)),
                Err(e) => {
                    let bar = self.finished(&live, index, Err(e));
                    report(job, &live, total, bar);
                }
            }
        }
        queue.close();

        let stopped = AtomicBool::new(false);
        let disk_full = AtomicBool::new(false);
        queue.run(&|id, event| {
            let index = ids[&id];
            let bar = match event {
                Event::Started { .. } => {
                    let mut live = live.lock().unwrap();
                    let slot = (0..).find(|slot| live.active.values().all(|(_, bar)| bar.slot != *slot)).unwrap_or(0);
                    let bar = self.bar(index, slot);
                    live.active.insert(index, (0, bar.clone()));
                    Some(bar)
                }
                Event::Progress { done, total } => {
                    let share = done as f64 / total.max(1) as f64;
                    let work = (self.entries[index].weight as f64 * share) as u64;
                    let mut live = live.lock().unwrap();
                    let changed = live.active.get_mut(&index).map(|(before, bar)| {
                        bar.share = share as f32;
                        (work - std::mem::replace(before, work), bar.clone())
                    });
                    live.work += changed.as_ref().map_or(0, |(more, _)| *more);
                    changed.map(|(_, bar)| bar)
                }
                Event::Finished(result) => {
                    if result.as_ref().is_err_and(|e| e.code() == "disk_full") {
                        disk_full.store(true, Relaxed);
                    }
                    self.finished(&live, index, result)
                }
            };
            report(job, &live, total, bar);
            // On a full disk, the others would only fail one after another.
            let stop = job.is_cancelled() || disk_full.load(Relaxed);
            if stop && !stopped.swap(true, Relaxed) {
                queue.cancel_all();
            }
            if stop { std::ops::ControlFlow::Break(()) } else { std::ops::ControlFlow::Continue(()) }
        });

        for folder in made.iter().rev() {
            // Only works on empty ones, which nothing was saved in.
            let _ = std::fs::remove_dir(folder);
        }
        let outcome = self.outcome();
        self.advise(&outcome, job);
        let left = self.len() + self.unusable.len() - outcome.done - outcome.failed.len();
        if job.is_cancelled() && left > 0 {
            Err(core::Error::Cancelled.to_string())
        } else if disk_full.load(Relaxed) {
            Err(format!("The disk is full. {} left over.", count(left + outcome.failed.len())))
        } else if !outcome.failed.is_empty() {
            let all = count(self.len() + self.unusable.len());
            Err(format!("{} of {all} couldn't be {}", outcome.failed.len(), self.op.done().to_lowercase()))
        } else {
            Ok(())
        }
    }

    fn outcome(&self) -> std::sync::MutexGuard<'_, Outcome> {
        self.outcome.lock().unwrap()
    }

    /// What to know about results that aren't as good as they look, or could be better.
    fn advise(&self, outcome: &Outcome, job: &Reporter) {
        let mut notes = vec![];
        if !outcome.salvaged.is_empty() {
            notes.push(format!("{} had damage, and the result is wrong there.", count(outcome.salvaged.len())));
        }
        if outcome.unverified > 0 {
            let files = count(outcome.unverified);
            notes.push(format!(
                "{files} of the old format can't be checked reliably. Make sure that the results are right."
            ));
        }
        if outcome.damaged && self.op == Op::Decrypt && !self.how.force {
            notes.push("To save what's left of damaged files, use decrypt with --force in the terminal.".into());
        }
        if !notes.is_empty() {
            job.note(notes.join("\n"));
        }
    }

    fn bar(&self, index: usize, slot: usize) -> FileBar {
        let name = paths::file_name(&self.entries[index].input);
        FileBar { index, slot, name, share: 0.0, state: FileState::Working }
    }

    /// Count the file, and return its last bar if it ever had one or needs one.
    fn finished(&self, live: &Mutex<Live>, index: usize, result: core::Result<core::Outcome>) -> Option<FileBar> {
        let entry = &self.entries[index];
        let mut live = live.lock().unwrap();
        let started = live.active.remove(&index);
        if matches!(result, Err(core::Error::Cancelled)) {
            // The total stays where it stopped.
            return started.map(|(_, bar)| FileBar { state: FileState::Cancelled, ..bar });
        }
        let (before, mut bar) = started.unwrap_or_else(|| (0, self.bar(index, 0)));
        match result {
            Ok(result) => {
                let mut outcome = self.outcome();
                outcome.done += 1;
                if result.damaged_blocks > 0 {
                    outcome.salvaged.push((entry.input.clone(), result.damaged_blocks));
                } else if self.op == Op::Decrypt && !result.verified {
                    outcome.unverified += 1;
                }
                drop(outcome);
                live.files.done += 1;
                (bar.share, bar.state) = (1.0, FileState::Done);
            }
            Err(e) => {
                let mut outcome = self.outcome();
                outcome.damaged |= matches!(e, core::Error::Damaged { .. });
                outcome.failed.push((entry.input.clone(), e.to_string()));
                drop(outcome);
                live.files.failed += 1;
                bar.state = FileState::Failed;
            }
        }
        live.work += entry.weight - before;
        Some(bar)
    }

    /// The folders that were missing, outermost first.
    fn make_folders(&self) -> Vec<PathBuf> {
        let mut made = vec![];
        if self.to.is_none() {
            return made;
        }
        for folder in self.entries.iter().filter_map(|e| e.output.parent()).collect::<std::collections::BTreeSet<_>>() {
            let missing: Vec<_> = folder.ancestors().take_while(|f| !f.exists()).map(Path::to_path_buf).collect();
            // If it fails, so does each file that goes there, with the reason.
            if std::fs::create_dir_all(folder).is_ok() {
                made.extend(missing.into_iter().rev());
            }
        }
        made
    }
}

fn report(job: &Reporter, live: &Mutex<Live>, total: u64, changed: Option<FileBar>) {
    let live = live.lock().unwrap();
    let active = live.active.values().map(|(_, bar)| bar.clone()).collect();
    job.show(live.work, total, Files { active, ..live.files.clone() }, changed);
}

fn were(files: usize) -> String {
    format!("{} {}", count(files), if files == 1 { "was" } else { "were" })
}

struct Live {
    files: Files,
    /// Work done on, and the bars of, the files being worked on.
    active: BTreeMap<usize, (u64, FileBar)>,
    work: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns() {
        for (name, pattern) in
            [("a.JPG", "*.jpg"), ("abc", "a?c"), ("aXbXc", "a*b*c"), ("x", "*"), ("a.b.emx", "*.emx"), ("aab", "*ab")]
        {
            assert!(fits(name, pattern), "{name} {pattern}");
        }
        for (name, pattern) in [("a.jpeg", "*.jpg"), ("abbc", "a?c"), ("", "?"), ("ab", "a"), ("a", "ab*")] {
            assert!(!fits(name, pattern), "{name} {pattern}");
        }
    }
}
