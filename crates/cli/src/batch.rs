//! Commands read, and events written, as one JSON object per line.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use enigmatrix_core::{Error, Event, Id, Queue};
use serde_json::{Value, json};

use crate::{Args, Problem, Request, Result, format, stop, verdict};

/// Files added by commands, and what to tell the caller about them.
pub struct Batch {
    queue: Arc<Queue>,
    /// Has the key and other settings for files that don't bring their own.
    args: Args,
    files: Mutex<HashMap<Id, Entry>>,
    events: Mutex<Box<dyn Write + Send>>,
    counts: Mutex<Counts>,
}

struct Entry {
    name: String,
    output: PathBuf,
    encrypt: bool,
    begun: Instant,
    percent: u64,
}

#[derive(Default)]
struct Counts {
    succeeded: u64,
    failed: u64,
    cancelled: u64,
}

impl Batch {
    pub fn new(queue: Arc<Queue>, args: Args) -> Result<Self> {
        let events: Box<dyn Write + Send> = match &args.events {
            Some(path) => Box::new(File::create(path).map_err(Error::Io)?),
            None => Box::new(io::stdout()),
        };
        let (files, events, counts) = (Mutex::default(), Mutex::new(events), Mutex::default());
        Ok(Batch { queue, args, files, events, counts })
    }

    /// Work until the commands end and every file is done. True if none failed.
    pub fn run(self: Arc<Self>, commands: PathBuf) -> bool {
        let reader = self.clone();
        std::thread::spawn(move || {
            follow(&commands, |line| {
                let command = reader.command(line);
                if let Err(e) = &command {
                    reader.emit(json!({"event": "error", "code": e.code, "message": e.message}));
                }
                command.unwrap_or(ControlFlow::Continue(()))
            });
            reader.queue.close();
        });
        self.queue.run(&|id, event| self.report(id, event));
        let Counts { succeeded, failed, cancelled } = *self.counts.lock().unwrap();
        self.emit(json!({"event": "end", "succeeded": succeeded, "failed": failed, "cancelled": cancelled}));
        failed == 0
    }

    fn emit(&self, event: Value) {
        let mut out = self.events.lock().unwrap();
        // Finishing the files matters more than a caller that stopped listening.
        let _ = out.write_all(format!("{event}\n").as_bytes()).and_then(|()| out.flush());
    }

    fn command(&self, line: &str) -> Result<ControlFlow<()>> {
        let command = Command::parse(line)?;
        match command.name() {
            "add" => self.add(&command)?,
            "cancel" => {
                let name = command.text("id")?.ok_or_else(|| bad("\"cancel\" needs \"id\""))?;
                let files = self.files.lock().unwrap();
                let id = files.iter().find(|(_, file)| file.name == name).map(|(id, _)| *id);
                drop(files);
                // It may have finished just now, which its event says.
                id.into_iter().for_each(|id| self.queue.cancel(id));
            }
            "files" => self.queue.set_files(command.value()?),
            "close" => return Ok(ControlFlow::Break(())),
            _ => return command.apply(&self.queue),
        }
        Ok(ControlFlow::Continue(()))
    }

    fn add(&self, command: &Command) -> Result<()> {
        let path = |name| Ok::<_, Problem>(command.text(name)?.map(PathBuf::from));
        let output = path("output")?;
        let shown = output.as_ref().map(|p| p.to_string_lossy().into_owned());
        let name = command.text("id")?.map(str::to_owned).or(shown).ok_or_else(|| bad("\"add\" needs \"output\""))?;
        // Held until the file is listed, as its first event may come at once.
        let mut files = self.files.lock().unwrap();
        if files.values().any(|file| file.name == name) {
            return Err(bad(format!("The id \"{name}\" belongs to an unfinished file")));
        }
        let added = (|| {
            let request = Request {
                encrypt: match command.text("mode")? {
                    Some("encrypt") => true,
                    Some("decrypt") => false,
                    _ => return Err(bad("\"mode\" must be \"encrypt\" or \"decrypt\"")),
                },
                input: path("input")?,
                output,
                key: command.text("key")?.map(str::to_owned).or_else(|| self.args.key.clone()),
                rsa: path("rsa")?.or_else(|| self.args.rsa.clone()),
                format: command.number("format")?.map_or(Ok(self.args.format), |n| format(n as u64))?,
                force: command.switch("force")?.unwrap_or(self.args.force),
            };
            let (task, output) = request.task()?;
            Ok((self.queue.add(task)?, output, request.encrypt))
        })();
        match added {
            Ok((id, output, encrypt)) => {
                files.insert(id, Entry { name, output, encrypt, begun: Instant::now(), percent: 0 });
            }
            Err(e) => {
                drop(files);
                self.counts.lock().unwrap().failed += 1;
                self.emit(failure(&name, &e));
            }
        }
        Ok(())
    }

