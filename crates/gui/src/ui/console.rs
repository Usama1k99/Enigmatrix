//! The terminal's glass: scrolling output and the prompt under it.
//!
//! Only the rows in view are laid out, so length costs nothing.

use std::ops::Range;

use eframe::egui::text::{CCursor, CCursorRange, LayoutJob, TextFormat};
use eframe::egui::{
    self, EventFilter, Id, Key, Modifiers, Rect, Role, ScrollArea, Sense, TextEdit, Ui, UiBuilder, WidgetInfo, pos2,
    vec2,
};
use unicode_width::UnicodeWidthChar;

use super::theme::{self, CRT_BRIGHT, CRT_DIM, CRT_GLASS, CRT_MUTED, CRT_SELECTION, CRT_TEXT, alpha};
use super::widgets::{Ux, dashed, lit_rim};
use crate::app::App;
use crate::terminal::screen::{Line, Screen};

const FONT: f32 = 14.0;
const PROMPT_FONT: f32 = 15.0;

pub fn prompt_id() -> Id {
    Id::unique("prompt")
}

/// A place in the output: line, then byte in it.
type Place = (usize, usize);

#[derive(Default)]
struct Rows {
    columns: usize,
    rows: Vec<(usize, Range<usize>)>,
    /// The first row of each line.
    starts: Vec<usize>,
}

impl Rows {
    fn update(&mut self, screen: &mut Screen, columns: usize) {
        let mut from = screen.changed_from.take().unwrap_or(usize::MAX).min(self.starts.len());
        if columns != self.columns {
            self.columns = columns;
            from = 0;
        }
        if let Some(row) = self.starts.get(from) {
            self.rows.truncate(*row);
            self.starts.truncate(from);
        }
        for (i, line) in screen.lines.iter().enumerate().skip(from) {
            self.starts.push(self.rows.len());
            if line.art {
                self.rows.push((i, 0..line.text.len()));
            } else {
                self.rows.extend(wrap(&line.text, columns).into_iter().map(|range| (i, range)));
            }
        }
    }
}

/// Break at the last space that fits, or anywhere in a longer word.
fn wrap(text: &str, columns: usize) -> Vec<Range<usize>> {
    let mut rows = Vec::new();
    let (mut start, mut width, mut space) = (0, 0, None);
    for (i, c) in text.char_indices() {
        let wide = c.width().unwrap_or(0);
        if width + wide > columns && i > start {
            let end = space.filter(|s| *s > start).unwrap_or(i);
            rows.push(start..end);
            start = end;
            width = text[start..i].chars().map(|c| c.width().unwrap_or(0)).sum();
            space = None;
        }
        width += wide;
        if c == ' ' {
            space = Some(i + 1);
        }
    }
    rows.push(start..text.len());
    rows
}

#[derive(Default)]
pub struct Console {
    rows: Rows,
    selected: Option<(Place, Place)>,
    /// Where to scroll: a step in views, or an end.
    scroll: Option<Scroll>,
}

#[derive(Clone, Copy)]
enum Scroll {
    Pages(f32),
    Top,
    Bottom,
}

impl Console {
    pub fn show(&mut self, ui: &mut Ui, rect: Rect, app: &mut App, ux: &Ux) {
        let split = rect.bottom() - 66.0;
        self.prompt(ui, Rect::from_min_max(pos2(rect.left(), split + 10.0), rect.max), app, ux);
        self.output(ui, Rect::from_min_max(rect.min, pos2(rect.right(), split)), app, ux);
    }

    fn output(&mut self, ui: &mut Ui, rect: Rect, app: &mut App, ux: &Ux) {
        let body = rect.shrink(2.0);
        ux.well(ui.painter(), body, 16.0, 2, CRT_GLASS);
        let mut view = Rect::from_min_max(rect.min + vec2(22.0, 18.0), rect.max - vec2(10.0, 14.0));
        if let Some(pinned) = &app.screen.pinned {
            view.max.y -= PINNED;
            pin(ui, Rect::from_min_max(pos2(body.left() + 3.0, view.bottom()), body.max - vec2(3.0, 3.0)), pinned);
        }
        let mut inside = ui.new_child(UiBuilder::new().id_salt("console").max_rect(view));
        let ui = &mut inside;
        ui.visuals_mut().widgets.inactive.fg_stroke.color = CRT_DIM;
        ui.visuals_mut().widgets.hovered.fg_stroke.color = CRT_MUTED;
        ui.visuals_mut().widgets.active.fg_stroke.color = CRT_MUTED;
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);

