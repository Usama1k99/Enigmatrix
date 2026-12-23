//! Every terminal command: its table entry and what it does.

use std::path::{Path, PathBuf};

use enigmatrix_core::{Format, VERSION};
use serde_json::{Map, Value as Json};
use zeroize::Zeroizing;

use super::parser::{Parsed, Value};
use super::registry::{self, Arg, CATEGORIES, Command, Flag, Kind};
use super::runner::CommandError;
use super::screen::Style::{self, Amber, Dim, Head, Muted, Path as PathStyle, Plain, Success};
use crate::app::{App, WindowRequest};
use crate::bulk::{Bulk, Search, count, has_wildcard};
use crate::paths;
use crate::platform;
use crate::services::{How, Op, Plan, check_pair_name, find_key};
use crate::settings::{UiMode, WindowMode, cpu_count};

pub const BANNER: &str = include_str!("../../assets/banner.txt");

type Done = Result<(), CommandError>;

const YES: Flag = Flag::switch("yes", &["y"], "Skip the confirmation");
const RECURSIVE: Flag = Flag::switch("recursive", &["r"], "With a folder: the folders inside it too");
const ENCRYPT_FLAGS: &[Flag] = &[
    Flag {
        name: "format",
        value: Some("n"),
        choices: &["2", "1"],
        help: "1 makes a file that versions up to 3.2 can open",
        ..Flag::DEFAULT
    },
    RECURSIVE,
    YES,
];
const DECRYPT_FLAGS: &[Flag] = &[Flag::switch("force", &[], "Save what's left of a damaged file"), RECURSIVE, YES];
const WINDOW_CHOICES: &[&str] = &["fullscreen", "maximize", "normal", "small"];

const fn path_arg(name: &'static str, help: &'static str) -> Arg {
    Arg { name, help, required: true, flag: true, kind: Kind::Path, ..Arg::DEFAULT }
}
const fn words(help: &'static str) -> Arg {
    Arg { name: "words", rest: true, help, ..Arg::DEFAULT }
}

