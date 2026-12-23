//! Running what's typed: comments, arithmetic, commands, and answers to questions.
//! Lines typed while a job runs wait their turn.

use super::parser::{self, parse};
use super::screen::Style;
use super::{calc, commands, registry};
use crate::app::App;
use crate::services::Problem;

#[derive(Debug)]
pub struct CommandError {
    pub message: String,
    pub usage: Option<String>,
}

impl CommandError {
    pub fn new(message: impl Into<String>) -> Self {
        CommandError { message: message.into(), usage: None }
    }
    pub fn usage(message: impl Into<String>, usage: &str) -> Self {
        CommandError { message: message.into(), usage: Some(usage.into()) }
    }
}

impl From<Problem> for CommandError {
    fn from(problem: Problem) -> Self {
        CommandError::new(problem.message)
    }
}

const ARROW: &str = "›";

impl App {
    pub fn prompt_label(&self) -> &'static str {
        if self.prompt.search.is_some() {
            "search ›"
        } else if self.question.is_some() {
            "y/n ›"
        } else {
            ARROW
        }
    }

    /// A line the user entered.
    pub fn submit(&mut self, line: &str) {
        if self.question.is_some() {
            self.answer(line);
        } else if self.job.is_some() {
            if !line.trim().is_empty() {
                let shown = match parse(line) {
                    Ok(parsed) => parser::mask(line, &parsed.secrets),
                    Err(_) => line.split_whitespace().next().unwrap_or_default().to_owned(),
                };
                self.screen.muted(format!("Queued: {}", shown.trim()));
                self.queue.push_back((line.to_owned(), true));
            }
        } else {
            self.execute(line, true);
        }
    }

    /// Run a line once whatever is running has finished.
    pub fn run_later(&mut self, line: String) {
        self.queue.push_back((line, false));
    }

    /// Ask before going on; anything but yes drops `then`.
    pub fn ask(&mut self, question: &str, then: impl FnOnce(&mut App) + 'static) {
        self.screen.spans(&[(question, Style::Plain), (" (y/n)", Style::Amber)]);
        self.question = Some(Box::new(then));
    }

    fn answer(&mut self, line: &str) {
        let line = line.trim();
        self.screen.spans(&[("y/n › ", Style::Prompt), (line, Style::Plain)]);
        match line.to_lowercase().as_str() {
            "y" | "yes" => {
                if let Some(then) = self.question.take() {
                    then(self);
                }
            }
            "n" | "no" | "" => {
                self.question = None;
                self.screen.muted("Operation cancelled.");
            }
            _ => self.screen.muted("Type y to continue or n to cancel."),
        }
    }

    pub fn cancel_question(&mut self) {
        if self.question.is_some() {
            self.answer("n");
        }
    }

    pub(crate) fn run_queued(&mut self) {
        while self.question.is_none() && self.job.is_none() {
            let Some((line, record)) = self.queue.pop_front() else { return };
            self.execute(&line, record);
        }
    }

    fn execute(&mut self, line: &str, record: bool) {
        let line = line.trim();
        self.screen.mark();
        let show = |app: &mut App, line: &str, style| {
            app.screen.spans(&[("› ", Style::Prompt), (line, style)]);
            if record {
                app.history.add(line);
            }
        };
        if line.is_empty() {
            return show(self, line, Style::Plain);
        }
        if line.starts_with('#') {
            return show(self, line, Style::Dim);
        }
        match calc::evaluate(line) {
            Ok(None) => {}
            Ok(Some(value)) => {
                show(self, line, Style::Plain);
                return self.screen.line(value, Style::Amber);
            }
            Err(why) => {
                show(self, line, Style::Plain);
                return self.screen.error(format!("Error: {why}"));
            }
        }
        let parsed = match parse(line) {
            Ok(parsed) => parsed,
            Err(e) => {
                if record && may_hold_key(line) {
                    self.history.add_private(line);
                }
                show(self, line, Style::Plain);
                return self.explain(e);
            }
        };
        show(self, &parser::mask(line, &parsed.secrets), Style::Plain);
        let command = parsed.command;
        let missing = parsed.missing();
        if !missing.is_empty() {
            self.screen.error(format!("{}: missing {}", command.name, missing.join(", ")));
            self.screen.muted(format!("usage: {}", command.usage()));
            self.screen.muted(format!("Type \"help {}\" for details.", command.name));
            return;
        }
        if let Err(e) = (command.run)(self, &parsed) {
            self.explain(e);
        }
    }

    fn explain(&mut self, e: CommandError) {
        self.screen.error(e.message);
        if let Some(usage) = e.usage {
            self.screen.muted(usage);
        }
    }

    pub fn show_banner(&mut self, speed: f32, welcome: bool) {
        self.screen.art(commands::BANNER.trim_end_matches('\n'), Style::Plain, speed * 4.0);
        if welcome {
            self.screen.plain("");
            let line = "Welcome to Enigmatrix. Type help to see what it can do.";
            self.screen.typed(line, Style::Plain, speed * 0.75);
        }
    }
}

/// Whether a line that didn't parse looks like it could have a key in it.
fn may_hold_key(line: &str) -> bool {
    let name = line.split_whitespace().next().unwrap_or_default();
    let command = registry::find(name).or_else(|| registry::find(registry::suggest(name)?));
    command.is_some_and(|c| c.args.iter().any(|a| a.secret))
}