        let font = theme::mono(FONT);
        let (cell, height) = ui.ctx().fonts_mut(|f| (f.glyph_width(&font, '0'), f.row_height(&font).ceil()));
        let columns = ((view.width() - 30.0) / cell).max(8.0) as usize;
        self.rows.update(&mut app.screen, columns);
        let rows = &self.rows;

        let mut area = ScrollArea::vertical()
            .id_salt("output")
            .auto_shrink(false)
            .animated(false)
            .stick_to_bottom(true)
            .scroll_source(egui::scroll_area::ScrollSource::SCROLL_BAR | egui::scroll_area::ScrollSource::MOUSE_WHEEL);
        let total = rows.rows.len() as f32 * height + 20.0;
        let bottom = (total - view.height()).max(0.0);
        let area_id = ui.make_persistent_id("output offset");
        let now: f32 = ui.data(|d| d.get_temp(area_id)).unwrap_or(0.0);
        if let Some(scroll) = self.scroll.take() {
            area = area.vertical_scroll_offset(match scroll {
                Scroll::Pages(n) => (now + n * view.height()).clamp(0.0, bottom),
                Scroll::Top => 0.0,
                Scroll::Bottom => bottom,
            });
        }
        let selected = &mut self.selected;
        let out = area.show_viewport(ui, |ui, visible| {
            ui.set_height(total);
            let origin = ui.max_rect().min + vec2(10.0, 10.0);
            let first = ((visible.top() - 10.0) / height).floor().max(0.0) as usize;
            let last = (((visible.bottom() - 10.0) / height).ceil().max(0.0) as usize).min(rows.rows.len());
            let shown = first.min(last)..last;

            let whole = Rect::from_min_size(ui.max_rect().min, vec2(ui.available_width(), total.max(view.height())));
            let response = ui.interact(whole, Id::unique("glass"), Sense::click_and_drag());
            let response = response.on_hover_cursor(egui::CursorIcon::Text);
            response.widget_info(|| {
                let tail = app.screen.lines.iter().rev().take(20).rev().map(|l| l.text.as_str());
                let tail = tail.chain(app.screen.pinned.as_deref());
                WidgetInfo::labeled(Role::Label, true, tail.collect::<Vec<_>>().join("\n"))
            });
            let layout = |(line, range): &(usize, Range<usize>)| {
                ui.painter().layout_job(job(&app.screen.lines[*line], range.clone(), &font))
            };
            let place_at = |p: egui::Pos2| -> Option<Place> {
                let row = ((p.y - origin.y) / height).floor().max(0.0) as usize;
                let (line, range) = rows.rows.get(row.min(rows.rows.len().checked_sub(1)?))?;
                let at = layout(&(*line, range.clone())).cursor_from_pos(vec2(p.x - origin.x, 1.0)).index.0;
                let text = &app.screen.lines[*line].text[range.clone()];
                Some((*line, range.start + text.char_indices().nth(at).map_or(text.len(), |(i, _)| i)))
            };
            if response.drag_started()
                && let Some(from) = ui.input(|i| i.pointer.press_origin()).and_then(place_at)
            {
                *selected = Some((from, from));
            }
            if response.dragged()
                && let (Some((_, to)), Some(p)) = (selected.as_mut(), response.interact_pointer_pos())
            {
                *to = place_at(p).unwrap_or(*to);
                let beyond = (view.top() - p.y).max(0.0) - (p.y - view.bottom()).max(0.0);
                if beyond != 0.0 {
                    ui.scroll_with_delta(vec2(0.0, beyond));
                    ui.ctx().request_repaint();
                }
            }
            if response.double_clicked() {
                *selected = response.interact_pointer_pos().and_then(place_at).map(|at| word_at(&app.screen, at));
            } else if response.clicked() {
                *selected = None;
                ui.memory_mut(|m| m.request_focus(prompt_id()));
            }
            response.context_menu(|ui| {
                ui.spacing_mut().button_padding = vec2(12.0, 6.0);
                if ui.add_enabled(selected.is_some(), egui::Button::new("Copy")).clicked() {
                    ui.ctx().copy_text(selection_text(&app.screen, *selected));
                    ui.close();
                }
                if ui.button("Select all").clicked() {
                    let last = app.screen.lines.len().saturating_sub(1);
                    *selected = Some(((0, 0), (last, app.screen.lines.get(last).map_or(0, |l| l.text.len()))));
                    ui.close();
                }
            });

            let painter = &ui.painter().with_clip_rect(ui.clip_rect().intersect(view.expand(2.0)));
            let (from, to) = ordered(*selected).unwrap_or(((usize::MAX, 0), (0, 0)));
            for row in shown {
                let (line, range) = &rows.rows[row];
                let galley = layout(&rows.rows[row]);
                let at = origin + vec2(0.0, row as f32 * height);
                if from < (*line, range.end.max(range.start + 1)) && to > (*line, range.start) {
                    let text = &app.screen.lines[*line].text;
                    let x = |byte: usize| {
                        let index = text[range.start..byte.clamp(range.start, range.end)].chars().count();
                        galley.pos_from_cursor(CCursor::new(index)).min.x
                    };
                    let left = if from.0 == *line { x(from.1) } else { 0.0 };
                    let right = if to.0 == *line { x(to.1) } else { x(range.end) + cell / 2.0 };
                    let mark = Rect::from_min_size(at + vec2(left, 0.0), vec2(right - left, height));
                    painter.rect_filled(mark, 0.0, CRT_SELECTION);
                }
                painter.galley(at, galley, CRT_TEXT);
            }

            // What the latest command printed stands apart from what came before.
            if let Some(start) = app.screen.marker.and_then(|m| rows.starts.get(m)) {
                let top = origin.y + *start as f32 * height;
                if *start > 0 {
                    let line = alpha(CRT_DIM, 0.9);
                    dashed(painter, pos2(origin.x - 6.0, top - 2.0), pos2(view.right() - 16.0, top - 2.0), line);
                }
                let busy = app.busy();
                let end = if busy { ui.clip_rect().bottom() } else { origin.y + rows.rows.len() as f32 * height };
                let bar = Rect::from_min_max(pos2(origin.x - 9.0, top), pos2(origin.x - 6.0, end.max(top)));
                painter.rect_filled(bar, 0.0, alpha(CRT_TEXT, if busy { 0.75 } else { 0.35 }));
            }
        });
        if ui.input(|i| i.pointer.any_click()) {
            app.screen.skip();
        }
        ui.data_mut(|d| d.insert_temp(area_id, out.state.clamped_offset().y));
        scanlines(ui.painter(), view);
    }

    fn prompt(&mut self, ui: &mut Ui, rect: Rect, app: &mut App, ux: &Ux) {
        let body = rect.shrink(4.0);
        ux.well(ui.painter(), body, 12.0, 1, CRT_GLASS);
        let hovering_file = ui.input(|i| !i.raw.hovered_files.is_empty());
        lit_rim(ui.painter(), body, 12.0, CRT_TEXT, ux.anim(ui.ctx(), prompt_id().with("lit"), hovering_file, 160.0));

        let focused = ui.memory(|m| m.has_focus(prompt_id()));
        if focused {
            self.keys(ui, app);
        }
        let searching = app.prompt.search.is_some();
        let label_color = if searching { CRT_MUTED } else { CRT_TEXT };
        let painter = ui.painter();
        let label = painter.layout_no_wrap(app.prompt_label().into(), theme::mono(PROMPT_FONT), label_color);
        let middle = body.center().y;
        let mut left = body.left() + 16.0;
        painter.galley(pos2(left, middle - label.size().y / 2.0), label.clone(), label_color);
        left += label.size().x + 10.0;
        let (state, hint) = if let Some(running) = &app.job {
            let cancel = if running.job.tracked { "  Ctrl+C cancels" } else { "" };
            (format!("{}…{cancel}", running.job.label), "Type to queue the next command")
        } else if app.question.is_some() {
            ("Enter = no".to_owned(), "y or n")
        } else {
            (String::new(), "Type a command. Tab completes, ↑ recalls, help lists them all")
        };
        let state = super::widgets::elided(painter, &state, theme::text(12.0), CRT_MUTED, body.width() * 0.4);
        let right = body.right() - 16.0 - state.size().x;
        painter.galley(pos2(right, middle - state.size().y / 2.0), state, CRT_MUTED);

        let field = Rect::from_min_max(pos2(left, body.top()), pos2(right - 10.0, body.bottom()));
        let mut inside = ui.new_child(UiBuilder::new().max_rect(field));
        inside.visuals_mut().selection.bg_fill = CRT_SELECTION;
        inside.visuals_mut().selection.stroke.color = CRT_BRIGHT;
        inside.visuals_mut().text_cursor.stroke.color = CRT_TEXT;
        if let Some((from, to)) = app.prompt.moved.take() {
            let index = |byte: usize| CCursor::new(app.prompt.text[..byte].chars().count());
            let mut state = TextEdit::load_state(ui.ctx(), prompt_id()).unwrap_or_default();
            state.cursor.set_char_range(Some(CCursorRange::two(index(from), index(to))));
            state.store(ui.ctx(), prompt_id());
        }
        let font = theme::mono(PROMPT_FONT);
        // Every key here has a use, so none may move the focus away.
        let all = EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true };
        let out = TextEdit::singleline(&mut app.prompt.text)
            .id(prompt_id())
            .font(font.clone())
            .text_color(CRT_TEXT)
            .frame(egui::Frame::NONE)
            .margin(0.0)
            .desired_width(field.width())
            .min_size(field.size())
            .align(egui::Align2::LEFT_CENTER)
            .event_filter(all)
            .show(&mut inside);
        out.response.response.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "Terminal command"));
        let changed = out.response.response.changed();
        let cursor = out.cursor_range.map(|r| r.primary.index.0);
        if let Some(cursor) = cursor {
            let text = &app.prompt.text;
            let byte = text.char_indices().nth(cursor).map_or(text.len(), |(i, _)| i);
            if changed || byte != app.prompt.cursor {
                app.prompt.cursor = byte;
                app.prompt_edited(changed);
            }
        }
        if changed && app.screen.typing() {
            app.screen.skip();
        }

        let after = match &app.prompt.search {
            Some(search) => Some(match &search.found {
                Some(found) => format!("   ↳ {found}"),
                None if app.prompt.text.is_empty() => "   type to search history".into(),
                None => "   ↳ no match".into(),
            }),
            None if app.prompt.text.is_empty() => Some(hint.to_owned()),
            None => (app.prompt.ghost_visible() && focused).then(|| app.prompt.ghost.clone()),
        };
        if let Some(after) = after {
            let end = out.galley.size().x;
            let faint = theme::mix(CRT_DIM, CRT_MUTED, 0.35);
            let galley = inside.painter().layout_no_wrap(after, font, faint);
            let clipped = inside.painter().with_clip_rect(field);
            let x = if app.prompt.text.is_empty() { 0.0 } else { end };
            clipped.galley(pos2(out.galley_pos.x + x, middle - galley.size().y / 2.0), galley, faint);
        }
        let focus = ux.anim(ui.ctx(), prompt_id().with("focus"), focused, 120.0);
        super::relief::focus_ring(ui.painter(), body, 12.0, alpha(CRT_TEXT, 0.95 * focus));
    }

    fn keys(&mut self, ui: &mut Ui, app: &mut App) {
        let key = |modifiers: Modifiers, key: Key| ui.input_mut(|i| i.consume_key(modifiers, key));
        let ctrl = Modifiers::COMMAND;
        let enter = key(Modifiers::NONE, Key::Enter);
        let escape = key(Modifiers::NONE, Key::Escape);
        if app.screen.typing() && (enter || escape) {
            return app.screen.skip();
        }
        let tab_back = key(Modifiers::SHIFT, Key::Tab);
        let tab = key(Modifiers::NONE, Key::Tab);
        if app.prompt.search.is_some() {
            if enter || tab || key(Modifiers::NONE, Key::ArrowRight) {
                app.search_end(true);
            } else if escape || key(ctrl, Key::G) {
                app.search_end(false);
            } else if key(ctrl, Key::R) {
                app.search_older();
            }
            return;
        }
        if enter {
            let line = app.prompt.take();
            app.submit(&line);
            self.scroll = Some(Scroll::Bottom);
            self.selected = None;
        }
        if escape {
            app.cancel_question();
            app.prompt.take();
            app.history.reset_cursor();
        }
        if tab_back {
            app.prompt_complete(true);
        } else if tab {
            app.prompt_tab();
        }
        if app.prompt.ghost_visible() && key(Modifiers::NONE, Key::ArrowRight) {
            app.prompt.accept_ghost();
        }
        if key(Modifiers::NONE, Key::ArrowUp) {
            app.prompt_older();
        }
        if key(Modifiers::NONE, Key::ArrowDown) {
            app.prompt_newer();
        }
        if key(ctrl, Key::L) {
            app.screen.clear();
        }
        if key(ctrl, Key::R) {
            app.search_start();
        }
        for (modifiers, which, scroll) in [
            (Modifiers::NONE, Key::PageUp, Scroll::Pages(-0.9)),
            (Modifiers::NONE, Key::PageDown, Scroll::Pages(0.9)),
            (ctrl, Key::Home, Scroll::Top),
            (ctrl, Key::End, Scroll::Bottom),
        ] {
            if key(modifiers, which) {
                self.scroll = Some(scroll);
            }
        }
        // Copying with nothing selected in the prompt means the output, or stop.
        let in_prompt = TextEdit::load_state(ui.ctx(), prompt_id())
            .and_then(|s| s.cursor.char_range())
            .is_some_and(|range| !range.is_empty());
        if !in_prompt && ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy))) {
            if self.selected.is_some_and(|(a, b)| a != b) {
                ui.ctx().copy_text(selection_text(&app.screen, self.selected));
            } else if app.busy() {
                app.cancel_job();
            } else {
                app.cancel_question();
            }
        }
    }
}

