//! What a command looks like. Help, aliases, parsing and completion all read
//! the table in `commands`.

use super::commands::COMMANDS;
use super::parser::Parsed;
use super::runner::CommandError;
use crate::app::App;

pub const CATEGORIES: [(&str, &str); 4] = [
    ("encryption", "Encrypt and decrypt files"),
    ("general", "Files, folders and the app itself"),
    ("utility", "Modes, preferences, RSA keys and benchmarks"),
    ("misc", "Small extras"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Text,
    Path,
    Int,
}

/// A positional argument. With `flag`, it can also be given as `--name value`.
#[derive(Clone, Copy)]
pub struct Arg {
    pub name: &'static str,
    pub required: bool,
    pub kind: Kind,
    pub flag: bool,
    /// Masked in the history.
    pub secret: bool,
    /// Takes every remaining word.
    pub rest: bool,
    pub choices: &'static [&'static str],
    pub help: &'static str,
}

impl Arg {
    pub const DEFAULT: Arg = Arg {
        name: "",
        required: false,
        kind: Kind::Text,
        flag: false,
        secret: false,
        rest: false,
        choices: &[],
        help: "",
    };

    pub fn display(&self) -> String {
        match self {
            Arg { rest: true, name, .. } => format!("[{name}…]"),
            Arg { required: true, name, .. } => format!("<{name}>"),
            Arg { name, .. } => format!("[{name}]"),
        }
    }
}

/// An option. Without `value` it's a switch and never takes the next word.
#[derive(Clone, Copy)]
pub struct Flag {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub value: Option<&'static str>,
    pub kind: Kind,
    pub choices: &'static [&'static str],
    pub help: &'static str,
}

impl Flag {
    pub const DEFAULT: Flag = Flag { name: "", aliases: &[], value: None, kind: Kind::Text, choices: &[], help: "" };

    pub const fn switch(name: &'static str, aliases: &'static [&'static str], help: &'static str) -> Flag {
        Flag { name, aliases, help, ..Flag::DEFAULT }
    }

    pub fn display(&self) -> String {
        self.value.map_or_else(|| format!("--{}", self.name), |v| format!("--{} <{v}>", self.name))
    }
}

pub struct Command {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub category: &'static str,
    pub summary: &'static str,
    pub args: &'static [Arg],
    pub flags: &'static [Flag],
    pub details: &'static str,
    pub examples: &'static [&'static str],
    pub hidden: bool,
    /// Gets the text after its name as typed.
    pub raw: bool,
    pub any_flags: bool,
    pub run: fn(&mut App, &Parsed) -> Result<(), CommandError>,
}

impl Command {
    pub const DEFAULT: Command = Command {
        name: "",
        aliases: &[],
        category: "",
        summary: "",
        args: &[],
        flags: &[],
        details: "",
        examples: &[],
        hidden: false,
        raw: false,
        any_flags: false,
        run: |_, _| Ok(()),
    };

    pub fn usage(&self) -> String {
        std::iter::once(self.name.to_owned()).chain(self.args.iter().map(Arg::display)).collect::<Vec<_>>().join(" ")
    }

    pub fn find_flag(&self, name: &str) -> Option<Flag> {
        let name = name.to_lowercase();
        let own = self.flags.iter().find(|f| f.name == name || f.aliases.contains(&name.as_str()));
        own.copied().or_else(|| {
            let arg = self.args.iter().find(|a| a.flag && a.name == name)?;
            Some(Flag { name: arg.name, value: Some(arg.name), kind: arg.kind, choices: arg.choices, ..Flag::DEFAULT })
        })
    }
}

pub fn find(name: &str) -> Option<&'static Command> {
    let name = name.to_lowercase();
    COMMANDS.iter().find(|c| c.name == name || c.aliases.contains(&name.as_str()))
}

pub fn visible() -> impl Iterator<Item = &'static Command> {
    COMMANDS.iter().filter(|c| !c.hidden)
}

pub fn in_category(category: &str) -> impl Iterator<Item = &'static Command> {
    visible().filter(move |c| c.category == category)
}

/// Every name and alias, sorted.
pub fn names() -> Vec<&'static str> {
    let mut names: Vec<_> = visible().flat_map(|c| std::iter::once(c.name).chain(c.aliases.iter().copied())).collect();
    names.sort_unstable();
    names
}

/// The command most like a misspelt name.
pub fn suggest(name: &str) -> Option<&'static str> {
    let name = name.to_lowercase();
    let score = |other: &str| similarity(&name, other);
    let best = names().into_iter().max_by(|a, b| score(a).total_cmp(&score(b)))?;
    (score(best) >= 0.6).then(|| find(best).unwrap().name)
}

/// How alike two words are, 0 to 1: twice the characters in common runs over the total.
fn similarity(a: &str, b: &str) -> f64 {
    fn common(a: &[char], b: &[char]) -> usize {
        let mut best = (0, 0, 0);
        for i in 0..a.len() {
            for j in 0..b.len() {
                let run = a[i..].iter().zip(&b[j..]).take_while(|(x, y)| x == y).count();
                if run > best.0 {
                    best = (run, i, j);
                }
            }
        }
        match best {
            (0, ..) => 0,
            (n, i, j) => n + common(&a[..i], &b[..j]) + common(&a[i + n..], &b[j + n..]),
        }
    }
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().take(40).collect(), b.chars().collect());
    2.0 * common(&a, &b) as f64 / (a.len() + b.len()).max(1) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_old_command_and_alias_exists() {
        for name in "help h aliases alias encrypt enc decrypt dec clear cls cwd getcwd pwd cd tree ascii-art ascii \
                     art mode m rsa-key rsa set-preference preference prefer benchmark benchm bmark bm info showinfo \
                     getinfo run-as-admin admin sudo test testing exit close echo print say # history motion"
            .split_whitespace()
        {
            assert!(find(name).is_some(), "{name}");
        }
    }

    #[test]
    fn the_table_is_complete() {
        let mut seen = std::collections::HashSet::new();
        for c in COMMANDS {
            assert!(!c.summary.is_empty(), "{}", c.name);
            assert!(CATEGORIES.iter().any(|(name, _)| *name == c.category), "{}", c.name);
            for name in std::iter::once(&c.name).chain(c.aliases) {
                assert!(seen.insert(name), "{name} is there twice");
            }
        }
    }

    #[test]
    fn suggestions() {
        assert_eq!(suggest("encyrpt"), Some("encrypt"));
        assert_eq!(suggest("benchmrk"), Some("benchmark"));
        assert_eq!(suggest("zzzz"), None);
    }
}
