//! The bench's controls: keycaps, buttons, chips, wells, fields and the rocker.

use eframe::egui::{
    self, Align2, Color32, Context, FontId, Id, Painter, Rect, Response, Role, Sense, Stroke, TextEdit, Ui, UiBuilder,
    WidgetInfo, pos2, vec2,
};

use super::icons::{self, Icon};
use super::relief::{Reliefs, focus_ring, rim};
use super::theme::{self, BENCH_LIT, DIM, ETCHED, FAULT, LAMP, PATINA, WELL, alpha, mix};
use crate::app::{Meter, MeterState};
use crate::bulk::count;
use crate::jobs::Files;

/// What every control needs to draw itself.
pub struct Ux {
    pub reliefs: Reliefs,
    pub motion: bool,
    /// Milliseconds since launch, until the opening animation is over.
    pub launch: Option<f32>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Keycap,
    Secondary,
    Ghost,
    IconRound,
    IconFlat,
}

struct Shape {
    level: u8,
    radius: f32,
    height: f32,
    font: f32,
    margin: f32,
}

impl Kind {
    const fn shape(self) -> Shape {
        match self {
            Kind::Keycap => Shape { level: 2, radius: 14.0, height: 54.0, font: 16.0, margin: 12.0 },
            Kind::Secondary => Shape { level: 1, radius: 10.0, height: 36.0, font: 13.0, margin: 8.0 },
            Kind::Ghost => Shape { level: 0, radius: 10.0, height: 30.0, font: 13.0, margin: 4.0 },
            Kind::IconRound => Shape { level: 1, radius: 99.0, height: 34.0, font: 16.0, margin: 8.0 },
            Kind::IconFlat => Shape { level: 0, radius: 8.0, height: 28.0, font: 15.0, margin: 2.0 },
        }
    }
}

pub struct Button<'a> {
    kind: Kind,
    text: &'a str,
    icon: Option<Icon>,
    /// Read out, and shown on hover for icon buttons.
    hint: &'a str,
    enabled: bool,
    lit: bool,
    width: Option<f32>,
    height: Option<f32>,
}

impl<'a> Button<'a> {
    pub fn new(kind: Kind, text: &'a str) -> Self {
        Button { kind, text, icon: None, hint: "", enabled: true, lit: false, width: None, height: None }
    }
    pub fn icon(kind: Kind, icon: Icon, hint: &'a str) -> Self {
        Button { icon: Some(icon), hint, ..Button::new(kind, "") }
    }
    pub fn with_icon(self, icon: Icon) -> Self {
        Button { icon: Some(icon), ..self }
    }
    pub fn enabled(self, enabled: bool) -> Self {
        Button { enabled, ..self }
    }
    pub fn hint(self, hint: &'a str) -> Self {
        Button { hint, ..self }
    }
    /// The action most likely wanted, in the accent colour.
    pub fn lit(self, lit: bool) -> Self {
        Button { lit, ..self }
    }
    /// Total width, margins included.
    pub fn width(self, width: f32) -> Self {
        Button { width: Some(width), ..self }
    }
    pub fn height(self, height: f32) -> Self {
        Button { height: Some(height), ..self }
    }
}

fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}
fn ease_in_out(t: f32) -> f32 {
    if t < 0.5 { 4.0 * t.powi(3) } else { 1.0 - (2.0 - 2.0 * t).powi(3) / 2.0 }
}

pub fn elided(painter: &Painter, text: &str, font: FontId, color: Color32, width: f32) -> std::sync::Arc<egui::Galley> {
    let fits = |s: String| {
        let galley = painter.layout_no_wrap(s, font.clone(), color);
        (galley.size().x <= width).then_some(galley)
    };
    if let Some(whole) = fits(text.to_owned()) {
        return whole;
    }
    // Keep both ends of a name: the extension matters as much as the start.
    let chars: Vec<char> = text.chars().collect();
    let cut = |keep: usize| {
        let head: String = chars[..keep.div_ceil(2)].iter().collect();
        let tail: String = chars[chars.len() - keep / 2..].iter().collect();
        format!("{head}…{tail}")
    };
    let (mut low, mut high) = (0, chars.len());
    while low + 1 < high {
        let middle = (low + high) / 2;
        if fits(cut(middle)).is_some() { low = middle } else { high = middle }
    }
    painter.layout_no_wrap(cut(low), font, color)
}

