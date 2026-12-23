//! Command-line front end, for scripts and for programs that run the engine as a
//! subprocess. `--mode encrypt|decrypt` is the interface of the old
//! `u92_decrypt.py` bridge: same options, same JSON, same exit codes.

use std::ffi::OsString;
use std::fs;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf, absolute};
use std::process::ExitCode;
use std::sync::Mutex;
use std::time::Instant;

use enigmatrix_core::*;
use serde_json::json;

const HELP: &str = "\
Encrypt and decrypt files with Enigmatrix.

Usage:
  enigmatrix-cli encrypt -i <file> -o <file> [-k <key>] [--rsa <public.pem>]
  enigmatrix-cli decrypt -i <file> -o <file> [-k <key> | --rsa <private.pem>]
  enigmatrix-cli info    -i <file>
  enigmatrix-cli keygen  -o <folder> --name <name>

Options:
  -k, --key <key>          The key. Other programs can see it here, so prefer the
                           ENIGMATRIX_KEY environment variable
      --rsa <file>         RSA key (.pem) that wraps or unwraps the key
      --cores <n>          Threads to use (default: all)
      --progress-file <f>  Keep the percentage done in this file while running
      --json               Print the result as one line of JSON
      --mode <mode>        \"--mode encrypt\" is \"encrypt --json\", and so on
";

#[derive(Default)]
struct Args {
    command: String,
    input: Option<PathBuf>,
    output: Option<PathBuf>,
    key: Option<String>,
    rsa: Option<PathBuf>,
    name: Option<String>,
    cores: usize,
    progress_file: Option<PathBuf>,
    json: bool,
}

type Failure = Box<dyn std::error::Error>;
type Result<T, E = Failure> = std::result::Result<T, E>;

fn parse() -> Result<Args> {
    use lexopt::prelude::*;
    let mut args = Args::default();
    let mut parser = lexopt::Parser::from_env();
    let path = |v: OsString| -> Option<PathBuf> { (!v.is_empty()).then(|| v.into()) };
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print!("{HELP}");
                std::process::exit(0);
            }
            Short('V') | Long("version") => {
                println!("enigmatrix {VERSION}");
                std::process::exit(0);
            }
            Long("mode") => {
                args.command = parser.value()?.string()?;
                args.json = true;
            }
            Short('i') | Long("input") => args.input = path(parser.value()?),
            Short('o') | Long("output") => args.output = path(parser.value()?),
            // An empty key means "none", as programs building a command line pass it.
            Short('k') | Long("key") => args.key = Some(parser.value()?.string()?).filter(|k| !k.is_empty()),
            Long("rsa") => args.rsa = path(parser.value()?),
            Long("name") => args.name = Some(parser.value()?.string()?),
            Long("cores") => args.cores = parser.value()?.parse()?,
            Long("progress-file") => args.progress_file = path(parser.value()?),
            Long("json") => args.json = true,
            Value(v) if args.command.is_empty() => args.command = v.string()?,
            _ => return Err(arg.unexpected().into()),
        }
    }
    if args.key.is_none() {
        args.key = std::env::var("ENIGMATRIX_KEY").ok().filter(|k| !k.is_empty());
    }
    Ok(args)
}

fn need<'a, T>(value: &'a Option<T>, option: &str) -> Result<&'a T> {
    value.as_ref().ok_or_else(|| format!("Missing {option}").into())
}

/// The key as bytes, if it's long enough.
fn password(args: &Args) -> Result<&[u8]> {
    let key = args.key.as_deref().unwrap_or("");
    if key.chars().count() < MIN_KEY_LEN {
        return Err(format!("Password too short (minimum {MIN_KEY_LEN} characters)").into());
    }
    Ok(key.as_bytes())
}

fn read_pem(path: &Path) -> Result<String> {
    fs::read_to_string(path).map_err(|e| format!("Couldn't read RSA key file {}: {e}", path.display()).into())
}

/// Publishes the percentage by replacing the file, so readers never see half of it.
struct ProgressFile {
    path: PathBuf,
    shown: Mutex<u64>,
}