pub static COMMANDS: &[Command] = &[
    Command {
        name: "help",
        aliases: &["h"],
        category: "general",
        summary: "List commands or show how one works",
        args: &[Arg { name: "topic", help: "A command or category", ..Arg::DEFAULT }],
        examples: &["help", "help encryption", "help encrypt"],
        run: help,
        ..Command::DEFAULT
    },
    Command {
        name: "aliases",
        aliases: &["alias"],
        category: "general",
        summary: "Show every name a command answers to",
        args: &[Arg { name: "command", help: "Command name or alias", ..Arg::DEFAULT }],
        run: aliases,
        ..Command::DEFAULT
    },
    Command {
        name: "encrypt",
        aliases: &["enc"],
        category: "encryption",
        summary: "Encrypt a file, or many at once",
        args: &[
            path_arg("input", "File to encrypt, or a folder or pattern like *.jpg for many"),
            path_arg("output", "Where to save the encrypted file, or a folder for many"),
            Arg {
                name: "key",
                flag: true,
                secret: true,
                help: "Your key (kept out of history). Not needed with --rsa",
                ..Arg::DEFAULT
            },
            Arg { required: false, ..path_arg("rsa", "Public RSA key in your RSA folder (optional)") },
        ],
        flags: ENCRYPT_FLAGS,
        details: "Paths are relative to the current folder (see cwd and cd).\n\
                  With many files, encrypted ones are skipped and nothing is ever replaced.",
        examples: &[
            "encrypt report.pdf report.pdf.emx \"my key\"",
            "encrypt photos vault \"my key\" --recursive",
            "encrypt *.jpg . \"my key\"",
            "encrypt a.zip a.emx --rsa work_public.pem",
        ],
        run: |app, a| crypto(app, Op::Encrypt, a),
        ..Command::DEFAULT
    },
    Command {
        name: "decrypt",
        aliases: &["dec"],
        category: "encryption",
        summary: "Decrypt files made by Enigmatrix",
        args: &[
            path_arg("input", "Encrypted file, or a folder or pattern like *.emx for many"),
            path_arg("output", "Where to save the decrypted file, or a folder for many"),
            Arg { name: "key", flag: true, secret: true, help: "The key it was encrypted with", ..Arg::DEFAULT },
            Arg { required: false, ..path_arg("rsa", "Private RSA key, if it was encrypted with RSA") },
        ],
        flags: DECRYPT_FLAGS,
        details: "Give the key, or the private RSA key for files encrypted with RSA.\n\
                  Without --rsa, the key selected in the side panel is used.",
        examples: &[
            "decrypt report.pdf.emx report.pdf \"my key\"",
            "decrypt vault photos \"my key\" --recursive",
            "decrypt --input a.emx --output a.zip --rsa work_private.pem",
        ],
        run: |app, a| crypto(app, Op::Decrypt, a),
        ..Command::DEFAULT
    },
    Command {
        name: "clear",
        aliases: &["cls"],
        category: "general",
        summary: "Clear the screen and show the banner",
        flags: &[Flag::switch("plain", &[], "Clear without the banner")],
        details: "Ctrl+L does the same.",
        run: |app, a| {
            app.screen.clear();
            if !a.on("plain") {
                app.show_banner(250.0, true);
            }
            Ok(())
        },
        ..Command::DEFAULT
    },
    Command {
        name: "cwd",
        aliases: &["getcwd", "pwd"],
        category: "general",
        summary: "Show the current folder",
        run: |app, _| {
            let cwd = app.cwd.display().to_string();
            app.screen.spans(&[("Current folder  ", Muted), (&cwd, PathStyle)]);
            Ok(())
        },
        ..Command::DEFAULT
    },
    Command {
        name: "cd",
        category: "general",
        summary: "Change the current folder",
        args: &[Arg { flag: false, ..path_arg("path", "Folder, \"..\", \"~\" or \"-\" (previous)") }],
        examples: &["cd ..", "cd \"C:\\My Files\"", "cd -"],
        run: cd,
        ..Command::DEFAULT
    },
    Command {
        name: "tree",
        category: "general",
        summary: "Show a folder's structure",
        args: &[Arg { required: false, flag: false, ..path_arg("path", "Folder (default: current)") }],
        flags: &[Flag {
            name: "depth",
            value: Some("n"),
            kind: Kind::Int,
            help: "How many levels deep (default 3)",
            ..Flag::DEFAULT
        }],
        examples: &["tree", "tree src --depth 2"],
        run: tree,
        ..Command::DEFAULT
    },
    Command {
        name: "mode",
        aliases: &["m"],
        category: "utility",
        summary: "Switch between panel and terminal, or change the window",
        args: &[words("Any of: terminal, gui, fullscreen, maximize, normal, small, reset")],
        flags: &[
            Flag::switch("terminal", &[], "Hide the side panel"),
            Flag::switch("gui", &["ui"], "Show the side panel"),
            Flag::switch("fullscreen", &[], "Fullscreen window"),
            Flag::switch("maximize", &[], "Maximized window"),
            Flag::switch("normal", &[], "Normal window (1200×800)"),
            Flag::switch("small", &[], "Small window (1200×700)"),
            Flag::switch("reset", &[], "Normal window with the side panel"),
        ],
        details: "With no arguments, shows the current mode. Changes last until you close the app;\n\
                  use set-preference to keep them.",
        examples: &["mode --terminal", "m --fullscreen --terminal", "mode gui normal"],
        run: mode,
        ..Command::DEFAULT
    },
    Command {
        name: "set-preference",
        aliases: &["preference", "prefer"],
        category: "utility",
        summary: "Save window, panel and CPU-core preferences",
        args: &[words("Values can also be given bare: prefer terminal maximize 4")],
        flags: &[
            Flag {
                name: "window",
                value: Some("mode"),
                choices: WINDOW_CHOICES,
                help: "fullscreen, maximize, normal or small",
                ..Flag::DEFAULT
            },
            Flag {
                name: "ui",
                value: Some("mode"),
                choices: &["terminal", "gui", "ui"],
                help: "terminal or gui",
                ..Flag::DEFAULT
            },
            Flag {
                name: "cores",
                value: Some("n"),
                kind: Kind::Int,
                help: "CPU cores for encryption (1 to your CPU count)",
                ..Flag::DEFAULT
            },
            Flag::switch("default", &[], "Restore the default preferences"),
        ],
        details: "Preferences apply now and every time Enigmatrix starts.\n\
                  With no arguments, shows the saved preferences.",
        examples: &["set-preference --ui terminal --window fullscreen --cores 4", "prefer --default"],
        run: prefer,
        ..Command::DEFAULT
    },
    Command {
        name: "rsa-key",
        aliases: &["rsa"],
        category: "utility",
        summary: "Create, list and choose RSA keys",
        args: &[
            Arg {
                name: "action",
                choices: &["list", "use", "new", "dir", "show"],
                help: "list, use, new or dir",
                ..Arg::DEFAULT
            },
            Arg { name: "value", help: "Key name or folder", ..Arg::DEFAULT },
        ],
        flags: &[
            Flag {
                name: "generate",
                value: Some("name"),
                help: "Create a key pair (same as \"new\")",
                ..Flag::DEFAULT
            },
            Flag {
                name: "setdir",
                value: Some("folder"),
                kind: Kind::Path,
                help: "Set the RSA folder (same as \"dir\")",
                ..Flag::DEFAULT
            },
            Flag { name: "set", value: Some("file"), help: "Choose a key (same as \"use\")", ..Flag::DEFAULT },
            Flag::switch("show", &[], "List the folder's keys (same as \"list\")"),
        ],
        details: "Public keys encrypt, private keys decrypt.",
        examples: &["rsa list", "rsa dir \"C:\\My Keys\"", "rsa new work", "rsa use work_public.pem"],
        run: rsa,
        ..Command::DEFAULT
    },
    Command {
        name: "benchmark",
        aliases: &["benchm", "bmark", "bm"],
        category: "utility",
        summary: "Time a 100 MB encryption to estimate future runs",
        args: &[Arg {
            name: "cores",
            flag: true,
            kind: Kind::Int,
            help: "Cores to test (default: your saved preference)",
            ..Arg::DEFAULT
        }],
        details: "Encrypts a generated 100 MB file and saves the time for that core count.\n\
                  The test files are deleted afterwards; your files aren't touched.",
        examples: &["benchmark", "bm 4"],
        run: benchmark,
        ..Command::DEFAULT
    },
    Command {
        name: "motion",
        category: "utility",
        summary: "Turn animations and typing effects on or off",
        args: &[Arg { name: "state", choices: &["on", "off"], help: "on or off", ..Arg::DEFAULT }],
        run: |app, a| {
            match a.text("state") {
                Some(state) => {
                    app.settings.set_motion(state == "on");
                    app.apply_motion();
                    app.screen.plain(format!("Motion turned {state}."));
                }
                None => {
                    app.screen.plain(format!("Motion is {}.", if app.settings.motion() { "on" } else { "off" }));
                }
            }
            Ok(())
        },
        ..Command::DEFAULT
    },
    Command {
        name: "info",
        aliases: &["showinfo", "getinfo"],
        category: "general",
        summary: "Show version, CPU cores in use and saved settings",
        args: &[words("cores, version or config")],
        flags: &[
            Flag::switch("cores", &["core", "cpus", "cpu"], "CPU cores used for encryption"),
            Flag::switch("version", &["ver", "v"], "Enigmatrix version"),
            Flag::switch("config", &["cfg"], "Saved configuration"),
        ],
        run: info,
        ..Command::DEFAULT
    },
    Command {
        name: "history",
        category: "general",
        summary: "Show or clear the command history",
        flags: &[Flag::switch("clear", &[], "Forget every saved command")],
        run: history,
        ..Command::DEFAULT
    },
    Command {
        name: "run-as-admin",
        aliases: &["admin", "sudo"],
        category: "general",
        summary: "Restart Enigmatrix with admin rights",
        run: |app, _| {
            if platform::is_admin() {
                app.screen.plain("Already running as admin.");
                return Ok(());
            }
            platform::restart_as_admin().map_err(CommandError::new)?;
            app.window.push(WindowRequest::Close);
            Ok(())
        },
        ..Command::DEFAULT
    },
    Command {
        name: "exit",
        aliases: &["close"],
        category: "general",
        summary: "Close Enigmatrix",
        run: |app, _| {
            app.window.push(WindowRequest::Close);
            Ok(())
        },
        ..Command::DEFAULT
    },
    Command {
        name: "ascii-art",
        aliases: &["ascii", "art"],
        category: "misc",
        summary: "Show the Enigmatrix banner",
        args: &[Arg { name: "mode", choices: &["clear"], help: "\"clear\" clears the screen first", ..Arg::DEFAULT }],
        flags: &[Flag::switch("clear", &[], "Clear the screen, then show the banner with the welcome line")],
        run: |app, a| {
            let clear = a.on("clear") || a.text("mode").is_some();
            if clear {
                app.screen.clear();
            }
            app.show_banner(220.0, clear);
            Ok(())
        },
        ..Command::DEFAULT
    },
    Command {
        name: "echo",
        aliases: &["print", "say"],
        category: "misc",
        summary: "Print text (arithmetic is worked out)",
        raw: true,
        examples: &["echo Hello, World!", "say 2**16"],
        run: |app, a| {
            let value = super::calc::evaluate(&a.rest).ok().flatten();
            app.screen.plain(value.unwrap_or_else(|| a.rest.clone()));
            Ok(())
        },
        ..Command::DEFAULT
    },
    Command { name: "#", category: "misc", summary: "A comment: does nothing", raw: true, ..Command::DEFAULT },
    Command {
        name: "test",
        aliases: &["testing"],
        category: "misc",
        summary: "Echo parsed arguments (debug)",
        args: &[Arg { name: "args", rest: true, ..Arg::DEFAULT }],
        hidden: true,
        any_flags: true,
        run: test,
        ..Command::DEFAULT
    },
];