/// Like `elided`, but over up to two rows. Names often have no spaces to break at.
pub fn two_rows(
    painter: &Painter,
    text: &str,
    font: FontId,
    color: Color32,
    width: f32,
) -> std::sync::Arc<egui::Galley> {
    let whole = elided(painter, text, font.clone(), color, width * 1.9);
    let mut job = egui::text::LayoutJob::simple(whole.job.text.clone(), font, color, width);
    job.wrap.break_anywhere = true;
    painter.layout_job(job)
}

impl Ux {
    /// 0 to 1 as `on` turns true, over `ms`.
    pub fn anim(&self, ctx: &Context, id: Id, on: bool, ms: f32) -> f32 {
        let ms = if self.motion { ms } else { 0.0 };
        ctx.animate_bool_with_time_and_easing(id, on, ms / 1000.0, ease_out)
    }
    pub fn slide(&self, ctx: &Context, id: Id, on: bool, ms: f32) -> f32 {
        let ms = if self.motion { ms } else { 0.0 };
        ctx.animate_bool_with_time_and_easing(id, on, ms / 1000.0, ease_in_out)
    }

    /// How far a surface has risen at launch: top to bottom, panel before terminal.
    pub fn reveal(&self, ctx: &Context, rect: Rect) -> f32 {
        let Some(ms) = self.launch else { return 1.0 };
        let window = ctx.content_rect();
        let down = rect.top() / window.height().max(1.0);
        let start = if rect.left() > window.width() / 3.0 { 400.0 + 120.0 * down } else { 400.0 * down };
        ease_out(((ms - start) / 260.0).clamp(0.0, 1.0))
    }

    pub fn button(&self, ui: &mut Ui, button: Button) -> Response {
        let Shape { level, radius, height, font, margin } = button.kind.shape();
        let height = button.height.unwrap_or(height);
        let icon_only = button.text.is_empty();
        let font_id = if button.kind == Kind::Ghost { theme::text(font) } else { theme::bold(font) };
        let galley = ui.painter().layout_no_wrap(button.text.into(), font_id, Color32::PLACEHOLDER);
        let natural = if icon_only {
            height
        } else {
            galley.size().x + if level > 0 { 34.0 } else { 16.0 } + if button.icon.is_some() { 22.0 } else { 0.0 }
        };
        let width = button.width.unwrap_or(natural + 2.0 * margin);
        let sense = if button.enabled { Sense::click() } else { Sense::hover() };
        let (rect, mut response) = ui.allocate_exact_size(vec2(width, height + 2.0 * margin), sense);
        let name = if icon_only { button.hint } else { button.text };
        response.widget_info(|| WidgetInfo::labeled(Role::Button, button.enabled, name));
        if !button.hint.is_empty() {
            response = response.on_hover_text(button.hint);
        }
        if button.enabled {
            response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        }

        let body = rect.shrink(margin);
        let ctx = ui.ctx().clone();
        let id = response.id;
        let reveal = self.reveal(&ctx, body);
        let mut painter = ui.painter().clone();
        painter.multiply_opacity(reveal);
        let hover = self.anim(&ctx, id.with("hover"), response.hovered() && button.enabled, 150.0);
        let pressed = self.anim(&ctx, id.with("press"), response.is_pointer_button_down_on(), 120.0);
        let enabled = self.anim(&ctx, id.with("enabled"), button.enabled, 140.0);
        if level > 0 {
            let rest = 0.12 + 0.88 * enabled;
            self.reliefs.at_depth(&painter, body, radius, (rest - 1.8 * pressed) * reveal, level);
        } else if pressed > 0.01 {
            self.reliefs.at_depth(&painter, body, radius, -0.5 * pressed, 1);
        } else if hover > 0.01 {
            painter.rect_filled(body, radius, alpha(BENCH_LIT, 0.35 * hover));
        }

        let color = if button.lit {
            mix(LAMP, ETCHED, 0.15 * (1.0 - hover))
        } else if level == 0 {
            mix(PATINA, ETCHED, hover)
        } else {
            mix(mix(ETCHED, PATINA, 0.15), ETCHED, hover)
        };
        let color = mix(DIM, color, enabled);
        let center = body.center() + vec2(0.0, pressed);
        match button.icon {
            Some(icon) if icon_only => icons::paint(&painter, icon, center, font + 2.0, color),
            Some(icon) => {
                let left = center.x - (galley.size().x + 22.0) / 2.0;
                icons::paint(&painter, icon, pos2(left + 8.0, center.y), font + 1.0, color);
                painter.galley(pos2(left + 22.0, center.y - galley.size().y / 2.0), galley, color);
            }
            None => {
                painter.galley(center - galley.size() / 2.0, galley, color);
            }
        }
        let focus = self.anim(&ctx, id.with("focus"), response.has_focus(), 120.0);
        focus_ring(&painter, body, radius.min(height / 2.0), alpha(LAMP, 0.95 * focus));
        response
    }

