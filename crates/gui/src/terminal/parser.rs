//! Splitting a line into words and matching them to a command's arguments.
//!
//! Windows backslashes stay as typed. Words fill arguments in order,
//! `--name value` sets any argument, and option names ignore case.

use std::collections::BTreeMap;
use std::ops::Range;

use super::registry::{self, Arg, Command, Flag, Kind};
use super::runner::CommandError;

pub const KEY_PLACEHOLDER: &str = "<key>";

#[derive(Clone, Debug)]
pub struct Token {
    pub text: String,
    pub span: Range<usize>,
    pub quoted: bool,
}

/// The words of a line, or the quote that was never closed.
pub fn tokenize(line: &str) -> Result<Vec<Token>, char> {
    let mut tokens = Vec::new();
    let mut at = 0;
    while let Some(skip) = line[at..].find(|c: char| !c.is_whitespace()) {
        let start = at + skip;
        at = start;
        let (mut text, mut quoted) = (String::new(), false);
        while let Some(c) = line[at..].chars().next().filter(|c| !c.is_whitespace()) {
            at += c.len_utf8();
            if c == '"' || c == '\'' {
                quoted = true;
                let close = line[at..].find(c).ok_or(c)?;
                text.push_str(&line[at..at + close]);
                at += close + 1;
            } else {
                text.push(c);
            }
        }
        tokens.push(Token { text, span: start..at, quoted });
    }
    Ok(tokens)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    On,
    Int(i64),
    Text(String),
    Words(Vec<String>),
}

pub struct Parsed {
    pub command: &'static Command,
    pub values: BTreeMap<&'static str, Value>,
    /// Options the command doesn't declare (only `test` allows them).
    pub extra: BTreeMap<String, Value>,
    pub words: Vec<String>,
    pub secrets: Vec<Range<usize>>,
    /// The text after the name, for raw commands.
    pub rest: String,
}

impl Parsed {
    pub fn text(&self, name: &str) -> Option<&str> {
        match self.values.get(name) {
            Some(Value::Text(text)) if !text.is_empty() => Some(text),
            _ => None,
        }
    }
    pub fn int(&self, name: &str) -> Option<i64> {
        match self.values.get(name) {
            Some(Value::Int(n)) => Some(*n),
            _ => None,
        }
    }
    pub fn on(&self, name: &str) -> bool {
        self.values.get(name) == Some(&Value::On)
    }
    /// The words of a `rest` argument, in lower case.
    pub fn rest_words(&self, name: &str) -> Vec<String> {
        match self.values.get(name) {
            Some(Value::Words(words)) => words.iter().map(|w| w.to_lowercase()).collect(),
            _ => vec![],
        }
    }
    pub fn missing(&self) -> Vec<String> {
        let missing = |a: &&Arg| a.required && self.text(a.name).is_none() && self.int(a.name).is_none();
        self.command.args.iter().filter(missing).map(Arg::display).collect()
    }
}

fn convert(text: &str, kind: Kind, label: &str, choices: &[&str], usage: &str) -> Result<Value, CommandError> {
    if kind == Kind::Int {
        return text
            .trim()
            .parse()
            .map(Value::Int)
            .map_err(|_| CommandError::usage(format!("{label} must be a whole number, got \"{text}\""), usage));
    }
    if choices.is_empty() {
        return Ok(Value::Text(text.to_owned()));
    }
    let lower = text.to_lowercase();
    if choices.contains(&lower.as_str()) {
        Ok(Value::Text(lower))
    } else {
        Err(CommandError::usage(format!("{label} must be one of: {}", choices.join(", ")), usage))
    }
}