// -- general ----------------------------------------------------------------

fn help(app: &mut App, a: &Parsed) -> Done {
    let out = &mut app.screen;
    let Some(topic) = a.text("topic") else {
        out.line("Commands by category", Head);
        let rows: Vec<_> = CATEGORIES
            .iter()
            .map(|(name, about)| (capitalize(name), format!("{about}  ({})", registry::in_category(name).count())))
            .collect();
        out.table(&rows, 2);
        out.muted("Type \"help <category>\" to list its commands, or \"help <command>\" for details.");
        return Ok(());
    };
    let lower = topic.to_lowercase();
    if CATEGORIES.iter().any(|(name, _)| *name == lower) {
        out.line(format!("{} commands", capitalize(&lower)), Head);
        out.table(&registry::in_category(&lower).map(|c| (c.name, c.summary)).collect::<Vec<_>>(), 2);
        return Ok(());
    }
    let Some(command) = registry::find(&lower) else {
        let hint = registry::suggest(&lower).map(|s| format!(" Did you mean \"{s}\"?")).unwrap_or_default();
        return Err(CommandError::new(format!("No command or category called \"{topic}\".{hint}")));
    };
    out.spans(&[(command.name, Head), ("  ", Plain), (command.summary, Plain)]);
    out.spans(&[("  usage  ", Muted), (&command.usage(), Amber)]);
    if !command.args.is_empty() {
        out.muted("Arguments");
        let row = |a: &Arg| {
            let also = if a.flag { format!("  (or --{})", a.name) } else { String::new() };
            (a.display(), format!("{}{also}", a.help))
        };
        out.table(&command.args.iter().map(row).collect::<Vec<_>>(), 4);
    }
    if !command.flags.is_empty() {
        out.muted("Options");
        let row = |f: &Flag| {
            let alias = |a: &&str| if a.len() == 1 { format!(", -{a}") } else { format!(", --{a}") };
            (f.display() + &f.aliases.iter().map(alias).collect::<String>(), f.help)
        };
        out.table(&command.flags.iter().map(row).collect::<Vec<_>>(), 4);
    }
    for line in command.details.lines() {
        out.plain(format!("  {line}"));
    }
    if !command.examples.is_empty() {
        out.muted("Examples");
        for example in command.examples {
            out.line(format!("    {example}"), PathStyle);
        }
    }
    if !command.aliases.is_empty() {
        out.spans(&[("  aliases  ", Muted), (&command.aliases.join(", "), Plain)]);
    }
    Ok(())
}