    /// An RSA key: pressed in with its lamp lit while chosen.
    /// `hint` shows on hover.
    pub fn chip(&self, ui: &mut Ui, name: &str, tag: &str, chosen: bool, dimmed: bool, hint: &str) -> Response {
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::click());
        response.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, chosen, name));
        let response = response.on_hover_text(hint).on_hover_cursor(egui::CursorIcon::PointingHand);
        let body = rect.shrink2(vec2(4.0, 5.0));
        let ctx = ui.ctx().clone();
        let id = response.id;
        let reveal = self.reveal(&ctx, body);
        let dim = self.anim(&ctx, id.with("dim"), dimmed, 160.0);
        let hover = self.anim(&ctx, id.with("hover"), response.hovered(), 150.0);
        let held = chosen || response.is_pointer_button_down_on();
        let depth = self.anim(&ctx, id.with("held"), held, 140.0);
        let mut painter = ui.painter().clone();
        painter.multiply_opacity(reveal * (1.0 - 0.6 * dim));
        self.reliefs.at_depth(&painter, body, 16.0, (1.0 - 1.8 * depth) * reveal, 1);

        let lamp = pos2(body.left() + 16.0, body.center().y);
        if chosen {
            painter.circle_filled(lamp, 7.0, alpha(LAMP, 0.25));
        }
        painter.circle_filled(lamp, 3.5, if chosen { LAMP } else { DIM });
        let at = |x: f32| pos2(body.left() + x, body.center().y);
        let tag_color = if tag == "pub" { LAMP } else { PATINA };
        painter.text(at(28.0), Align2::LEFT_CENTER, tag, theme::mono(11.0), tag_color);
        let color = if chosen { ETCHED } else { mix(PATINA, ETCHED, 0.4 + 0.6 * hover) };
        let font = if chosen { theme::bold(13.0) } else { theme::text(13.0) };
        let galley = elided(&painter, name, font, color, body.width() - if chosen { 96.0 } else { 72.0 });
        painter.galley(at(58.0) - vec2(0.0, galley.size().y / 2.0), galley, color);
        if chosen {
            icons::paint(&painter, Icon::Close, at(body.width() - 18.0), 14.0, mix(PATINA, ETCHED, hover));
        }
        let focus = self.anim(&ctx, id.with("focus"), response.has_focus(), 120.0);
        focus_ring(&painter, body, 16.0, alpha(LAMP, 0.95 * focus));
        response
    }

    pub fn well(&self, painter: &Painter, rect: Rect, radius: f32, level: u8, color: Color32) {
        self.reliefs.sunken(painter, rect, radius, level, self.reveal(painter.ctx(), rect), color);
    }

    /// A sunken text field with flat icon buttons at its end. Returns the text's
    /// response and which button was pressed.
    pub fn field(
        &self,
        ui: &mut Ui,
        text: &mut String,
        placeholder: &str,
        style: FieldStyle,
        buttons: &[(Icon, &str)],
    ) -> (Response, Option<usize>) {
        let width = style.width.unwrap_or(ui.available_width());
        let (rect, _) = ui.allocate_exact_size(vec2(width, 52.0), Sense::hover());
        let rect = rect.translate(vec2(style.nudge, 0.0));
        let body = rect.shrink(4.0);
        self.well(ui.painter(), body, 10.0, 1, WELL);
        let end = body.right() - 4.0 - 32.0 * buttons.len() as f32;
        let inner = Rect::from_min_max(pos2(body.left() + 12.0, body.top()), pos2(end - 6.0, body.bottom()));
        let font = if style.mono { theme::mono(15.0) } else { theme::text(14.0) };
        let mut inside = ui.new_child(UiBuilder::new().max_rect(inner));
        let response = TextEdit::singleline(text)
            .id(style.id)
            .password(style.password)
            .font(font.clone())
            .frame(egui::Frame::NONE)
            .margin(0.0)
            .desired_width(inner.width())
            .min_size(inner.size())
            .align(Align2::LEFT_CENTER)
            .show(&mut inside)
            .response
            .response;
        response.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, placeholder));
        if text.is_empty() {
            let hint = mix(DIM, PATINA, 0.5);
            inside.painter().text(inner.left_center(), Align2::LEFT_CENTER, placeholder, theme::text(14.0), hint);
        }
        let mut pressed = None;
        for (i, (icon, hint)) in buttons.iter().enumerate() {
            let spot = Rect::from_min_size(pos2(end + 32.0 * i as f32, body.center().y - 16.0), vec2(32.0, 32.0));
            let mut inside = ui.new_child(UiBuilder::new().id_salt((style.id, i)).max_rect(spot));
            if self.button(&mut inside, Button::icon(Kind::IconFlat, *icon, hint)).clicked() {
                pressed = Some(i);
            }
        }
        let focus = self.anim(ui.ctx(), style.id.with("focus"), response.has_focus(), 120.0);
        focus_ring(ui.painter(), body, 10.0, alpha(LAMP, 0.95 * focus));
        (response, pressed)
    }

    /// The Panel | Terminal switch. Returns the side that was pressed.
    pub fn rocker(&self, ui: &mut Ui, sides: [(Icon, &str); 2], second: bool) -> Option<bool> {
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::click());
        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        response.widget_info(|| {
            WidgetInfo::labeled(Role::RadioButton, true, format!("Mode: {}", sides[usize::from(second)].1))
        });
        let ctx = ui.ctx().clone();
        let painter = ui.painter();
        let body = rect.shrink(2.0);
        self.well(painter, body, 14.0, 1, WELL);
        let t = self.slide(&ctx, response.id.with("side"), second, 260.0);
        let inner = body.shrink(4.0);
        let half = vec2(inner.width() / 2.0, inner.height());
        let side = |i: f32| Rect::from_min_size(inner.min + vec2(half.x * i, 0.0), half);
        self.reliefs.raised(painter, side(t), 11.0, 1, 0.9 * self.reveal(&ctx, body));
        let over = response.hover_pos().map(|p| p.x >= inner.center().x);
        for (i, (icon, label)) in sides.into_iter().enumerate() {
            let active = 1.0 - (t - i as f32).abs();
            let hovered = over == Some(i == 1);
            let color = mix(if hovered { mix(PATINA, ETCHED, 0.5) } else { PATINA }, ETCHED, active);
            let galley = painter.layout_no_wrap(label.into(), theme::bold(13.0), color);
            let center = side(i as f32).center();
            let left = center.x - (galley.size().x + 22.0) / 2.0;
            icons::paint(painter, icon, pos2(left + 8.0, center.y), 15.0, mix(color, LAMP, active));
            painter.galley(pos2(left + 22.0, center.y - galley.size().y / 2.0), galley, color);
        }
        let focus = self.anim(&ctx, response.id.with("focus"), response.has_focus(), 120.0);
        focus_ring(painter, body, 14.0, alpha(LAMP, 0.95 * focus));
        if !response.clicked() {
            return None;
        }
        // From the keyboard there's no position: flip.
        Some(response.interact_pointer_pos().map_or(!second, |p| p.x >= inner.center().x))
    }

    pub fn meter(&self, ui: &mut Ui, meter: &Meter) {
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::hover());
        let ctx = ui.ctx();
        let painter = ui.painter();
        let share = if self.motion {
            ctx.animate_value_with_time(response.id.with(&meter.label), meter.share, 0.1)
        } else {
            meter.share
        };
        let (status, color) = match meter.state {
            MeterState::Running => match &meter.files {
                Some(f) if f.failed > 0 => (format!("{} of {}, {} failed", f.done, count(f.count), f.failed), LAMP),
                Some(f) => (format!("{} of {}", f.done, count(f.count)), LAMP),
                None => (meter.label.clone(), LAMP),
            },
            MeterState::Done => (format!("Done in {:.1} s", meter.seconds), theme::VERIFIED),
            MeterState::Cancelled => ("Cancelled".to_owned(), PATINA),
            MeterState::Failed => ("Failed".to_owned(), FAULT),
        };
        let percent = format!("{:.0}%", share * 100.0);
        response.widget_info(|| WidgetInfo::labeled(Role::ProgressIndicator, true, format!("{status} {percent}")));
        let status = elided(painter, &status, theme::text(13.0), PATINA, rect.width() - 74.0);
        painter.galley(rect.min + vec2(4.0, 11.0 - status.size().y / 2.0), status, PATINA);
        let shown = if meter.state == MeterState::Running { ETCHED } else { color };
        painter.text(rect.right_top() + vec2(-4.0, 11.0), Align2::RIGHT_CENTER, percent, theme::bold(15.0), shown);
        let track = Rect::from_min_size(rect.min + vec2(2.0, 27.0), vec2(rect.width() - 4.0, 18.0));
        self.reliefs.sunken(painter, track, 9.0, 1, 1.0, WELL);
        let inner = track.shrink(4.0);
        let filled = inner.width() * share;
        if filled >= 1.0 {
            let bar = Rect::from_min_size(inner.min, vec2(filled.max(inner.height()), inner.height()));
            painter.rect_filled(bar, 5.0, color);
            let shine = Rect::from_min_size(bar.min + vec2(3.0, 1.5), vec2(bar.width() - 6.0, 2.0));
            painter.rect_filled(shine, 1.0, alpha(mix(color, ETCHED, 0.5), 0.6));
        }
    }

    /// The files being worked on, in a tray that scrolls by itself. `most` limits its height.
    pub fn tray(&self, ui: &mut Ui, files: &Files, most: f32) {
        const ROW: f32 = 34.0;
        const PAD: f32 = 6.0;
        // Close to the bar for all of them, which it belongs to.
        ui.add_space(-10.0);
        // Room for as many as run at once, so that nothing moves while they come and go.
        let used = files.active.iter().map(|f| f.slot + 1).max().unwrap_or(0);
        let rows = used.max(files.count.min(4)) as f32;
        let height = (rows * ROW).min(most.max(1.5 * ROW));
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height + 2.0 * PAD), Sense::hover());
        self.well(ui.painter(), rect.shrink(2.0), 12.0, 1, WELL);
        let view = rect.shrink2(vec2(4.0, PAD));
        let mut inside = ui.new_child(UiBuilder::new().id_salt("tray").max_rect(view));
        egui::ScrollArea::vertical().id_salt("active files").auto_shrink(false).show(&mut inside, |ui| {
            let (whole, _) = ui.allocate_exact_size(vec2(ui.available_width(), rows * ROW), Sense::hover());
            for file in &files.active {
                let top = whole.top() + file.slot as f32 * ROW;
                let row = Rect::from_min_size(pos2(whole.left() + 12.0, top), vec2(whole.width() - 24.0, ROW));
                let percent = format!("{:.0}%", file.share * 100.0);
                let response = ui.interact(row, ui.scope_id().with(("file", file.index)), Sense::hover());
                response.widget_info(|| {
                    WidgetInfo::labeled(Role::ProgressIndicator, true, format!("{} {percent}", file.name))
                });
                let share = if self.motion {
                    ui.ctx().animate_value_with_time(response.id.with("share"), file.share, 0.1)
                } else {
                    file.share
                };
                let painter = ui.painter();
                let middle = row.top() + 13.0;
                painter.text(pos2(row.right(), middle), Align2::RIGHT_CENTER, percent, theme::text(12.0), PATINA);
                let name = elided(painter, &file.name, theme::text(13.0), ETCHED, row.width() - 44.0);
                painter.galley(pos2(row.left(), middle - name.size().y / 2.0), name, ETCHED);
                let track = Rect::from_min_size(pos2(row.left(), row.top() + 26.0), vec2(row.width(), 4.0));
                painter.rect_filled(track, 2.0, BENCH_LIT);
                let filled = vec2(track.width() * share.clamp(0.0, 1.0), track.height());
                painter.rect_filled(Rect::from_min_size(track.min, filled), 2.0, LAMP);
                response.on_hover_text(&file.name);
            }
        });
    }

    /// Content that opens and closes by growing from nothing.
    pub fn collapsible(&self, ui: &mut Ui, id: &str, open: bool, ms: f32, add: impl FnOnce(&mut Ui)) {
        let id = ui.scope_id().with(id);
        let t = self.slide(ui.ctx(), id, open, ms);
        if t <= 0.001 {
            return;
        }
        let known: Option<f32> = ui.data(|d| d.get_temp(id));
        let spot = ui.available_rect_before_wrap();
        let mut inside = ui.new_child(UiBuilder::new().id_salt(id).max_rect(spot));
        inside.multiply_opacity((t * 1.4).min(1.0));
        let height = known.unwrap_or(0.0) * t;
        if t < 0.999 {
            let clip = Rect::from_min_max(spot.min - vec2(20.0, 0.0), pos2(spot.right() + 20.0, spot.top() + height));
            inside.set_clip_rect(clip.intersect(ui.clip_rect()));
        }
        add(&mut inside);
        let full = inside.min_rect().height();
        ui.data_mut(|d| d.insert_temp(id, full));
        if known != Some(full) {
            ui.ctx().request_repaint();
        }
        ui.allocate_space(vec2(ui.available_width(), if t < 0.999 { height } else { full }));
    }
}

pub struct FieldStyle {
    pub id: Id,
    pub mono: bool,
    pub password: bool,
    pub width: Option<f32>,
    /// Sideways, for the shake when a value is refused.
    pub nudge: f32,
}

pub fn label(ui: &mut Ui, text: &str, font: FontId, color: Color32) -> Response {
    ui.add(egui::Label::new(egui::RichText::new(text).font(font).color(color)).selectable(false))
}

/// A line of trouble under the input it's about.
pub fn trouble(ui: &mut Ui, text: Option<&str>) {
    if let Some(text) = text {
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.add(egui::Label::new(egui::RichText::new(text).font(theme::text(12.0)).color(FAULT)).wrap())
            });
        });
    }
}

pub fn lit_rim(painter: &Painter, rect: Rect, radius: f32, color: Color32, amount: f32) {
    rim(painter, rect, radius, alpha(color, 0.85 * amount));
}

pub fn dashed(painter: &Painter, from: egui::Pos2, to: egui::Pos2, color: Color32) {
    painter.extend(egui::Shape::dashed_line(&[from, to], Stroke::new(1.0, color), 4.0, 3.0));
}