/// Parse a line that isn't blank.
pub fn parse(line: &str) -> Result<Parsed, CommandError> {
    let tokens = tokenize(line).map_err(|q| CommandError::new(format!("Missing closing {q} quote")))?;
    let Some((name, rest)) = tokens.split_first() else { return Err(CommandError::new("Nothing to run")) };
    let command = registry::find(&name.text).ok_or_else(|| {
        let hint = registry::suggest(&name.text).map(|s| format!(" Did you mean \"{s}\"?")).unwrap_or_default();
        CommandError::new(format!("Unknown command \"{}\".{hint} Type help to see all commands.", name.text))
    })?;
    let mut parsed = Parsed {
        command,
        values: BTreeMap::new(),
        extra: BTreeMap::new(),
        words: vec![],
        secrets: vec![],
        rest: String::new(),
    };
    if command.raw {
        parsed.rest = line[name.span.end..].trim().to_owned();
        return Ok(parsed);
    }

    let usage = format!("usage: {}", command.usage());
    let fail = |message: String| Err(CommandError::usage(message, &usage));
    let mut words = std::collections::VecDeque::new();
    let mut rest = rest.iter().peekable();
    while let Some(token) = rest.next() {
        let text = token.text.as_str();
        if let Some(body) = text.strip_prefix("--").filter(|_| !token.quoted || text.contains('=')) {
            let (name, inline) = body.split_once('=').map_or((body, None), |(n, v)| (n, Some(v)));
            if name.is_empty() {
                return fail("\"--\" must be followed by an option name".into());
            }
            let Some(flag) = command.find_flag(name) else {
                if !command.any_flags {
                    return fail(format!("Unknown option --{name} for {}", command.name));
                }
                let next = || rest.next_if(|t| !t.text.starts_with("--")).map(|t| t.text.as_str());
                let value = inline.or_else(next).map_or(Value::On, |v| Value::Text(v.to_owned()));
                parsed.extra.insert(name.to_lowercase(), value);
                continue;
            };
            if flag.value.is_none() {
                if inline.is_some() {
                    return fail(format!("--{} doesn't take a value", flag.name));
                }
                parsed.values.insert(flag.name, Value::On);
                continue;
            }
            let (value, span) = match inline {
                // The value starts after "=", with its quotes if it has them.
                Some(value) => {
                    (value, token.span.start + line[token.span.clone()].find('=').unwrap() + 1..token.span.end)
                }
                None => match rest.next() {
                    Some(next) => (next.text.as_str(), next.span.clone()),
                    None => return fail(format!("--{} needs a value", flag.name)),
                },
            };
            if command.args.iter().any(|a| a.name == flag.name && a.secret) {
                parsed.secrets.push(span);
            }
            let label = format!("--{}", flag.name);
            parsed.values.insert(flag.name, convert(value, flag.kind, &label, flag.choices, &usage)?);
        } else if !token.quoted && text.len() == 2 && text.starts_with('-') && text.as_bytes()[1].is_ascii_alphabetic()
        {
            let short = text[1..].to_lowercase();
            let is_short = |f: &&Flag| f.value.is_none() && f.aliases.contains(&short.as_str());
            let Some(flag) = command.flags.iter().find(is_short) else {
                return fail(format!("Unknown option {text} for {}", command.name));
            };
            parsed.values.insert(flag.name, Value::On);
        } else {
            words.push_back(token);
        }
    }

    parsed.words = words.iter().map(|t| t.text.clone()).collect();
    for arg in command.args {
        if parsed.values.contains_key(arg.name) {
            continue;
        }
        if arg.rest && !words.is_empty() {
            parsed.values.insert(arg.name, Value::Words(words.drain(..).map(|t| t.text.clone()).collect()));
        }
        let Some(token) = words.pop_front() else { break };
        if arg.secret {
            parsed.secrets.push(token.span.clone());
        }
        parsed.values.insert(arg.name, convert(&token.text, arg.kind, arg.name, arg.choices, &usage)?);
    }
    if !words.is_empty() {
        let extra: Vec<_> = words.iter().map(|t| t.text.as_str()).collect();
        return fail(format!("Too many arguments: {}", extra.join(" ")));
    }
    Ok(parsed)
}