fn capitalize(word: &str) -> String {
    word[..1].to_uppercase() + &word[1..]
}

fn aliases(app: &mut App, a: &Parsed) -> Done {
    let Some(name) = a.text("command") else {
        let names = |c: &Command| if c.aliases.is_empty() { "—".into() } else { c.aliases.join(", ") };
        app.screen.table(&registry::visible().map(|c| (c.name, names(c))).collect::<Vec<_>>(), 2);
        return Ok(());
    };
    let command = registry::find(name).ok_or_else(|| CommandError::new(format!("Invalid command name \"{name}\"")))?;
    app.screen.plain(format!("Aliases for {name}: {}", [&[command.name], command.aliases].concat().join(" | ")));
    Ok(())
}

fn cd(app: &mut App, a: &Parsed) -> Done {
    let target = a.text("path").unwrap_or_default();
    let folder = if target == "-" {
        app.previous_cwd.clone().ok_or_else(|| CommandError::new("No previous folder yet"))?
    } else {
        app.resolve(target)
    };
    if !folder.is_dir() {
        return Err(CommandError::new(format!("No such folder: \"{target}\"")));
    }
    app.screen.spans(&[("Now in  ", Muted), (&folder.display().to_string(), PathStyle)]);
    app.previous_cwd = Some(std::mem::replace(&mut app.cwd, folder));
    Ok(())
}

