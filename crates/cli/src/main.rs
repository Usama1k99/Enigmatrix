//! Command-line front end, for scripts and for programs that run the engine as a
//! subprocess. `--mode encrypt|decrypt` is the interface of the old
//! `u92_decrypt.py` bridge: same options, same JSON, same exit codes.

mod batch;
mod stop;

use std::ffi::OsString;
use std::fs;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf, absolute};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use enigmatrix_core::*;
use serde_json::{Value, json};

const HELP: &str = "\
Encrypt and decrypt files with Enigmatrix.

Usage:
  enigmatrix-cli encrypt -i <file> -o <file> [-k <key> | --rsa <public.pem>]
  enigmatrix-cli decrypt -i <file> -o <file> [-k <key> | --rsa <private.pem>]
  enigmatrix-cli batch   [-k <key>] [--rsa <key.pem>]
  enigmatrix-cli info    -i <file>
  enigmatrix-cli keygen  -o <folder> --name <name>

Options:
  -k, --key <key>          The key. Other programs can see it here, so prefer the
                           ENIGMATRIX_KEY environment variable
      --rsa <file>         Encrypt for the holder of the private key to this public RSA
                           key (.pem), instead of with a key; or decrypt with the
                           private one
      --cores <n>          Most threads to use (default: all). Fewer run when the
                           disk is what limits the speed
      --max-memory <size>  Roughly the most memory to use, like 200M or 1G
      --progress-file <f>  Keep the percentage done in this file while running
      --json               Print the result as one line of JSON
      --format <1|2>       File format to encrypt into (default: 2). Versions before
                           this one only open 1, which can't tell a wrong key or damage
                           for sure
      --force              Decrypt what can be saved of a damaged file
      --mode <mode>        \"--mode encrypt\" is \"encrypt --json\", and so on
      --commands <file>    Obey commands added to this file while running; - reads
                           standard input

