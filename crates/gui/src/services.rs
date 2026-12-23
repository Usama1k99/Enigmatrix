//! Checking what the user asked for and turning it into work, shared by the
//! side panel and the terminal.

use std::path::{Path, PathBuf};

use enigmatrix_core::{self as core, KeyKind, MIN_KEY_LEN};
use zeroize::Zeroizing;

use crate::paths;
use crate::settings::Settings;

/// Which input a problem belongs to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Field {
    File,
    Key,
    Rsa,
    General,
}

/// A problem the user can fix.
#[derive(Debug)]
pub struct Problem {
    pub message: String,
    pub field: Field,
}

impl Problem {
    pub fn new(field: Field, message: impl Into<String>) -> Self {
        Problem { message: message.into(), field }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Op {
    Encrypt,
    Decrypt,
}

impl Op {
    pub fn verb(self) -> &'static str {
        if self == Op::Encrypt { "Encrypt" } else { "Decrypt" }
    }
    pub fn doing(self) -> &'static str {
        if self == Op::Encrypt { "Encrypting" } else { "Decrypting" }
    }
    pub fn done(self) -> &'static str {
        if self == Op::Encrypt { "Encrypted" } else { "Decrypted" }
    }
    fn wants(self) -> KeyKind {
        if self == Op::Encrypt { KeyKind::Public } else { KeyKind::Private }
    }
}

pub struct Plan {
    pub op: Op,
    pub input: PathBuf,
    pub output: PathBuf,
    /// None when decrypting with a private RSA key.
    pub key: Option<Zeroizing<String>>,
    pub rsa: Option<PathBuf>,
    pub cores: usize,
    pub size: u64,
    /// None until there's a benchmark for this core count.
    pub seconds: Option<f64>,
}

impl Plan {
    pub fn new(
        settings: &Settings,
        op: Op,
        input: Option<&Path>,
        output: Option<&Path>,
        key: &str,
        rsa: Option<&str>,
    ) -> Result<Self, Problem> {
        let input = input.ok_or_else(|| Problem::new(Field::File, "Choose a file first"))?;
        if !input.is_file() {
            return Err(Problem::new(Field::File, format!("No such file: \"{}\"", input.display())));
        }
        let output = output.ok_or_else(|| Problem::new(Field::File, "Choose where to save the result"))?;
        let folder = output.parent().unwrap_or(Path::new(""));
        if !folder.is_dir() {
            return Err(Problem::new(Field::File, format!("No such folder: \"{}\"", folder.display())));
        }
        if paths::same_file(input, output) {
            return Err(Problem::new(Field::File, "Input and output can't be the same file"));
        }
        let needs_private_key = op == Op::Decrypt
            && core::Info::read(input)
                .map_err(|e| match e {
                    core::Error::NotEncrypted => Problem::new(
                        Field::File,
                        "This file wasn't encrypted with Enigmatrix, or it's damaged. Choose another file.",
                    ),
                    e => Problem::new(Field::File, e.to_string()),
                })?
                .needs_private_key();
        let (key, rsa) = if needs_private_key {
            let rsa = rsa.ok_or_else(|| {
                Problem::new(Field::Rsa, "This file was encrypted with an RSA key. Choose its private key.")
            })?;
            (None, Some(rsa_path(settings, rsa, op)?))
        } else {
            check_key(key)?;
            let rsa = rsa.filter(|_| op == Op::Encrypt).map(|rsa| rsa_path(settings, rsa, op)).transpose()?;
            (Some(Zeroizing::new(key.to_owned())), rsa)
        };
        let size = input.metadata().map_err(|e| Problem::new(Field::File, e.to_string()))?.len();
        let cores = settings.cores();
        let seconds = settings.benchmark(cores).map(|bm| size as f64 / (100 << 20) as f64 * bm * 1.25);
        Ok(Plan { op, input: input.into(), output: output.into(), key, rsa, cores, size, seconds })
    }

    pub fn rows(&self) -> Vec<(&'static str, String)> {
        let mut rows = vec![("Input", self.input.display().to_string()), ("Size", readable_size(self.size))];
        if self.op == Op::Encrypt {
            let after = readable_size(core::encrypted_size(self.size));
            rows.push(("Size after", format!("about {after}")));
        }
        rows.push(("Output", self.output.display().to_string()));
        if let Some(rsa) = &self.rsa {
            rows.push(("RSA key", paths::file_name(rsa)));
        }
        rows.push(("Cores", self.cores.to_string()));
        if let Some(seconds) = self.seconds {
            rows.push(("Time", readable_time(seconds)));
        }
        rows
    }

    pub fn run(&self, progress: core::Progress<'_>) -> Result<(), String> {
        let options = core::Options { threads: self.cores, progress: Some(progress) };
        let pem = self.rsa.as_ref().map(std::fs::read_to_string).transpose().map_err(|e| e.to_string())?;
        let pem = pem.map(Zeroizing::new);
        let result = match self.op {
            Op::Encrypt => {
                let rsa = pem.map(|pem| core::PublicKey::from_pem(&pem)).transpose().map_err(|e| e.to_string())?;
                let key = self.key.as_ref().map_or("", |k| k.as_str());
                core::encrypt_file(&self.input, &self.output, key.as_bytes(), rsa.as_ref(), options)
            }
            Op::Decrypt => match (&self.key, pem) {
                (Some(key), _) => {
                    core::decrypt_file(&self.input, &self.output, core::Secret::Key(key.as_bytes()), options)
                }
                (None, pem) => {
                    let rsa = core::PrivateKey::from_pem(&pem.unwrap_or_default()).map_err(|e| e.to_string())?;
                    core::decrypt_file(&self.input, &self.output, core::Secret::PrivateKey(&rsa), options)
                }
            },
        };
        result.map_err(|e| e.to_string())
    }
}