impl ProgressFile {
    fn new(path: PathBuf) -> Self {
        let this = ProgressFile { path, shown: Mutex::new(0) };
        this.write(0);
        this
    }
    fn temp(&self) -> PathBuf {
        let mut name = self.path.clone().into_os_string();
        name.push(".tmp");
        name.into()
    }
    fn write(&self, percent: u64) {
        // Progress is a courtesy; failing to report it mustn't fail the job.
        let temp = self.temp();
        if fs::write(&temp, format!("{percent}\n")).is_ok() {
            let _ = fs::rename(temp, &self.path);
        }
    }
    fn update(&self, percent: u64) {
        let mut shown = self.shown.lock().unwrap();
        if percent > *shown {
            *shown = percent;
            self.write(percent);
        }
    }
}

impl Drop for ProgressFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.temp());
        let _ = fs::remove_file(&self.path);
    }
}

fn crypt(args: &Args, encrypt: bool) -> Result<PathBuf> {
    let (input, output) = (absolute(need(&args.input, "--input")?)?, absolute(need(&args.output, "--output")?)?);
    if !input.is_file() {
        return Err(format!("Input file not found: {}", input.display()).into());
    }
    let progress_file = args.progress_file.clone().map(ProgressFile::new);
    let report = |done: u64, total: u64| {
        if let Some(file) = &progress_file {
            file.update(done * 100 / total);
        }
        ControlFlow::Continue(())
    };
    let options = Options { threads: args.cores, progress: Some(&report) };

    if encrypt {
        let key = password(args)?;
        let rsa = args.rsa.as_deref().map(|p| Ok::<_, Failure>(PublicKey::from_pem(&read_pem(p)?)?)).transpose()?;
        encrypt_file(&input, &output, key, rsa.as_ref(), options)?;
    } else if Info::read(&input)?.needs_private_key() {
        let pem = args.rsa.as_deref().ok_or(Error::NeedsPrivateKey)?;
        let rsa = PrivateKey::from_pem(&read_pem(pem)?)?;
        decrypt_file(&input, &output, Secret::PrivateKey(&rsa), options)?;
    } else {
        decrypt_file(&input, &output, Secret::Key(password(args)?), options)?;
    }
    Ok(output)
}

fn run(args: &Args) -> Result<()> {
    match args.command.as_str() {
        mode @ ("encrypt" | "decrypt") => {
            let start = Instant::now();
            let output = crypt(args, mode == "encrypt")?;
            if args.json {
                println!("{}", json!({"status": "ok", "output": output.to_string_lossy()}));
            } else {
                println!("{} in {:.2} s", output.display(), start.elapsed().as_secs_f64());
            }
        }
        "info" => {
            let info = Info::read(need(&args.input, "--input")?)?;
            let rsa = info.needs_private_key();
            if args.json {
                println!("{}", json!({"status": "ok", "size": info.plain_size, "blocks": info.blocks, "rsa": rsa}));
            } else {
                println!("Encrypted with Enigmatrix{}", if rsa { ", key protected by RSA" } else { "" });
                println!("Decrypted size: {} bytes", info.plain_size);
            }
        }
        "keygen" => {
            let (folder, name) = (need(&args.output, "--output")?, need(&args.name, "--name")?);
            let pair = KeyPair::generate(RSA_KEY_BITS)?;
            let [private, public] = pair.save(folder, name)?;
            if args.json {
                let (private, public) = (private.to_string_lossy(), public.to_string_lossy());
                println!("{}", json!({"status": "ok", "private": private, "public": public}));
            } else {
                println!("{}\n{}", private.display(), public.display());
            }
        }
        "" => return Err(format!("Nothing to do\n\n{HELP}").into()),
        other => return Err(format!("Unknown command \"{other}\"\n\n{HELP}").into()),
    }
    Ok(())
}

fn main() -> ExitCode {
    // Parse errors come before we know whether JSON was asked for.
    let json = std::env::args_os().any(|a| a == "--json" || a.to_string_lossy().starts_with("--mode"));
    match parse().and_then(|args| run(&args)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            if json {
                println!("{}", json!({"status": "error", "message": e.to_string()}));
            } else {
                eprintln!("Error: {e}");
            }
            ExitCode::FAILURE
        }
    }
}