Batch: many files at once, controlled by JSON commands, one per line:
      --commands <file>    Where to read them (default: standard input)
      --events <file>      Where to report, as JSON lines (default: standard output)
      --files <n>          Most files at a time (default: 4)

  {\"command\": \"add\", \"id\": \"1\", \"mode\": \"encrypt\", \"input\": \"a\", \"output\": \"b\"}
                                       also \"key\", \"rsa\", \"format\" and
                                       \"force\", if not given above
  {\"command\": \"cancel\", \"id\": \"1\"}   stop one file
  {\"command\": \"threads\", \"value\": 4}  change --cores; works without batch too
  {\"command\": \"files\", \"value\": 2}    change --files
  {\"command\": \"stop\"}                 cancel everything; works without batch too
  {\"command\": \"close\"}                no more commands: finish the files and exit
                                       (as does the end of standard input)

Exit codes: 0 done, 3 wrong password, 4 damaged file, 5 wrong RSA key, 130 stopped,
1 anything else. A batch only uses 0, 1 and 130.
";

#[derive(Default)]
struct Args {
    command: String,
    input: Option<PathBuf>,
    output: Option<PathBuf>,
    key: Option<String>,
    rsa: Option<PathBuf>,
    name: Option<String>,
    format: Format,
    force: bool,
    limits: Limits,
    commands: Option<PathBuf>,
    events: Option<PathBuf>,
    progress_file: Option<PathBuf>,
    json: bool,
}

/// Why something failed: a code for programs and a message for people.
struct Problem {
    code: &'static str,
    message: String,
    /// Where a file is damaged, counted from 1, if that is known.
    block: Option<u64>,
}

impl Problem {
    fn new(code: &'static str, message: String) -> Self {
        Problem { code, message, block: None }
    }

    fn json(&self) -> Value {
        let mut json = json!({"status": "error", "code": self.code, "message": self.message});
        if let Some(block) = self.block {
            json["block"] = block.into();
        }
        json
    }

    fn exit_code(&self) -> ExitCode {
        match self.code {
            "wrong_password" => 3.into(),
            "damaged" => 4.into(),
            "wrong_rsa_key" => 5.into(),
            "cancelled" => stop::EXIT_CODE.into(),
            _ => ExitCode::FAILURE,
        }
    }
}

type Result<T, E = Problem> = std::result::Result<T, E>;

impl From<Error> for Problem {
    fn from(e: Error) -> Self {
        let block = if let Error::Damaged { block } = e { block } else { None };
        Problem { code: e.code(), message: e.to_string(), block }
    }
}

impl From<lexopt::Error> for Problem {
    fn from(e: lexopt::Error) -> Self {
        usage(e.to_string())
    }
}

fn usage(message: String) -> Problem {
    Problem::new("bad_arguments", message)
}

/// Bytes from "200M", "1G", or a plain number of megabytes.
fn size(text: &str) -> Result<usize> {
    let digits = text.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let shift = match text[digits.len()..].to_ascii_uppercase().as_str() {
        "" | "M" | "MB" | "MIB" => 20,
        "G" | "GB" | "GIB" => 30,
        _ => return Err(usage(format!("Not a size: {text}"))),
    };
    let number: Option<usize> = digits.parse().ok().filter(|n| *n > 0);
    number.and_then(|n| n.checked_mul(1 << shift)).ok_or_else(|| usage(format!("Not a size: {text}")))
}

fn format(number: u64) -> Result<Format> {
    Format::from_number(number).ok_or_else(|| usage(format!("There is no format {number}")))
}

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
            Long("cores") => args.limits.threads = parser.value()?.parse()?,
            Long("files") => args.limits.files = parser.value()?.parse()?,
            Long("max-memory") => args.limits.memory = size(&parser.value()?.string()?)?,
            Long("commands") => args.commands = path(parser.value()?),
            Long("events") => args.events = path(parser.value()?),
            Long("progress-file") => args.progress_file = path(parser.value()?),
            Long("json") => args.json = true,
            Long("format") => args.format = format(parser.value()?.parse()?)?,
            Long("force") => args.force = true,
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
    value.as_ref().ok_or_else(|| usage(format!("Missing {option}")))
}

/// One file to encrypt or decrypt, as asked for.
struct Request {
    encrypt: bool,
    input: Option<PathBuf>,
    output: Option<PathBuf>,
    key: Option<String>,
    rsa: Option<PathBuf>,
    format: Format,
    force: bool,
}

impl Request {
    /// The work, and the full path of the output.
    fn task(&self) -> Result<(Task, PathBuf)> {
        let full = |path, option| Ok::<_, Problem>(absolute(need(path, option)?).map_err(Error::Io)?);
        let (input, output) = (full(&self.input, "--input")?, full(&self.output, "--output")?);
        if !input.is_file() {
            let message = format!("Input file not found: {}", input.display());
            return Err(Problem::new("input_not_found", message));
        }
        let task = if self.encrypt {
            // With RSA, format 2 uses a random key.
            let key = if self.rsa.is_some() && self.format == Format::V2 { &[] } else { self.password()? };
            let rsa = self.rsa.as_deref().map(|p| Ok::<_, Problem>(PublicKey::from_pem(&read_pem(p)?)?)).transpose()?;
            Task::encrypt(&input, &output, key, rsa.as_ref()).format(self.format)
        } else if self.needs_private_key(&input)? {
            let pem = self.rsa.as_deref().ok_or(Error::NeedsPrivateKey)?;
            let rsa = PrivateKey::from_pem(&read_pem(pem)?)?;
            Task::decrypt(&input, &output, Secret::PrivateKey(&rsa))
        } else {
            Task::decrypt(&input, &output, Secret::Key(self.password()?))
        };
        Ok((if self.force { task.force() } else { task }, output))
    }

    fn needs_private_key(&self, input: &Path) -> Result<bool> {
        if self.force {
            // The size may be wrong, and it's all the same.
            let header = Header::read(&mut fs::File::open(input).map_err(Error::Io)?)?;
            return Ok(header.wrapped_key.is_some());
        }
        Ok(Info::read(input)?.needs_private_key())
    }

    /// The key as bytes, if it's long enough.
    fn password(&self) -> Result<&[u8]> {
        let key = self.key.as_deref().unwrap_or("");
        if key.chars().count() < MIN_KEY_LEN {
            let message = format!("Password too short (minimum {MIN_KEY_LEN} characters)");
            return Err(Problem::new("password_too_short", message));
        }
        Ok(key.as_bytes())
    }
}

fn read_pem(path: &Path) -> Result<String> {
    fs::read_to_string(path).map_err(|e| {
        let message = format!("Couldn't read RSA key file {}: {e}", path.display());
        Problem::new("bad_rsa_key", message)
    })
}

/// What a decrypted file's result says about it, for programs.
fn verdict(json: &mut Value, outcome: Outcome) {
    json["verified"] = outcome.verified.into();
    if outcome.damaged_blocks > 0 {
        json["damaged_blocks"] = outcome.damaged_blocks.into();
    }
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

fn crypt(args: &Args, encrypt: bool) -> Result<(PathBuf, Outcome)> {
    let Args { input, output, key, rsa, format, force, .. } = args;
    let request = Request {
        encrypt,
        input: input.clone(),
        output: output.clone(),
        key: key.clone(),
        rsa: rsa.clone(),
        format: *format,
        force: *force,
    };
    let (task, output) = request.task()?;
    let queue = Arc::new(Queue::new(args.limits));
    queue.add(task)?;
    queue.close();
    stop::listen(&queue);
    if let Some(commands) = &args.commands {
        batch::control_one(queue.clone(), commands.clone());
    }
    let progress_file = args.progress_file.clone().map(ProgressFile::new);
    let result = Mutex::new(Err(Error::Cancelled));
    queue.run(&|_, event| {
        match event {
            Event::Started { .. } => {}
            Event::Progress { done, total } => {
                if let Some(file) = &progress_file {
                    file.update(done * 100 / total);
                }
            }
            Event::Finished(outcome) => *result.lock().unwrap() = outcome,
        }
        ControlFlow::Continue(())
    });
    Ok((output, result.into_inner().unwrap()?))
}

fn run(args: Args) -> Result<ExitCode> {
    match args.command.as_str() {
        mode @ ("encrypt" | "decrypt") => {
            let start = Instant::now();
            let (output, outcome) = crypt(&args, mode == "encrypt")?;
            if args.json {
                let mut json = json!({"status": "ok", "output": output.to_string_lossy()});
                if mode == "decrypt" {
                    verdict(&mut json, outcome);
                }
                println!("{json}");
            } else {
                println!("{} in {:.2} s", output.display(), start.elapsed().as_secs_f64());
                match outcome.damaged_blocks {
                    0 if outcome.verified || mode == "encrypt" => {}
                    0 => eprintln!("Note: this file has no reliable check, so make sure that the result is right"),
                    n => eprintln!("Warning: {n} damaged or missing blocks are wrong in the result"),
                }
            }
        }
        "batch" => {
            let queue = Arc::new(Queue::new(args.limits));
            stop::listen(&queue);
            let commands = args.commands.clone().unwrap_or_else(|| "-".into());
            let batch = Arc::new(batch::Batch::new(queue, args)?);
            let all_good = batch.run(commands);
            return Ok(match all_good {
                _ if stop::requested() => stop::EXIT_CODE.into(),
                true => ExitCode::SUCCESS,
                false => ExitCode::FAILURE,
            });
        }
        "info" => {
            let info = Info::read(need(&args.input, "--input")?)?;
            let (rsa, format) = (info.needs_private_key(), info.format().number());
            if args.json {
                let (size, blocks, block_size) = (info.plain_size, info.blocks, info.block_size());
                let format = json!({"format": format, "block_size": block_size});
                let mut json = json!({"status": "ok", "size": size, "blocks": blocks, "rsa": rsa});
                json.as_object_mut().unwrap().extend(format.as_object().unwrap().clone());
                println!("{json}");
            } else {
                let rsa = if rsa { ", key protected by RSA" } else { "" };
                println!("Encrypted with Enigmatrix, format {format}{rsa}");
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
        "" => return Err(usage(format!("Nothing to do\n\n{HELP}"))),
        other => return Err(usage(format!("Unknown command \"{other}\"\n\n{HELP}"))),
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    // Parse errors come before we know whether JSON was asked for.
    let json = std::env::args_os().any(|a| a == "--json" || a.to_string_lossy().starts_with("--mode"));
    match parse().and_then(run) {
        Ok(code) => code,
        Err(problem) => {
            if json {
                println!("{}", problem.json());
            } else {
                eprintln!("Error: {}", problem.message);
            }
            problem.exit_code()
        }
    }
}