/// The strip at the bottom of the glass for a line that stays in view.
const PINNED: f32 = 34.0;

fn pin(ui: &Ui, strip: Rect, text: &str) {
    let painter = ui.painter();
    let round = egui::CornerRadius { sw: 14, se: 14, ..Default::default() };
    painter.rect_filled(strip, round, alpha(CRT_DIM, 0.35));
    painter.hline(strip.x_range(), strip.top(), egui::Stroke::new(1.0, CRT_MUTED));
    let at = pos2(strip.left() + 27.0, strip.center().y);
    painter.with_clip_rect(strip).text(at, egui::Align2::LEFT_CENTER, text, theme::mono(FONT), CRT_BRIGHT);
}

fn job(line: &Line, range: Range<usize>, font: &egui::FontId) -> LayoutJob {
    let mut job = LayoutJob { break_on_newline: false, ..Default::default() };
    let mut from = 0;
    for (end, style) in &line.styles {
        // While a line is being typed, its styles run ahead of its text.
        let part = from.max(range.start)..(*end).min(range.end);
        if part.start < part.end {
            job.append(&line.text[part], 0.0, TextFormat::simple(font.clone(), theme::crt(*style)));
        }
        from = *end;
    }
    job
}

fn ordered(selected: Option<(Place, Place)>) -> Option<(Place, Place)> {
    selected.map(|(a, b)| (a.min(b), a.max(b)))
}

