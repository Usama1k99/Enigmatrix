//! What the terminal shows: finished lines, plus a queue of text still being typed out.

use std::collections::VecDeque;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Style {
    Plain,
    Muted,
    Dim,
    Prompt,
    Amber,
    Error,
    Success,
    Path,
    Head,
}

#[derive(Clone, Default)]
pub struct Line {
    pub text: String,
    /// Style of each stretch, with the byte where it ends.
    pub styles: Vec<(usize, Style)>,
    /// A picture: cut off where it doesn't fit, not wrapped.
    pub art: bool,
    live: Option<LiveId>,
}

/// A line that can be rewritten in place.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct LiveId(u64);

enum Item {
    Line(Line),
    /// Characters per second.
    Typed(Line, f32),
    Mark,
    Clear,
}

/// Longer output appears at once.
const TYPE_LIMIT: usize = 2500;

#[derive(Default)]
pub struct Screen {
    pub lines: Vec<Line>,
    /// Where the newest command's output starts.
    pub marker: Option<usize>,
    pub typing_effect: bool,
    /// Stays in view below the lines, wherever they are scrolled to.
    pub pinned: Option<String>,
    /// The first line that changed since the view last looked. New lines don't count.
    pub changed_from: Option<usize>,
    queue: VecDeque<Item>,
    /// How many characters of the queue's first line are on screen, if it's started.
    typed: Option<f32>,
    mark_next: bool,
    next_live: u64,
}

impl Screen {
    pub fn line(&mut self, text: impl AsRef<str>, style: Style) {
        for line in text.as_ref().split('\n') {
            self.spans(&[(line, style)]);
        }
    }

    pub fn plain(&mut self, text: impl AsRef<str>) {
        self.line(text, Style::Plain);
    }
    pub fn muted(&mut self, text: impl AsRef<str>) {
        self.line(text, Style::Muted);
    }
    pub fn error(&mut self, text: impl AsRef<str>) {
        self.line(text, Style::Error);
    }
    pub fn success(&mut self, text: impl AsRef<str>) {
        self.line(text, Style::Success);
    }

    /// One line in several styles.
    pub fn spans(&mut self, spans: &[(&str, Style)]) {
        self.push(Item::Line(build(spans)));
    }

    pub fn typed(&mut self, text: &str, style: Style, speed: f32) {
        let typed = self.typing_effect && text.len() <= TYPE_LIMIT;
        for line in text.split('\n') {
            let line = build(&[(line, style)]);
            self.push(if typed { Item::Typed(line, speed) } else { Item::Line(line) });
        }
    }

    pub fn art(&mut self, text: &str, style: Style, speed: f32) {
        for line in text.split('\n') {
            let line = Line { art: true, ..build(&[(line, style)]) };
            self.push(if self.typing_effect { Item::Typed(line, speed) } else { Item::Line(line) });
        }
    }

    /// Aligned names and values.
    pub fn table<K: AsRef<str>, V: AsRef<str>>(&mut self, rows: &[(K, V)], indent: usize) {
        let width = rows.iter().map(|(k, _)| k.as_ref().chars().count()).max().unwrap_or(0) + 3;
        for (key, value) in rows {
            let key = format!("{:indent$}{:width$}", "", key.as_ref());
            self.spans(&[(&key, Style::Muted), (value.as_ref(), Style::Plain)]);
        }
    }

    /// A line `set_live` can rewrite. It's cut off, not wrapped, so it stays one row.
    pub fn live(&mut self, text: &str, style: Style) -> LiveId {
        self.next_live += 1;
        let id = LiveId(self.next_live);
        self.push(Item::Line(Line { live: Some(id), art: true, ..build(&[(text, style)]) }));
        id
    }

    /// False if it's gone, as the screen was cleared.
    pub fn set_live(&mut self, id: LiveId, text: &str, style: Style) -> bool {
        let new = Line { live: Some(id), art: true, ..build(&[(text, style)]) };
        if let Some(i) = self.lines.iter().rposition(|l| l.live == Some(id)) {
            self.lines[i] = new;
            self.changed(i);
            return true;
        }
        for item in &mut self.queue {
            if let Item::Line(line) = item
                && line.live == Some(id)
            {
                *line = new;
                return true;
            }
        }
        false
    }