fn tree(app: &mut App, a: &Parsed) -> Done {
    let depth = a.int("depth").filter(|d| *d >= 1).unwrap_or(3) as usize;
    let folder = app.resolve(a.text("path").unwrap_or("."));
    if !folder.exists() {
        return Err(CommandError::new(format!("No such path: \"{}\"", a.text("path").unwrap_or_default())));
    }
    app.screen.spans(&[("Tree of  ", Muted), (&folder.display().to_string(), PathStyle)]);
    let mut lines = Vec::new();
    tree_lines(&folder, "", depth, &mut lines);
    for (line, style) in lines {
        app.screen.line(line, style);
    }
    Ok(())
}

fn tree_lines(folder: &Path, prefix: &str, depth: usize, out: &mut Vec<(String, Style)>) {
    if depth == 0 {
        out.push((format!("{prefix}└── (More items hidden...)"), Plain));
        return;
    }
    let mut entries: Vec<_> = match folder.read_dir() {
        Ok(entries) => entries.flatten().map(|e| e.path()).collect(),
        Err(_) => {
            out.push((format!("{prefix}└── [Can't open]"), Plain));
            return;
        }
    };
    entries.sort_by_key(|p| paths::file_name(p).to_lowercase());
    for (i, path) in entries.iter().enumerate() {
        let last = i + 1 == entries.len();
        let (branch, below) = if last { ("└── ", "    ") } else { ("├── ", "│   ") };
        // A line break in a file name would break the drawing.
        let name = paths::file_name(path).replace(['\n', '\r'], "?");
        if path.is_dir() {
            out.push((format!("{prefix}{branch}{name}/"), PathStyle));
            tree_lines(path, &format!("{prefix}{below}"), depth - 1, out);
        } else {
            out.push((format!("{prefix}{branch}{name}"), Plain));
        }
    }
}

fn info(app: &mut App, a: &Parsed) -> Done {
    let words = a.rest_words("words");
    let asked = |name: &str| {
        let flag = a.command.find_flag(name).unwrap();
        a.on(name) || words.iter().any(|w| w == name || flag.aliases.contains(&w.as_str()))
    };
    let (cores, version, config) = (asked("cores"), asked("version"), asked("config"));
    let used = app.settings.cores();
    if cores {
        app.screen.plain(format!("Enigmatrix uses {used} cores of your CPU."));
    }
    if version {
        app.screen.plain(format!("Enigmatrix version {VERSION}"));
    }
    if config {
        app.screen.plain(app.settings.describe());
    }
    if !(cores || version || config) {
        let benchmark = app.settings.benchmark(used).map_or("not run yet".into(), |s| format!("{s:.2} s per 100 MB"));
        let folder = app.settings.rsa_folder().map_or("not set".into(), |p| p.display().to_string());
        app.screen.table(
            &[
                ("Version", VERSION.to_owned()),
                ("Cores", format!("{used} of {}", cpu_count())),
                ("Benchmark", benchmark),
                ("RSA folder", folder),
            ],
            2,
        );
    }
    Ok(())
}

fn history(app: &mut App, a: &Parsed) -> Done {
    if a.on("clear") {
        app.history.clear();
        app.screen.plain("History cleared.");
    } else if app.history.entries.is_empty() {
        app.screen.muted("No commands yet.");
    }
    let width = app.history.entries.len().to_string().len();
    for (i, entry) in app.history.entries.iter().enumerate() {
        app.screen.spans(&[(&format!("{:>width$}  ", i + 1), Dim), (entry, Plain)]);
    }
    Ok(())
}

