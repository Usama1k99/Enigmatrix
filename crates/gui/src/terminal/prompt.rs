//! The input line: history recall, ghost text, Tab completion and reverse search.

use std::path::MAIN_SEPARATOR;

use super::completer;
use super::parser::KEY_PLACEHOLDER;
use crate::app::App;

#[derive(Default)]
pub struct Prompt {
    pub text: String,
    /// Byte offset of the cursor.
    pub cursor: usize,
    /// Set when code, not typing, moved the cursor: what to select, or where to put it.
    pub moved: Option<(usize, usize)>,
    /// What Tab would add, shown in grey.
    pub ghost: String,
    pub search: Option<Search>,
    cycle: Option<Cycle>,
}

#[derive(Default)]
pub struct Search {
    index: Option<usize>,
    pub found: Option<String>,
}

struct Cycle {
    head: String,
    tail: String,
    candidates: Vec<String>,
    index: usize,
    shown: (String, usize),
}

impl Prompt {
    fn set(&mut self, text: String, select: (usize, usize)) {
        self.text = text;
        self.cursor = select.1;
        self.moved = Some(select);
        self.ghost.clear();
    }

    /// Replace the line, selecting a `<key>` placeholder so typing fills it in.
    pub fn set_line(&mut self, line: String) {
        let select = line.find(KEY_PLACEHOLDER).map_or((line.len(), line.len()), |i| (i, i + KEY_PLACEHOLDER.len()));
        self.set(line, select);
    }

    pub fn insert(&mut self, text: &str) {
        let mut line = std::mem::take(&mut self.text);
        line.insert_str(self.cursor, text);
        let at = self.cursor + text.len();
        self.set(line, (at, at));
    }

    pub fn take(&mut self) -> String {
        let text = std::mem::take(&mut self.text);
        self.set(String::new(), (0, 0));
        text
    }

    pub fn ghost_visible(&self) -> bool {
        !self.ghost.is_empty() && self.search.is_none() && self.cursor == self.text.len()
    }

    pub fn accept_ghost(&mut self) {
        let line = format!("{}{}", self.text, self.ghost);
        self.set_line(line);
    }
}

/// Things the prompt does with the rest of the app.
impl App {
    /// After the user edits the line or moves in it.
    pub fn prompt_edited(&mut self, text_changed: bool) {
        let prompt = &mut self.prompt;
        if let Some(search) = &mut prompt.search {
            if text_changed {
                search.index = self.history.search(&prompt.text, None);
                search.found = search.index.map(|i| self.history.entries[i].clone());
            }
            return;
        }
        if text_changed {
            self.history.reset_cursor();
        }
        let at_end = prompt.cursor == prompt.text.len();
        prompt.ghost = at_end.then(|| self.history.suggest(&prompt.text)).flatten().unwrap_or_default().to_owned();
    }

    pub fn prompt_older(&mut self) {
        if let Some(line) = self.history.previous(&self.prompt.text) {
            self.prompt.set_line(line.to_owned());
        }
    }

    pub fn prompt_newer(&mut self) {
        self.prompt.set_line(self.history.next().to_owned());
    }

    pub fn search_start(&mut self) {
        self.prompt.take();
        self.prompt.search = Some(Search::default());
    }

    pub fn search_older(&mut self) {
        let Some(search) = &mut self.prompt.search else { return };
        if let Some(i) = self.history.search(&self.prompt.text, search.index) {
            *search = Search { index: Some(i), found: Some(self.history.entries[i].clone()) };
        }
    }

    pub fn search_end(&mut self, accept: bool) {
        let found = self.prompt.search.take().and_then(|s| s.found).filter(|_| accept);
        match found {
            Some(line) => self.prompt.set_line(line),
            None if accept => self.prompt_edited(false),
            None => drop(self.prompt.take()),
        }
    }

    /// Tab takes the grey preview if there is one; otherwise it completes the word.
    pub fn prompt_tab(&mut self) {
        if self.prompt.ghost_visible() {
            self.prompt.accept_ghost();
        } else {
            self.prompt_complete(false);
        }
    }

    /// One match is filled in. Several first fill what they share, then each
    /// further press shows the next one in place.
    pub fn prompt_complete(&mut self, backwards: bool) {
        if let Some(mut cycle) = self.prompt.cycle.take()
            && cycle.shown == (self.prompt.text.clone(), self.prompt.cursor)
        {
            let n = cycle.candidates.len();
            cycle.index = (cycle.index + if backwards { n - 1 } else { 1 }) % n;
            return self.show_candidate(cycle);
        }
        let (text, pos) = (self.prompt.text.clone(), self.prompt.cursor);
        let (start, candidates) = completer::complete(self, &text, pos);
        let replace = |with: &str| {
            let at = start + with.len();
            (format!("{}{with}{}", &text[..start], &text[pos..]), (at, at))
        };
        match candidates.as_slice() {
            [] => {}
            [only] => {
                let space = if only.ends_with(MAIN_SEPARATOR) { "" } else { " " };
                let (line, at) = replace(&(completer::quote(only) + space));
                self.prompt.set(line, at);
                self.prompt_edited(false);
            }
            several => {
                let shared = completer::common_prefix(several);
                if shared.len() > text[start..pos].trim_matches('"').len() {
                    // The quote stays open so typing or another Tab can finish the name.
                    let open = if shared.contains(' ') { "\"" } else { "" };
                    let (line, at) = replace(&format!("{open}{shared}"));
                    self.prompt.set(line, at);
                    self.prompt_edited(false);
                    return;
                }
                self.show_candidate(Cycle {
                    head: text[..start].into(),
                    tail: text[pos..].into(),
                    index: if backwards { several.len() - 1 } else { 0 },
                    candidates,
                    shown: Default::default(),
                });
            }
        }
    }

    fn show_candidate(&mut self, mut cycle: Cycle) {
        let word = completer::quote(&cycle.candidates[cycle.index]);
        let at = cycle.head.len() + word.len();
        let line = format!("{}{word}{}", cycle.head, cycle.tail);
        cycle.shown = (line.clone(), at);
        self.prompt.set(line, (at, at));
        self.prompt.cycle = Some(cycle);
    }
}