    fn changed(&mut self, line: usize) {
        self.changed_from = Some(self.changed_from.map_or(line, |from| from.min(line)));
    }

    /// The next line starts a new section, drawn apart from what's above it.
    pub fn mark(&mut self) {
        self.push(Item::Mark);
    }

    pub fn clear(&mut self) {
        self.queue.clear();
        self.typed = None;
        self.push(Item::Clear);
    }

    pub fn typing(&self) -> bool {
        !self.queue.is_empty()
    }

    /// Finish typing at once.
    pub fn skip(&mut self) {
        self.advance(f32::INFINITY);
    }

    fn push(&mut self, item: Item) {
        self.queue.push_back(item);
        self.advance(0.0);
    }

    /// Show what `seconds` of typing adds.
    pub fn advance(&mut self, mut seconds: f32) {
        while let Some(item) = self.queue.front_mut() {
            match item {
                Item::Clear => {
                    self.lines.clear();
                    self.marker = None;
                    self.changed(0);
                }
                Item::Mark => self.mark_next = true,
                Item::Line(line) => {
                    let line = std::mem::take(line);
                    self.start_line(line);
                }
                Item::Typed(line, speed) => {
                    let before = self.typed.unwrap_or(0.0);
                    let after = before + seconds * *speed;
                    let end = line.text.char_indices().nth(after as usize).map(|(i, _)| i);
                    let shown = Line { text: line.text[..end.unwrap_or(line.text.len())].to_owned(), ..line.clone() };
                    seconds = (seconds - (line.text.chars().count() as f32 - before) / *speed).max(0.0);
                    if self.typed.is_none() {
                        self.start_line(shown);
                    } else if let Some(last) = self.lines.len().checked_sub(1) {
                        self.lines[last] = shown;
                        self.changed(last);
                    }
                    self.typed = end.map(|_| after);
                    if end.is_some() {
                        return;
                    }
                }
            }
            self.queue.pop_front();
        }
    }

    fn start_line(&mut self, line: Line) {
        if std::mem::take(&mut self.mark_next) {
            self.marker = Some(self.lines.len());
        }
        self.lines.push(line);
    }

    #[cfg(test)]
    pub fn text(&self) -> String {
        self.lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n")
    }
}

fn build(spans: &[(&str, Style)]) -> Line {
    let mut line = Line::default();
    for (text, style) in spans.iter().filter(|(text, _)| !text.is_empty()) {
        line.text.push_str(text);
        line.styles.push((line.text.len(), *style));
    }
    line
}

/// `[██████······]  42%`
pub fn progress_bar(done: u64, total: u64) -> String {
    const WIDTH: usize = 24;
    let share = if total == 0 { 0.0 } else { (done as f64 / total as f64).min(1.0) };
    let full = (share * WIDTH as f64).round() as usize;
    format!("[{}{}]  {:>3}%", "█".repeat(full), "·".repeat(WIDTH - full), (share * 100.0).round())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_keeps_order_and_time() {
        let mut s = Screen { typing_effect: true, ..Default::default() };
        s.typed("héllo\nworld", Style::Plain, 10.0);
        s.plain("after");
        assert_eq!(s.text(), "");
        s.advance(0.2);
        assert_eq!(s.text(), "hé");
        s.advance(0.55);
        assert_eq!(s.text(), "héllo\nwo");
        s.skip();
        assert_eq!(s.text(), "héllo\nworld\nafter");
        assert!(!s.typing());
    }

    #[test]
    fn live_lines_marks_and_clear() {
        let mut s = Screen::default();
        s.plain("a");
        s.mark();
        let id = s.live("0%", Style::Muted);
        s.plain("b");
        s.set_live(id, "50%", Style::Muted);
        assert_eq!((s.text().as_str(), s.marker), ("a\n50%\nb", Some(1)));
        s.clear();
        s.set_live(id, "100%", Style::Muted);
        assert_eq!((s.text().as_str(), s.marker), ("", None));
        assert_eq!(progress_bar(5, 12), format!("[{}{}]   42%", "█".repeat(10), "·".repeat(14)));
    }
}