    fn report(&self, id: Id, event: Event) -> ControlFlow<()> {
        let mut files = self.files.lock().unwrap();
        match event {
            Event::Started { .. } => {
                let file = files.get_mut(&id).unwrap();
                file.begun = Instant::now();
                let event = json!({"event": "started", "id": file.name});
                drop(files);
                self.emit(event);
            }
            Event::Progress { done, total } => {
                let file = files.get_mut(&id).unwrap();
                let percent = done * 100 / total;
                if percent > file.percent {
                    file.percent = percent;
                    let event = json!({"event": "progress", "id": file.name, "percent": percent});
                    drop(files);
                    self.emit(event);
                }
            }
            Event::Finished(result) => {
                let file = files.remove(&id).unwrap();
                drop(files);
                let mut counts = self.counts.lock().unwrap();
                match &result {
                    Ok(_) => counts.succeeded += 1,
                    Err(Error::Cancelled) => counts.cancelled += 1,
                    Err(_) => counts.failed += 1,
                }
                drop(counts);
                self.emit(match result {
                    Ok(outcome) => {
                        let mut event = json!({
                            "event": "finished", "id": file.name, "status": "ok",
                            "output": file.output.to_string_lossy(),
                            "seconds": (file.begun.elapsed().as_secs_f64() * 1000.0).round() / 1000.0,
                        });
                        if !file.encrypt {
                            verdict(&mut event, outcome);
                        }
                        event
                    }
                    Err(e) => failure(&file.name, &e.into()),
                });
            }
        }
        ControlFlow::Continue(())
    }
}

fn failure(id: &str, problem: &Problem) -> Value {
    let mut event = problem.json();
    event["event"] = "finished".into();
    event["id"] = id.into();
    event
}

/// Obey the commands that make sense for a single file.
pub fn control_one(queue: Arc<Queue>, commands: PathBuf) {
    std::thread::spawn(move || {
        follow(&commands, |line| {
            Command::parse(line).and_then(|command| command.apply(&queue)).unwrap_or_else(|e| {
                eprintln!("{}", e.message);
                ControlFlow::Continue(())
            })
        })
    });
}

struct Command(Value);

impl Command {
    fn parse(line: &str) -> Result<Self> {
        match serde_json::from_str::<Value>(line) {
            Ok(value) if value.is_object() => Ok(Command(value)),
            _ => Err(bad("A command must be a JSON object on one line")),
        }
    }

    fn name(&self) -> &str {
        self.0["command"].as_str().unwrap_or("")
    }

    /// The commands any run understands.
    fn apply(&self, queue: &Queue) -> Result<ControlFlow<()>> {
        match self.name() {
            "threads" => queue.set_threads(self.value()?),
            "stop" => {
                stop::stop(queue);
                return Ok(ControlFlow::Break(()));
            }
            other => return Err(bad(format!("Unknown command \"{other}\""))),
        }
        Ok(ControlFlow::Continue(()))
    }

    fn text(&self, name: &str) -> Result<Option<&str>> {
        match &self.0[name] {
            Value::Null => Ok(None),
            Value::String(s) if s.is_empty() => Ok(None),
            Value::String(s) => Ok(Some(s)),
            _ => Err(bad(format!("\"{name}\" must be a string"))),
        }
    }

    fn number(&self, name: &str) -> Result<Option<usize>> {
        let number = self.0[name].as_u64().and_then(|n| n.try_into().ok());
        if number.is_none() && !self.0[name].is_null() {
            return Err(bad(format!("\"{name}\" must be a whole number")));
        }
        Ok(number)
    }

    fn value(&self) -> Result<usize> {
        self.number("value")?.ok_or_else(|| bad("\"value\" must be a whole number"))
    }

    fn switch(&self, name: &str) -> Result<Option<bool>> {
        match &self.0[name] {
            Value::Null => Ok(None),
            Value::Bool(on) => Ok(Some(*on)),
            _ => Err(bad(format!("\"{name}\" must be true or false"))),
        }
    }
}

fn bad(message: impl Into<String>) -> Problem {
    Problem::new("bad_command", message.into())
}

/// Handle each line of standard input (`-`), or of a file as lines are added to it.
fn follow(commands: &Path, mut handle: impl FnMut(&str) -> ControlFlow<()>) {
    let is_stdin = commands == Path::new("-");
    let pause = || std::thread::sleep(Duration::from_millis(100));
    let mut reader: Box<dyn BufRead> = if is_stdin {
        Box::new(io::stdin().lock())
    } else {
        loop {
            match File::open(commands) {
                Ok(file) => break Box::new(BufReader::new(file)),
                Err(_) => pause(), // not there yet
            }
        }
    };
    let mut line = Vec::new();
    loop {
        let end = matches!(reader.read_until(b'\n', &mut line), Ok(0) | Err(_));
        if !is_stdin && !line.ends_with(b"\n") {
            pause(); // the rest of the line is still to come
            continue;
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim_start_matches('\u{feff}').trim();
        if !text.is_empty() && handle(text).is_break() || end {
            return;
        }
        line.clear();
    }
}
