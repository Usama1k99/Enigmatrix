//! Tab completion: commands, options, option values, RSA keys and paths.

use std::path::MAIN_SEPARATOR;

use super::parser::{Token, tokenize};
use super::registry::{self, CATEGORIES, Command, Kind};
use crate::app::App;

const WINDOWS: [&str; 4] = ["fullscreen", "maximize", "normal", "small"];

/// Finished words, the word being typed, and where it starts.
fn split(before: &str) -> (Vec<String>, String, usize) {
    let texts = |tokens: &[Token]| tokens.iter().map(|t| t.text.clone()).collect();
    match tokenize(before) {
        Ok(tokens) => match tokens.split_last() {
            Some((last, done)) if last.span.end == before.len() => (texts(done), last.text.clone(), last.span.start),
            _ => (texts(&tokens), String::new(), before.len()),
        },
        Err(quote) => {
            let at = before.rfind(quote).unwrap_or(0);
            (texts(&tokenize(&before[..at]).unwrap_or_default()), before[at + 1..].to_owned(), at)
        }
    }
}

/// Where the word before `pos` starts, and what it could become.
pub fn complete(app: &App, text: &str, pos: usize) -> (usize, Vec<String>) {
    let (done, partial, start) = split(&text[..pos]);
    (start, candidates(app, &done, &partial))
}

fn candidates(app: &App, done: &[String], partial: &str) -> Vec<String> {
    let lower = partial.to_lowercase();
    let pick = |words: &[&str]| -> Vec<String> {
        words.iter().filter(|w| w.starts_with(&lower)).map(|w| w.to_string()).collect()
    };
    let Some((name, words)) = done.split_first() else { return pick(&registry::names()) };
    let Some(command) = registry::find(name).filter(|c| !c.raw) else { return vec![] };

    if partial.starts_with('-') {
        let flags = command.flags.iter().map(|f| f.name);
        let args = command.args.iter().filter(|a| a.flag && !a.rest).map(|a| a.name);
        return flags.chain(args).map(|n| format!("--{n}")).filter(|n| n.starts_with(&lower)).collect();
    }
    let option = words.last().and_then(|w| w.strip_prefix("--")).and_then(|n| command.find_flag(n));
    if let Some(option) = option.filter(|o| o.value.is_some()) {
        return match option.name {
            _ if !option.choices.is_empty() => pick(option.choices),
            "rsa" | "set" => key_files(app, &lower),
            "setdir" => path_names(app, partial, true),
            _ if option.kind == Kind::Path => path_names(app, partial, false),
            _ => vec![],
        };
    }

    let position = positional_index(command, words);
    let windows_and = |extra: &[&'static str]| [extra, &WINDOWS].concat();
    match command.name {
        "help" => {
            let categories: Vec<_> = CATEGORIES.iter().map(|(name, _)| *name).collect();
            pick(&[categories, registry::names()].concat())
        }
        "aliases" => pick(&registry::names()),
        "mode" => pick(&[windows_and(&["terminal", "gui"]), vec!["reset"]].concat()),
        "set-preference" => pick(&windows_and(&["terminal", "gui"])),
        "info" => pick(&["cores", "version", "config"]),
        "rsa-key" => match (position, words.iter().find(|w| !w.starts_with("--")).map(String::as_str)) {
            (0, _) => pick(&["list", "use", "new", "dir"]),
            (_, Some("use")) => key_files(app, &lower),
            (_, Some("dir")) => path_names(app, partial, true),
            _ => vec![],
        },
        _ => match command.args.get(position) {
            Some(arg) if arg.name == "rsa" => key_files(app, &lower),
            Some(arg) if arg.kind == Kind::Path => path_names(app, partial, command.name == "cd"),
            Some(arg) => pick(arg.choices),
            None => vec![],
        },
    }
}

/// How many positional words come before the one being typed.
fn positional_index(command: &Command, words: &[String]) -> usize {
    let mut words = words.iter();
    let mut n = 0;
    while let Some(word) = words.next() {
        match word.strip_prefix("--") {
            None => n += 1,
            Some(name) if !name.contains('=') && command.find_flag(name).is_some_and(|f| f.value.is_some()) => {
                words.next();
            }
            Some(_) => {}
        }
    }
    n
}

fn key_files(app: &App, lower: &str) -> Vec<String> {
    app.keys.iter().map(|k| k.file.clone()).filter(|f| f.to_lowercase().starts_with(lower)).collect()
}

fn path_names(app: &App, partial: &str, folders_only: bool) -> Vec<String> {
    let is_separator = |c: char| c == '/' || c == MAIN_SEPARATOR;
    let (head, tail) = partial.split_at(partial.rfind(is_separator).map_or(0, |i| i + 1));
    let tail = tail.to_lowercase();
    let folder = app.resolve(if head.is_empty() { "." } else { head });
    let mut found: Vec<String> = folder
        .read_dir()
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_folder = entry.path().is_dir();
            let wanted = name.to_lowercase().starts_with(&tail) && (is_folder || !folders_only);
            wanted.then(|| if is_folder { format!("{head}{name}{MAIN_SEPARATOR}") } else { format!("{head}{name}") })
        })
        .collect();
    found.sort_by_key(|n| n.to_lowercase());
    found
}

/// What several candidates start with, ignoring case.
pub fn common_prefix(items: &[String]) -> &str {
    let Some(first) = items.first() else { return "" };
    let same = |other: &String| {
        let same = |((_, a), b): &((usize, char), char)| a.to_lowercase().eq(b.to_lowercase());
        first.char_indices().zip(other.chars()).take_while(same).last().map_or(0, |((i, c), _)| i + c.len_utf8())
    };
    &first[..items.iter().map(same).min().unwrap_or(0)]
}

pub fn quote(text: &str) -> String {
    if text.contains(char::is_whitespace) { format!("\"{text}\"") } else { text.to_owned() }
}