/// The line with its secrets (the encryption key) replaced by a placeholder.
pub fn mask(line: &str, secrets: &[Range<usize>]) -> String {
    let mut spans = secrets.to_vec();
    spans.sort_by_key(|s| std::cmp::Reverse(s.start));
    let mut out = line.to_owned();
    for span in spans {
        out.replace_range(span, KEY_PLACEHOLDER);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn p(line: &str) -> Parsed {
        parse(line).unwrap_or_else(|e| panic!("{line}: {}", e.message))
    }
    fn err(line: &str) -> String {
        parse(line).err().expect(line).message
    }

    #[test]
    fn backslashes_and_quotes() {
        let words: Vec<_> = tokenize(r#"cd "C:\My Keys" D:\data"#).unwrap().into_iter().map(|t| t.text).collect();
        assert_eq!(words, ["cd", r"C:\My Keys", r"D:\data"]);
        assert_eq!(tokenize("echo \"oops").err(), Some('"'));
    }

    #[test]
    fn words_and_options_agree() {
        let a = p("encrypt a.txt b.enx \"my key\" pub.pem");
        let b = p("enc --input a.txt --output b.enx --key=my_key --rsa pub.pem");
        assert_eq!((a.command.name, b.command.name), ("encrypt", "encrypt"));
        let all = |p: &Parsed| ["input", "output", "key", "rsa"].map(|n| p.text(n).unwrap().to_owned());
        assert_eq!(all(&a), ["a.txt", "b.enx", "my key", "pub.pem"]);
        assert_eq!(all(&b), ["a.txt", "b.enx", "my_key", "pub.pem"]);
        let c = p("encrypt a --key k123 b");
        assert_eq!((c.text("input"), c.text("output"), c.text("key")), (Some("a"), Some("b"), Some("k123")));
    }

    #[test]
    fn keys_are_masked() {
        for (line, masked) in [
            ("encrypt a b \"my key\"", "encrypt a b <key>"),
            ("enc --input a --output b --key=abc123", "enc --input a --output b --key=<key>"),
            ("enc a b --key=\"abc 123\" -y", "enc a b --key=<key> -y"),
            ("enc a b --key é日 -y", "enc a b --key <key> -y"),
        ] {
            assert_eq!(mask(line, &p(line).secrets), masked);
        }
    }

    #[test]
    fn old_history_lines_still_parse() {
        for line in [
            "benchmark 2",
            "help",
            "help misc",
            "ascii-art",
            "h utility",
            "h mode",
            "alias mode",
            "m --terminal",
            "m --ui",
            "m --fullscreen --terminal",
            "clear",
            "m --small",
            "rsa",
            "benchmark",
            "prefer",
            "prefer --ui terminal --window maximize --cores 4",
            "benchmark 4",
            "info",
            "prefer --cores 10",
            "info --cfg",
            "info --v",
            "echo Hello, World!",
            "rsa --generate mykey",
            "rsa --setdir \"C:\\MyKeys\"",
            "rsa --set mykey.pem",
            "rsa --show",
            "tree --depth 2",
            "cwd",
            "cd ..",
            "exit",
            "sudo",
            "test a --b c",
        ] {
            p(line);
        }
    }

    #[test]
    fn options() {
        assert!(p("info --cfg").on("config"));
        assert!(p("info --v").on("version"));
        assert!(p("m --UI").on("gui"));
        assert!(p("decrypt a b -y").on("yes"));
        assert_eq!(p("prefer --window MAXIMIZE").text("window"), Some("maximize"));
        assert_eq!(p("say Hello,   \"World\"!").rest, "Hello,   \"World\"!");
        assert_eq!(p("test a --b c").extra["b"], Value::Text("c".into()));
    }

    #[test]
    fn mistakes() {
        for line in ["prefer --window huge", "prefer --cores many", "cwd --nope", "cd a b", "cwd --", "enc a --key"] {
            err(line);
        }
        assert!(err("encyrpt a b c").contains("\"encrypt\""));
    }
}
