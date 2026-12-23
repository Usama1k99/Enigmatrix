//! Command history with prefix recall, suggestions and reverse search.

pub const LIMIT: usize = 100;

pub struct History {
    pub entries: Vec<String>,
    /// Set when there's something new to save.
    pub changed: bool,
    /// Lines that may hold a key: there to recall and fix, never saved.
    private: Vec<String>,
    cursor: usize,
    prefix: String,
}

impl History {
    pub fn new(entries: Vec<String>) -> Self {
        History { cursor: entries.len(), entries, changed: false, private: vec![], prefix: String::new() }
    }

    pub fn add(&mut self, line: &str) {
        let line = line.trim();
        if !line.is_empty() && self.entries.last().is_none_or(|last| last != line) {
            self.entries.push(line.to_owned());
            if self.entries.len() > LIMIT {
                self.entries.remove(0);
            }
            self.changed = true;
        }
        self.reset_cursor();
    }

    pub fn add_private(&mut self, line: &str) {
        self.private.push(line.trim().to_owned());
        self.add(line);
    }

    pub fn to_save(&self) -> Vec<String> {
        self.entries.iter().filter(|e| !self.private.contains(e)).cloned().collect()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.changed = true;
        self.reset_cursor();
    }

    pub fn reset_cursor(&mut self) {
        self.cursor = self.entries.len();
        self.prefix.clear();
    }

    /// An older entry. What was typed before the first press filters by prefix.
    pub fn previous(&mut self, current: &str) -> Option<&str> {
        if self.cursor == self.entries.len() {
            self.prefix = current.to_owned();
        }
        let found = self.entries[..self.cursor].iter().rposition(|e| e.starts_with(&self.prefix) && e != current)?;
        self.cursor = found;
        Some(&self.entries[found])
    }

    /// A newer entry, or what was typed to begin with.
    pub fn next(&mut self) -> &str {
        let from = (self.cursor + 1).min(self.entries.len());
        match self.entries[from..].iter().position(|e| e.starts_with(&self.prefix)) {
            Some(i) => {
                self.cursor = from + i;
                &self.entries[self.cursor]
            }
            None => {
                self.cursor = self.entries.len();
                &self.prefix
            }
        }
    }

    /// The rest of the newest entry that starts with `prefix`.
    pub fn suggest(&self, prefix: &str) -> Option<&str> {
        if prefix.is_empty() {
            return None;
        }
        self.entries.iter().rev().find_map(|e| e.strip_prefix(prefix).filter(|rest| !rest.is_empty()))
    }

    /// The newest entry containing `needle`, older than entry `before`.
    pub fn search(&self, needle: &str, before: Option<usize>) -> Option<usize> {
        let needle = needle.to_lowercase();
        let end = before.unwrap_or(self.entries.len());
        self.entries[..end].iter().rposition(|e| !needle.is_empty() && e.to_lowercase().contains(&needle))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedupe_limit_prefix() {
        let mut h = History::new(vec![]);
        for line in ["encrypt a", "encrypt a", "cwd", "enc b", "tree"] {
            h.add(line);
        }
        assert_eq!(h.entries, ["encrypt a", "cwd", "enc b", "tree"]);
        assert_eq!(h.previous("enc"), Some("enc b"));
        assert_eq!(h.previous("enc b"), Some("encrypt a"));
        assert_eq!(h.previous("encrypt a"), None);
        assert_eq!(h.next(), "enc b");
        assert_eq!(h.next(), "enc");
        for i in 0..2 * LIMIT {
            h.add(&i.to_string());
        }
        assert_eq!((h.entries.len(), h.entries[0].as_str()), (LIMIT, "100"));
    }

    #[test]
    fn suggest_and_search() {
        let h = History::new(["cd ..", "encrypt a b <key>", "cwd"].map(String::from).to_vec());
        assert_eq!(h.suggest("en"), Some("crypt a b <key>"));
        assert_eq!(h.suggest("cwd"), None);
        assert_eq!(h.search("CRYPT", None), Some(1));
        assert_eq!(h.search("c", Some(1)), Some(0));
    }
}