fn test(app: &mut App, a: &Parsed) -> Done {
    let json = |value: &Value| match value {
        Value::On => Json::Bool(true),
        Value::Int(n) => Json::from(*n),
        Value::Text(text) => Json::from(text.as_str()),
        Value::Words(words) => Json::from(words.clone()),
    };
    if !a.words.is_empty() {
        app.screen.plain(serde_json::to_string_pretty(&a.words).unwrap_or_default());
    }
    if !a.extra.is_empty() {
        let extra: Map<_, _> = a.extra.iter().map(|(k, v)| (k.clone(), json(v))).collect();
        app.screen.plain(serde_json::to_string_pretty(&extra).unwrap_or_default());
    }
    Ok(())
}

// -- encryption -------------------------------------------------------------

fn crypto(app: &mut App, op: Op, a: &Parsed) -> Done {
    let input = app.resolve(a.text("input").unwrap_or_default());
    let output = app.resolve(a.text("output").unwrap_or_default());
    let selected = app.rsa_file.clone().filter(|_| op == Op::Decrypt);
    let rsa = a.text("rsa").map(str::to_owned).or(selected);
    let key = a.text("key").unwrap_or_default();
    let format = if a.text("format") == Some("1") { Format::V1 } else { Format::V2 };
    let how = How { format, force: a.on("force") };
    if !input.is_file() && (input.is_dir() || has_wildcard(&input)) {
        return crypto_many(app, op, input, output, key, rsa, how, a);
    }
    let plan = Plan::new(&app.settings, op, Some(&input), Some(&output), key, rsa.as_deref(), how)?;
    if a.on("yes") {
        run_plan(app, plan);
        return Ok(());
    }
    let mut rows = plan.rows();
    if plan.output.exists() {
        rows.push(("Note", "the output file already exists and will be replaced".into()));
    }
    app.screen.table(&rows, 2);
    app.ask(&format!("{} this file?", op.verb()), move |app| run_plan(app, plan));
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn crypto_many(
    app: &mut App,
    op: Op,
    input: PathBuf,
    output: PathBuf,
    key: &str,
    rsa: Option<String>,
    how: How,
    a: &Parsed,
) -> Done {
    let (folder, pattern) = if input.is_dir() {
        (input, None)
    } else {
        let folder = input.parent().unwrap_or(Path::new("")).to_path_buf();
        if has_wildcard(&folder) {
            return Err(CommandError::new("* and ? only work in the last part of a path"));
        }
        if !folder.is_dir() {
            return Err(CommandError::new(format!("No such folder: \"{}\"", folder.display())));
        }
        (folder, Some(paths::file_name(&input)))
    };
    let (yes, key) = (a.on("yes"), Zeroizing::new(key.to_owned()));
    // Results of an earlier run in a folder of their own aren't input.
    let search = Search { sources: vec![folder], pattern, recursive: a.on("recursive"), except: Some(output.clone()) };
    app.screen.muted("Looking for files…");
    app.look(search, move |app, found| {
        let bulk = found
            .map_err(CommandError::new)
            .and_then(|items| Ok(Bulk::new(&app.settings, op, &items, Some(&output), &key, rsa.as_deref(), how)?));
        let bulk = match bulk {
            Ok(bulk) => bulk,
            Err(e) => return app.screen.error(e.message),
        };
        if yes {
            return app.run_bulk(bulk, |_, _| {});
        }
        app.screen.table(&bulk.rows(), 2);
        let question = format!("{} {}?", op.verb(), count(bulk.len()));
        app.ask(&question, move |app| app.run_bulk(bulk, |_, _| {}));
    });
    Ok(())
}

fn run_plan(app: &mut App, plan: Plan) {
    app.screen.muted(format!("{}…", plan.op.doing()));
    let label = format!("{} {}", plan.op.verb(), paths::file_name(&plan.input));
    let (done, output) = (format!("{}  ", plan.op.done()), plan.output.display().to_string());
    app.start_job(
        label,
        true,
        move |job| plan.run(job),
        move |app, end| {
            if end.result.is_ok() {
                app.screen.spans(&[(&done, Success), (&output, PathStyle)]);
            }
        },
    );
}

// -- preferences ------------------------------------------------------------

fn mode(app: &mut App, a: &Parsed) -> Done {
    let mut words = a.rest_words("words");
    words.extend(a.values.iter().filter(|(_, v)| **v == Value::On).map(|(k, _)| k.to_string()));
    let mut window = None;
    let mut ui = None;
    let mut unknown = vec![];
    let mut reset = false;
    for word in &words {
        match (WindowMode::parse(word), UiMode::parse(word)) {
            (Some(w), _) => window = Some(w),
            (_, Some(u)) => ui = Some(u),
            _ if word == "reset" => reset = true,
            _ => unknown.push(word.as_str()),
        }
    }
    if !unknown.is_empty() {
        let usage = format!("usage: {}", a.command.usage());
        return Err(CommandError::usage(format!("Unknown mode: {}", unknown.join(", ")), &usage));
    }
    if reset {
        app.screen.plain("Switching to the normal window with the side panel.");
        app.window.push(WindowRequest::Mode(WindowMode::Normal));
        app.ui_mode = UiMode::Gui;
        return Ok(());
    }
    if words.is_empty() {
        let panel = if app.ui_mode == UiMode::Gui { "shown" } else { "hidden (terminal only)" };
        app.screen.table(&[("Panel", panel), ("Saved window", app.settings.window_mode().name())], 2);
    }
    if let Some(window) = window {
        app.screen.plain(format!("Switching to {} window.", window.name()));
        app.window.push(WindowRequest::Mode(window));
    }
    if let Some(ui) = ui {
        app.screen.plain(match ui {
            UiMode::Gui => "Showing the side panel.",
            UiMode::Terminal => "Showing only the terminal.",
        });
        app.ui_mode = ui;
    }
    Ok(())
}

fn prefer(app: &mut App, a: &Parsed) -> Done {
    if a.on("default") {
        app.settings.reset_prefs();
        app.screen.plain("Restored the default preferences:");
        show_prefs(app);
        app.apply_preferences();
        return Ok(());
    }
    let mut window = a.text("window").and_then(WindowMode::parse);
    let mut ui = a.text("ui").and_then(UiMode::parse);
    let mut cores = a.int("cores");
    for word in a.rest_words("words") {
        match (WindowMode::parse(&word), UiMode::parse(&word), word.parse()) {
            (Some(w), ..) => window = Some(w),
            (_, Some(u), _) => ui = Some(u),
            (.., Ok(n)) => cores = Some(n),
            _ => {
                return Err(CommandError::usage(
                    format!("Unknown preference \"{word}\""),
                    "usage: set-preference --window <mode> --ui <mode> --cores <n>",
                ));
            }
        }
    }
    if window.is_none() && ui.is_none() && cores.is_none() {
        show_prefs(app);
        app.screen.muted("Change them with \"set-preference --window maximize --ui terminal --cores 4\".");
        return Ok(());
    }
    let cores = cores.map(check_cores).transpose()?;
    if let Some(window) = window {
        app.settings.set_window_mode(window);
        app.screen.plain(format!("Window preference: {}", window.name()));
    }
    if let Some(ui) = ui {
        app.settings.set_ui_mode(ui);
        app.screen.plain(format!("Panel preference: {}", ui.name()));
    }
    if let Some(cores) = cores {
        app.settings.set_cores(cores);
        app.screen.plain(format!("Core preference: {cores}"));
    }
    app.apply_preferences();
    app.screen.success("Preferences saved.");
    if let Some(cores) = cores.filter(|c| app.settings.benchmark(*c).is_none()) {
        app.screen.muted(format!("No benchmark for {cores} cores yet, running one."));
        app.run_later(format!("benchmark {cores}"));
    }
    Ok(())
}

fn show_prefs(app: &mut App) {
    let s = &app.settings;
    let rows = [
        ("Window", s.window_mode().name().to_owned()),
        ("Panel", s.ui_mode().name().to_owned()),
        ("Cores", s.cores().to_string()),
        ("Motion", if s.motion() { "on" } else { "off" }.to_owned()),
    ];
    app.screen.table(&rows, 2);
}

fn check_cores(cores: i64) -> Result<usize, CommandError> {
    let most = cpu_count().max(2);
    match usize::try_from(cores) {
        Ok(n) if (1..=most).contains(&n) => Ok(n),
        _ => Err(CommandError::new(format!("Core count must be between 1 and {most}, got {cores}"))),
    }
}

fn benchmark(app: &mut App, a: &Parsed) -> Done {
    let cores = check_cores(a.int("cores").unwrap_or(app.settings.cores() as i64))?;
    let before = app.settings.benchmark(cores);
    app.screen.muted(format!("Running benchmark with {cores} cores…"));
    let seconds = std::sync::Arc::new(std::sync::Mutex::new(0.0));
    let result = seconds.clone();
    let label = format!("Benchmark ({cores} cores)");
    let run = move |job: &crate::jobs::Reporter| {
        *result.lock().unwrap() = crate::jobs::benchmark(job, cores)?;
        Ok(())
    };
    app.start_job(label, true, run, move |app, end| {
        if end.result.is_err() {
            return;
        }
        let seconds = *seconds.lock().unwrap();
        app.settings.save_benchmark(cores, seconds);
        app.screen.muted(format!("Encrypted 100 MB in {seconds:.4} s ({:.0} MB/s).", 100.0 / seconds));
        if let Some(before) = before {
            let change = (seconds - before) / before * 100.0;
            app.screen.muted(format!("Previous run: {before:.4} s ({change:+.0}%)."));
        }
        app.screen.success(format!("Saved benchmark for {cores} cores."));
    });
    Ok(())
}

// -- RSA --------------------------------------------------------------------

fn rsa(app: &mut App, a: &Parsed) -> Done {
    let (action, value) = if let Some(name) = a.text("generate") {
        ("new", Some(name))
    } else if let Some(folder) = a.text("setdir") {
        ("dir", Some(folder))
    } else if let Some(file) = a.text("set") {
        ("use", Some(file))
    } else {
        (a.text("action").filter(|_| !a.on("show")).unwrap_or("list"), a.text("value"))
    };
    if matches!(action, "list" | "show") {
        list_keys(app);
        return Ok(());
    }
    let what = if action == "dir" { "folder" } else { "name" };
    let Some(value) = value else {
        return Err(CommandError::usage(
            format!("rsa {action} needs a {what}"),
            &format!("usage: rsa {action} <{what}>"),
        ));
    };
    match action {
        "dir" => {
            let folder = app.resolve(value);
            app.set_rsa_folder(&folder)?;
            app.screen.spans(&[("RSA folder set to  ", Muted), (&folder.display().to_string(), PathStyle)]);
            list_keys(app);
        }
        "use" => {
            app.refresh_keys();
            let key = find_key(&app.keys, value)
                .cloned()
                .ok_or_else(|| CommandError::new(format!("No key called \"{value}\" in your RSA folder.")))?;
            app.screen.plain(format!("Using {} ({} key).", key.file, key.kind_name()));
            app.rsa_file = Some(key.file);
        }
        _ => new_pair(app, value)?,
    }
    Ok(())
}

fn new_pair(app: &mut App, name: &str) -> Done {
    if app.settings.rsa_folder().is_none() {
        return Err(CommandError::new("Choose a folder for RSA keys first: \"rsa dir <folder>\"."));
    }
    check_pair_name(name)?;
    let name = name.to_owned();
    if app.pair_exists(&name) {
        let question = format!("A key pair called \"{name}\" already exists. Replace it?");
        app.ask(&question, move |app| app.generate_pair(name));
    } else {
        app.generate_pair(name);
    }
    Ok(())
}

fn list_keys(app: &mut App) {
    app.refresh_keys();
    let Some(folder) = app.settings.rsa_folder().filter(|f| f.is_dir()) else {
        return app.screen.muted("No RSA folder yet. Set one with \"rsa dir <folder>\".");
    };
    app.screen.spans(&[("RSA folder  ", Muted), (&folder.display().to_string(), PathStyle)]);
    if app.keys.is_empty() {
        app.screen.muted("No keys in this folder. Create a pair with \"rsa new <name>\".");
    }
    for (i, key) in app.keys.iter().enumerate() {
        let selected = if app.rsa_file.as_ref() == Some(&key.file) { "   selected" } else { "" };
        app.screen.spans(&[
            (&format!("  {}. ", i + 1), Dim),
            (&format!("{}  ", key.tag()), if key.tag() == "pub" { Amber } else { Muted }),
            (&key.file, Plain),
            (selected, Success),
        ]);
    }
}
