//! `config.json`: the same file and shape as before, unknown keys kept.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::terminal::history::LIMIT;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WindowMode {
    Fullscreen,
    Maximize,
    Normal,
    Small,
}

impl WindowMode {
    pub const ALL: [WindowMode; 4] =
        [WindowMode::Fullscreen, WindowMode::Maximize, WindowMode::Normal, WindowMode::Small];

    pub fn name(self) -> &'static str {
        match self {
            WindowMode::Fullscreen => "fullscreen",
            WindowMode::Maximize => "maximize",
            WindowMode::Normal => "normal",
            WindowMode::Small => "small",
        }
    }
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.name() == name)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UiMode {
    Gui,
    Terminal,
}

impl UiMode {
    pub fn name(self) -> &'static str {
        match self {
            UiMode::Gui => "gui",
            UiMode::Terminal => "terminal",
        }
    }
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "gui" | "ui" => Some(UiMode::Gui),
            "terminal" => Some(UiMode::Terminal),
            _ => None,
        }
    }
}

pub fn cpu_count() -> usize {
    std::thread::available_parallelism().map_or(2, |n| n.get())
}

pub fn default_cores() -> usize {
    (cpu_count() / 2).max(2)
}

// The Python version's timings live under "benchmarks" and would be far off now.
const BENCHMARKS: &str = "benchmark_times";

pub struct Settings {
    path: PathBuf,
    config: Map<String, Value>,
}

impl Settings {
    pub fn load(path: PathBuf) -> Self {
        let read = fs::read_to_string(&path).ok();
        let parsed = read.as_deref().and_then(|text| serde_json::from_str(text).ok());
        if read.is_some() && parsed.is_none() {
            // Don't lose a file we can't read; set it aside.
            let _ = fs::rename(&path, path.with_extension("json.bad"));
        }
        let mut settings = Settings { path, config: parsed.unwrap_or_default() };
        let before = settings.config.clone();
        settings.config.entry("rsa_directory").or_insert(Value::Null);
        for (key, value) in default_prefs() {
            settings.object("preferences").entry(key).or_insert(value);
        }
        settings.object(BENCHMARKS);
        if !settings.config.get("command_history").is_some_and(Value::is_array) {
            settings.config.insert("command_history".into(), json!([]));
        }
        if settings.config != before {
            settings.save();
        }
        settings
    }

    /// Beside the program when that folder is writable, as before; otherwise in
    /// the user's configuration folder.
    pub fn default_path() -> PathBuf {
        let beside = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join("config.json")));
        if let Some(path) = &beside
            && fs::OpenOptions::new().append(true).create(true).open(path).is_ok()
        {
            if fs::metadata(path).is_ok_and(|m| m.len() == 0) {
                let _ = fs::remove_file(path);
            }
            return path.clone();
        }
        let base = if cfg!(windows) {
            std::env::var_os("APPDATA").map(PathBuf::from)
        } else {
            std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .or_else(|| Some(std::env::home_dir()?.join(".config")))
        };
        base.unwrap_or_else(std::env::temp_dir).join("Enigmatrix").join("config.json")
    }

    fn object(&mut self, key: &str) -> &mut Map<String, Value> {
        let value = self.config.entry(key).or_insert_with(|| json!({}));
        if !value.is_object() {
            *value = json!({});
        }
        value.as_object_mut().unwrap()
    }

    fn save(&self) {
        if let Some(folder) = self.path.parent() {
            let _ = fs::create_dir_all(folder);
        }
        let temp = self.path.with_extension("json.tmp");
        let text = serde_json::to_string_pretty(&self.config).unwrap_or_default();
        if fs::write(&temp, text).is_ok() {
            let _ = fs::rename(&temp, &self.path);
        }
    }

    /// Everything but the command history, as shown by `info --config`.
    pub fn describe(&self) -> String {
        let mut config = self.config.clone();
        config.shift_remove("command_history");
        serde_json::to_string_pretty(&config).unwrap_or_default()
    }

    fn pref(&self, key: &str) -> Option<&Value> {
        self.config.get("preferences")?.get(key)
    }

    fn set_pref(&mut self, key: &str, value: Value) {
        self.object("preferences").insert(key.into(), value);
        self.save();
    }

    pub fn cores(&self) -> usize {
        self.pref("cores").and_then(Value::as_u64).filter(|n| *n > 0).map_or_else(default_cores, |n| n as usize)
    }
    pub fn set_cores(&mut self, cores: usize) {
        self.set_pref("cores", json!(cores));
    }

    pub fn ui_mode(&self) -> UiMode {
        self.pref("ui_mode").and_then(Value::as_str).and_then(UiMode::parse).unwrap_or(UiMode::Gui)
    }
    pub fn set_ui_mode(&mut self, mode: UiMode) {
        self.set_pref("ui_mode", json!(mode.name()));
    }

    pub fn window_mode(&self) -> WindowMode {
        self.pref("window_mode").and_then(Value::as_str).and_then(WindowMode::parse).unwrap_or(WindowMode::Normal)
    }
    pub fn set_window_mode(&mut self, mode: WindowMode) {
        self.set_pref("window_mode", json!(mode.name()));
    }

    pub fn motion(&self) -> bool {
        self.pref("motion").and_then(Value::as_bool).unwrap_or(true)
    }
    pub fn set_motion(&mut self, on: bool) {
        self.set_pref("motion", json!(on));
    }

    pub fn reset_prefs(&mut self) {
        self.object("preferences").extend(default_prefs());
        self.save();
    }

    /// Seconds a 100 MB encryption took with this many cores.
    pub fn benchmark(&self, cores: usize) -> Option<f64> {
        self.config.get(BENCHMARKS)?.get(cores.to_string())?.as_f64()
    }
    pub fn save_benchmark(&mut self, cores: usize, seconds: f64) {
        self.object(BENCHMARKS).insert(cores.to_string(), json!((seconds * 1e6).round() / 1e6));
        self.save();
    }

    pub fn rsa_folder(&self) -> Option<&Path> {
        self.config.get("rsa_directory")?.as_str().filter(|s| !s.is_empty()).map(Path::new)
    }
    pub fn set_rsa_folder(&mut self, path: &Path) {
        self.config.insert("rsa_directory".into(), json!(path.to_string_lossy()));
        self.save();
    }

    pub fn history(&self) -> Vec<String> {
        let entries = self.config.get("command_history").and_then(Value::as_array);
        let entries: Vec<String> =
            entries.into_iter().flatten().filter_map(|v| v.as_str().map(str::to_owned)).collect();
        entries[entries.len().saturating_sub(LIMIT)..].to_vec()
    }
    pub fn save_history(&mut self, entries: &[String]) {
        self.config.insert("command_history".into(), json!(entries));
        self.save();
    }
}

fn default_prefs() -> [(String, Value); 3] {
    [
        ("cores".into(), json!(default_cores())),
        ("window_mode".into(), json!("normal")),
        ("ui_mode".into(), json!("gui")),
    ]
}