pub fn check_key(key: &str) -> Result<(), Problem> {
    let problem = match key {
        "" => format!("Enter a key (at least {MIN_KEY_LEN} characters)"),
        "<key>" => "Replace <key> with your key".into(),
        key if key.chars().count() < MIN_KEY_LEN => format!("Use at least {MIN_KEY_LEN} characters"),
        _ => return Ok(()),
    };
    Err(Problem::new(Field::Key, problem))
}

// -- RSA keys ---------------------------------------------------------------

#[derive(Clone, PartialEq, Debug)]
pub struct RsaKey {
    /// Its name in the RSA folder, or the whole path of a key from elsewhere.
    pub file: String,
    pub kind: Option<KeyKind>,
}

impl RsaKey {
    pub fn tag(&self) -> &'static str {
        match self.kind {
            Some(KeyKind::Public) => "pub",
            Some(KeyKind::Private) => "prv",
            None => "?",
        }
    }
    pub fn kind_name(&self) -> &'static str {
        kind_name(self.kind).unwrap_or("unknown")
    }
}

fn kind_name(kind: Option<KeyKind>) -> Option<&'static str> {
    kind.map(|k| if k == KeyKind::Public { "public" } else { "private" })
}

pub fn detect(path: &Path) -> Option<KeyKind> {
    std::fs::read_to_string(path).ok().and_then(|pem| core::key_kind(&Zeroizing::new(pem)))
}

/// The `.pem` files in a folder, by name.
pub fn rsa_keys(folder: Option<&Path>) -> Vec<RsaKey> {
    let entries = folder.and_then(|f| f.read_dir().ok()).into_iter().flatten().flatten();
    let mut keys: Vec<RsaKey> = entries
        .filter(|e| e.path().extension().is_some_and(|x| x == "pem"))
        .map(|e| RsaKey { file: e.file_name().to_string_lossy().into_owned(), kind: detect(&e.path()) })
        .collect();
    keys.sort_by_key(|k| k.file.to_lowercase());
    keys
}

/// Match a key by file name, with or without `.pem`.
pub fn find_key<'a>(keys: &'a [RsaKey], name: &str) -> Option<&'a RsaKey> {
    let matches = |a: &str, b: &str| a == b || a.strip_suffix(".pem") == Some(b);
    let lower = name.to_lowercase();
    keys.iter()
        .find(|k| matches(&k.file, name))
        .or_else(|| keys.iter().find(|k| matches(&k.file.to_lowercase(), &lower)))
}

pub fn rsa_path(settings: &Settings, name: &str, op: Op) -> Result<PathBuf, Problem> {
    let path = if Path::new(name).is_absolute() {
        PathBuf::from(name)
    } else {
        let folder = settings
            .rsa_folder()
            .filter(|f| f.is_dir())
            .ok_or_else(|| Problem::new(Field::Rsa, "Your RSA folder doesn't exist anymore. Choose it again."))?;
        let keys = rsa_keys(Some(folder));
        paths::absolute(&folder.join(find_key(&keys, name).map_or(name, |k| &k.file)))
    };
    if !path.is_file() {
        return Err(Problem::new(Field::Rsa, format!("No such RSA key: \"{name}\"")));
    }
    let kind = detect(&path);
    if kind != Some(op.wants()) {
        return Err(Problem::new(
            Field::Rsa,
            format!(
                "{} needs a {} key. \"{}\" is {}.",
                op.doing(),
                kind_name(Some(op.wants())).unwrap(),
                paths::file_name(&path),
                kind_name(kind).unwrap_or("not a key")
            ),
        ));
    }
    Ok(path)
}

pub fn check_pair_name(name: &str) -> Result<(), Problem> {
    if name.is_empty() {
        return Err(Problem::new(Field::Rsa, "Give the new key pair a name"));
    }
    if name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) {
        return Err(Problem::new(Field::Rsa, "Key names can't contain \\ / : * ? \" < > |"));
    }
    Ok(())
}

// -- names and numbers ------------------------------------------------------

/// Where the result goes unless the user chooses: next to the input, never over a file.
pub fn suggest_output(input: &Path, op: Op) -> PathBuf {
    paths::free(output_name(input, op))
}

/// The same, whether or not that name is free.
pub fn output_name(input: &Path, op: Op) -> PathBuf {
    let encrypted_ext =
        |p: &Path| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("enx") || e.eq_ignore_ascii_case("emx"));
    match op {
        Op::Encrypt => {
            let mut name = input.as_os_str().to_owned();
            name.push(".enx");
            name.into()
        }
        Op::Decrypt if encrypted_ext(input) => input.with_extension(""),
        Op::Decrypt => {
            let stem = input.file_stem().unwrap_or_default().to_string_lossy();
            let ext = input.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
            input.with_file_name(format!("{stem} (decrypted){ext}"))
        }
    }
}

pub fn readable_size(bytes: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB", "PB", "EB"];
    let (mut size, mut unit) = (bytes as f64, 0);
    while size >= 1024.0 && unit < units.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    format!("{size:.2} {}", units[unit])
}

pub fn readable_time(seconds: f64) -> String {
    match seconds {
        s if s < 1.0 => "under a second".into(),
        s if s < 10.0 => format!("about {s:.1} s"),
        s if s < 60.0 => format!("about {s:.0} s"),
        s => format!("about {} min {} s", s.round() as u64 / 60, s.round() as u64 % 60),
    }
}