fn selection_text(screen: &Screen, selected: Option<(Place, Place)>) -> String {
    let Some((from, to)) = ordered(selected) else { return String::new() };
    let lines = screen.lines.iter().enumerate().take(to.0 + 1).skip(from.0);
    let part = |(i, line): (usize, &Line)| {
        let start = if i == from.0 { from.1 } else { 0 };
        let end = if i == to.0 { to.1 } else { line.text.len() };
        line.text.get(start..end).unwrap_or_default().to_owned()
    };
    lines.map(part).collect::<Vec<_>>().join("\n")
}

fn word_at(screen: &Screen, (line, at): Place) -> (Place, Place) {
    let text = &screen.lines[line].text;
    let start = text[..at].rfind(char::is_whitespace).map_or(0, |i| i + 1);
    let end = text[at..].find(char::is_whitespace).map_or(text.len(), |i| at + i);
    ((line, start), (line, end))
}

/// Faint dark lines across the glass.
fn scanlines(painter: &egui::Painter, view: Rect) {
    let mut mesh = egui::Mesh::default();
    let pixel = 1.0 / painter.pixels_per_point();
    let mut y = (view.top() / pixel).round() * pixel;
    while y < view.bottom() {
        mesh.add_colored_rect(
            Rect::from_min_max(pos2(view.left(), y), pos2(view.right(), y + pixel.max(1.0))),
            egui::Color32::from_black_alpha(56),
        );
        y += 3.0;
    }
    painter.add(egui::Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::screen::Style;

    fn rows(text: &str, columns: usize) -> Vec<&str> {
        wrap(text, columns).into_iter().map(|r| &text[r]).collect()
    }

    #[test]
    fn wrapping() {
        assert_eq!(rows("", 8), [""]);
        assert_eq!(rows("one two three", 8), ["one two ", "three"]);
        assert_eq!(rows("abcdefghijkl", 5), ["abcde", "fghij", "kl"]);
        assert_eq!(rows("ab 日本語日本", 6), ["ab ", "日本語", "日本"]);
        assert_eq!(rows("a", 1), ["a"]);
    }

    #[test]
    fn rows_follow_the_screen() {
        let mut screen = Screen::default();
        let mut view = Rows::default();
        screen.plain("one two three\nx");
        view.update(&mut screen, 8);
        assert_eq!((view.rows.len(), &view.starts[..]), (3, &[0, 2][..]));
        let live = screen.live("0%", Style::Muted);
        view.update(&mut screen, 8);
        screen.set_live(live, "something longer", Style::Muted);
        view.update(&mut screen, 8);
        assert_eq!(view.starts, [0, 2, 3]);
        assert_eq!(view.rows.len(), 4, "a rewritten line stays one row");
        screen.clear();
        screen.plain("new");
        view.update(&mut screen, 8);
        assert_eq!((view.rows.len(), &view.starts[..]), (1, &[0][..]));
        assert_eq!(selection_text(&screen, Some(((0, 2), (0, 1)))), "e");
    }
}
