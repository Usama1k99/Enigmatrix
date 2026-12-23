//! The side panel: file, key, RSA key, run, from top to bottom.

use std::path::Path;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Id, Layout, Rect, Role, ScrollArea, Sense, Ui, UiBuilder, WidgetInfo, pos2, vec2};
use enigmatrix_core::{KeyKind, MIN_KEY_LEN, encrypted_size};

use super::icons::{self, Icon};
use super::theme::{self, ETCHED, FAULT, LAMP, PATINA, VERIFIED, WELL, alpha, mix};
use super::widgets::{Button, FieldStyle, Kind, Ux, elided, label, lit_rim, trouble, two_rows};
use super::{Ask, Dialogs};
use crate::app::{App, Chosen, MeterState, ToastKind};
use crate::paths::file_name;
use crate::platform;
use crate::services::{Field, Op, readable_size};
use crate::settings::UiMode;

pub const WIDTH: f32 = 348.0;
pub const FOLDED: f32 = 64.0;
/// How far down the file card the name sits.
const NAME_ALONE: f32 = 28.0;
const NAME_WITH_STATUS: f32 = 18.0;
const TOAST_TIME: Duration = Duration::from_secs(5);

#[derive(Default)]
pub struct Rail {
    /// Height of the part at the bottom, from the last pass.
    bottom: f32,
    /// Which kind of RSA key the button under the pointer needs.
    wants: Option<KeyKind>,
    /// These take the keyboard focus on the first frame they're drawn.
    sheet_focused: bool,
    pair_focused: bool,
}

impl Rail {
    /// Draw into `rect`, which is narrower than the content while folding.
    pub fn show(&mut self, ui: &mut Ui, rect: Rect, app: &mut App, ux: &Ux, dialogs: &mut Dialogs) {
        let folded = 1.0 - (rect.width() - FOLDED) / (WIDTH - FOLDED);
        let full = Rect::from_min_size(rect.min, vec2(WIDTH, rect.height()));
        if folded < 0.99 {
            let mut inside = ui.new_child(UiBuilder::new().id_salt("rail").max_rect(full));
            if folded > 0.01 {
                inside.set_clip_rect(rect.expand2(vec2(0.0, 30.0)));
                inside.multiply_opacity(1.0 - folded);
            }
            // The buttons that run things stay in view; the rest scrolls if it must.
            let split = full.bottom() - self.bottom;
            let (mut upper, mut lower) = (full, full);
            upper.max = pos2(full.right() - 12.0, split - 6.0);
            lower.min.y = split;
            lower.max.x -= 12.0;
            let mut below = inside.new_child(UiBuilder::new().id_salt("run").max_rect(lower));
            self.run(&mut below, app, ux);
            let bottom = below.min_rect().height();
            if (bottom - std::mem::replace(&mut self.bottom, bottom)).abs() > 0.5 {
                ui.ctx().request_discard("the run section changed height");
            }
            let mut above = inside.new_child(UiBuilder::new().id_salt("fields").max_rect(upper));
            ScrollArea::vertical().id_salt("rail").auto_shrink(false).show(&mut above, |ui| {
                // Room for the shadows and rings that spill over the edges.
                ui.set_clip_rect(ui.clip_rect().expand2(vec2(16.0, 0.0)));
                self.fields(ui, app, ux, dialogs);
            });
            if folded < 0.01 {
                toast(ui, full, app, ux);
            }
        } else {
            let spot = Rect::from_min_size(rect.min + vec2(4.0, 2.0), vec2(50.0, 50.0));
            let mut inside = ui.new_child(UiBuilder::new().id_salt("strip").max_rect(spot));
            let button = Button::icon(Kind::IconRound, Icon::Panel, "Show the side panel (Ctrl+T)");
            if ux.button(&mut inside, button).clicked() {
                app.ui_mode = UiMode::Gui;
            }
        }
    }

    fn fields(&mut self, ui: &mut Ui, app: &mut App, ux: &Ux, dialogs: &mut Dialogs) {
        indented(ui, 6.0, |ui| label(ui, "Enigmatrix", theme::bold(20.0), ETCHED));
        ui.add_space(4.0);
        let sides = [(Icon::Panel, "Panel"), (Icon::Terminal, "Terminal")];
        if let Some(terminal) = ux.rocker(ui, sides, app.ui_mode == UiMode::Terminal) {
            app.ui_mode = if terminal { UiMode::Terminal } else { UiMode::Gui };
        }
        ui.add_space(8.0);

        section(ui, "File", "");
        file_well(ui, app, ux, dialogs);
        if app.output.is_some() {
            ui.add_space(6.0);
            section(ui, "Save as", "");
            output_card(ui, app, ux, dialogs);
        }
        trouble(ui, app.panel.problem(Field::File));
        ui.add_space(8.0);

        key_heading(ui, app);
        self.key(ui, app, ux);
        ui.add_space(8.0);

        ui.horizontal(|ui| {
            ui.set_height(32.0);
            let required = app.input.as_ref().is_some_and(|i| i.encrypted == Some(true));
            section(ui, "RSA key", if required { "needed" } else { "optional" });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let choose = Button::new(Kind::Ghost, "Choose key…").with_icon(Icon::File).height(24.0);
                if ux.button(ui, choose.hint("Use a key file from any folder")).clicked() {
                    dialogs.open(Ask::RsaKey, app);
                }
            });
        });
        self.rsa(ui, app, ux, dialogs);
    }

    fn key(&mut self, ui: &mut Ui, app: &mut App, ux: &Ux) {
        let nudge = match app.panel.refused.map(|at| at.elapsed().as_secs_f32() / 0.24) {
            Some(t) if t < 1.0 && ux.motion => {
                ui.ctx().request_repaint();
                3.0 * (t * std::f32::consts::TAU * 2.0).sin() * (1.0 - t)
            }
            _ => 0.0,
        };
        let shown = app.panel.show_key;
        let eye = if shown { (Icon::EyeOff, "Hide key") } else { (Icon::Eye, "Show key") };
        let buttons = [eye, (Icon::Refresh, "Generate a random key"), (Icon::Copy, "Copy key")];
        let style = FieldStyle { id: key_id(), mono: true, password: !shown, width: None, nudge };
        let (response, pressed) = ux.field(ui, &mut app.panel.key, "Type a key or generate one", style, &buttons);
        if response.changed() {
            app.panel.problems.retain(|p| p.field != Field::Key);
        }
        match pressed {
            Some(0) => app.panel.show_key = !shown,
            Some(1) => app.panel_generate_key(),
            Some(_) if !app.panel.key.is_empty() => {
                ui.ctx().copy_text(app.panel.key.to_string());
                app.notify(ToastKind::Info, "Key copied");
            }
            _ => {}
        }
        trouble(ui, app.panel.problem(Field::Key));
    }

    fn rsa(&mut self, ui: &mut Ui, app: &mut App, ux: &Ux, dialogs: &mut Dialogs) {
        if app.keys.is_empty() && app.rsa_note().is_none() {
            let folder_ok = app.settings.rsa_folder().is_some_and(|f| f.is_dir());
            let text = if folder_ok {
                "No keys in your folder yet. Choose one from anywhere."
            } else {
                "Choose a key file, or a folder to list its keys."
            };
            indented(ui, 4.0, |ui| label(ui, text, theme::text(12.0), PATINA));
        }
        let mut picked = None;
        let shown = app.keys.len().min(4) as f32 * 42.0;
        ScrollArea::vertical().id_salt("chips").max_height(shown + 2.0).min_scrolled_height(shown).show(ui, |ui| {
            ui.set_clip_rect(ui.clip_rect().expand2(vec2(8.0, 0.0)));
            ui.spacing_mut().item_spacing.y = 0.0;
            for key in &app.keys {
                let chosen = app.rsa_file.as_ref() == Some(&key.file);
                let dimmed = self.wants.filter(|wants| key.kind != Some(*wants)).map(|wants| match wants {
                    KeyKind::Public => "Encrypting needs a public key",
                    KeyKind::Private => "Decrypting needs a private key",
                });
                let hint = match dimmed {
                    Some(why) => why.to_owned(),
                    None if chosen => format!("{}\nClick to unselect", key.file),
                    None => key.file.clone(),
                };
                let name = file_name(Path::new(&key.file));
                if ux.chip(ui, &name, key.tag(), chosen, dimmed.is_some(), &hint).clicked() {
                    picked = Some((!chosen).then(|| key.file.clone()));
                }
            }
        });
        if let Some(file) = picked {
            app.panel_select_rsa(file);
        }
        if let Some(note) = app.rsa_note() {
            indented(ui, 4.0, |ui| label(ui, note, theme::text(12.0), LAMP));
        }

        let open = app.panel.pair_name.is_some();
        ux.collapsible(ui, "new pair", open, 200.0, |ui| {
            ui.horizontal(|ui| {
                let mut nothing = String::new();
                let name = app.panel.pair_name.as_mut().unwrap_or(&mut nothing);
                let id = Id::unique("pair name");
                let width = Some(ui.available_width() - 120.0);
                let style = FieldStyle { id, mono: false, password: false, width, nudge: 0.0 };
                let (response, _) = ux.field(ui, name, "Name for the new pair", style, &[]);
                if open && !std::mem::replace(&mut self.pair_focused, true) {
                    response.request_focus();
                }
                let entered = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ux.button(ui, Button::new(Kind::Secondary, "Create")).clicked() || entered {
                    app.panel_create_pair();
                }
                ui.add_space(-4.0);
                let close = ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ux.button(ui, Button::icon(Kind::IconFlat, Icon::Close, "Cancel"))
                });
                if close.inner.clicked() {
                    app.panel.pair_name = None;
                }
            });
        });
        self.pair_focused &= open;

        ui.horizontal(|ui| {
            ui.add_space(-6.0);
            let idle = app.job.is_none();
            let new = Button::new(Kind::Ghost, "New pair").with_icon(Icon::Add).enabled(idle);
            if ux.button(ui, new).clicked() {
                if app.settings.rsa_folder().is_some() {
                    app.panel.pair_name = Some(String::new());
                } else {
                    dialogs.open(Ask::RsaFolder { then_new_pair: true }, app);
                }
            }
            let folder = app.settings.rsa_folder().map(|f| format!("Listing keys from {}", f.display()));
            let hint = folder.as_deref().unwrap_or("Choose a folder to list its keys here");
            if ux.button(ui, Button::new(Kind::Ghost, "Folder…").with_icon(Icon::Folder).hint(hint)).clicked() {
                dialogs.open(Ask::RsaFolder { then_new_pair: false }, app);
            }
        });
        trouble(ui, app.panel.problem(Field::Rsa));
    }

    fn run(&mut self, ui: &mut Ui, app: &mut App, ux: &Ux) {
        if let Some(meter) = &app.meter {
            let finished = meter.state != MeterState::Running;
            let left = Duration::from_millis(2400).saturating_sub(meter.changed.elapsed());
            if finished && !left.is_zero() {
                ui.ctx().request_repaint_after(left);
            }
            ux.collapsible(ui, "meter", !finished || !left.is_zero(), 260.0, |ui| {
                ux.meter(ui, meter);
                ui.add_space(4.0);
            });
        }

        let open = app.panel.plan.is_some();
        let sheet = ux.slide(ui.ctx(), Id::unique("sheet"), open, 220.0);
        if open || sheet > 0.0 {
            self.confirm(ui, app, ux, sheet);
        }
        if !open && sheet < 0.5 {
            self.keys(ui, app, ux);
        }
        self.sheet_focused &= open;
        trouble(ui, app.panel.problem(Field::General));
        if open {
            return;
        }
        if app.job.as_ref().is_some_and(|running| running.job.tracked) {
            if ux.button(ui, Button::new(Kind::Ghost, "Cancel").hint("Stop, leaving no output file (Ctrl+C)")).clicked()
            {
                app.cancel_job();
            }
            return;
        }
        let reset = Button::new(Kind::Ghost, "Reset all")
            .enabled(app.job.is_none() && !app.panel_is_empty())
            .hint("Clear the file, key and RSA selection")
            .width(ui.available_width());
        if ux.button(ui, reset).clicked() {
            // Forget the typed key too, not just what the field shows.
            egui::text_edit::TextEditState::default().store(ui.ctx(), key_id());
            app.panel_reset();
        }
    }

    fn keys(&mut self, ui: &mut Ui, app: &mut App, ux: &Ux) {
        let ready = app.job.is_none() && app.input.is_some();
        let likely = app.input.as_ref().map_or(Op::Encrypt, Chosen::likely_op);
        let hint = if app.input.is_none() { "Choose a file first" } else { "" };
        // Their shadows spill past the edges, so the keys line up with the cards above.
        let spill = 10.0;
        let width = ui.available_width() / 2.0 + spill;
        self.wants = None;
        ui.horizontal(|ui| {
            ui.add_space(-spill);
            for (op, wants) in [(Op::Encrypt, KeyKind::Public), (Op::Decrypt, KeyKind::Private)] {
                let button = Button::new(Kind::Keycap, op.verb()).width(width).enabled(ready).hint(hint);
                let response = ux.button(ui, button.lit(op == likely));
                if response.hovered() {
                    self.wants = Some(wants);
                }
                if response.clicked() {
                    app.panel_start(op);
                }
            }
        });
    }

    /// A raised sheet in place of the two keys, to confirm the run.
    fn confirm(&mut self, ui: &mut Ui, app: &mut App, ux: &Ux, t: f32) {
        let mut answer = None;
        ux.collapsible(ui, "sheet", app.panel.plan.is_some(), 220.0, |ui| {
            let id = ui.scope_id().with("height");
            let height: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(200.0);
            let top = ui.cursor().min;
            let body = Rect::from_min_size(top, vec2(ui.available_width(), height)).shrink2(vec2(2.0, 12.0));
            ux.reliefs.raised(ui.painter(), body, 16.0, 2, t);
            let inner = Rect::from_min_max(body.min + vec2(18.0, 16.0), pos2(body.right() - 18.0, f32::INFINITY));
            let mut inside = ui.new_child(UiBuilder::new().max_rect(inner));
            if let Some(plan) = &app.panel.plan {
                let ui = &mut inside;
                label(ui, &format!("{} this file?", plan.op.verb()), theme::bold(16.0), ETCHED);
                ui.add_space(4.0);
                let mut rows = vec![("File", file_name(&plan.input)), ("Save as", file_name(&plan.output))];
                rows.extend(plan.output.parent().map(|folder| ("In", folder.display().to_string())));
                rows.extend(plan.rows().into_iter().filter(|(k, _)| matches!(*k, "Size" | "RSA key" | "Time")));
                for (name, value) in rows {
                    let (row, response) = ui.allocate_exact_size(vec2(inner.width(), 20.0), Sense::hover());
                    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("{name}: {value}")));
                    let painter = ui.painter();
                    let font = if name == "Save as" { theme::bold(14.0) } else { theme::text(13.0) };
                    painter.text(row.left_center(), egui::Align2::LEFT_CENTER, name, theme::text(12.0), PATINA);
                    let galley = elided(painter, &value, font, ETCHED, row.width() - 64.0);
                    let elided = galley.job.text != value;
                    painter.galley(row.left_center() + vec2(62.0, -galley.size().y / 2.0), galley, ETCHED);
                    if elided {
                        response.on_hover_text(value);
                    }
                }
                if plan.output.exists() {
                    let note = "The output file already exists and will be replaced.";
                    ui.add(egui::Label::new(egui::RichText::new(note).font(theme::text(12.0)).color(LAMP)).wrap());
                }
                let go = format!("{} {}", plan.op.verb(), readable_size(plan.size));
                ui.horizontal(|ui| {
                    ui.add_space(-8.0);
                    ui.vertical(|ui| {
                        ui.add_space(9.0);
                        if ux.button(ui, Button::new(Kind::Secondary, "Cancel")).clicked() {
                            answer = Some(false);
                        }
                    });
                    let width = ui.available_width() + 12.0;
                    let button = Button::new(Kind::Keycap, &go).lit(true).height(46.0).width(width);
                    let response = ux.button(ui, button);
                    if !std::mem::replace(&mut self.sheet_focused, true) {
                        response.request_focus();
                    }
                    if response.clicked() {
                        answer = Some(true);
                    }
                });
                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    answer = Some(false);
                }
                let height = ui.min_rect().bottom() - top.y + 16.0;
                ui.data_mut(|d| d.insert_temp(id, height));
            }
            ui.allocate_space(vec2(ui.available_width(), height));
        });
        match answer {
            Some(true) => app.panel_run(),
            Some(false) => app.panel.plan = None,
            None => {}
        }
    }
}

pub fn key_id() -> Id {
    Id::unique("key field")
}

fn indented<R>(ui: &mut Ui, by: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.add_space(by);
        add(ui)
    })
    .inner
}

fn key_heading(ui: &mut Ui, app: &App) {
    let rsa_only = app.input.as_ref().is_some_and(|i| i.encrypted == Some(true));
    let (hint, color) = match app.panel.key.chars().count() {
        0 if rsa_only => ("not needed, the RSA key opens this file".to_owned(), PATINA),
        0 => (format!("at least {MIN_KEY_LEN} characters"), PATINA),
        n if n < MIN_KEY_LEN => {
            (format!("{n} character{} · at least {MIN_KEY_LEN}", if n == 1 { "" } else { "s" }), LAMP)
        }
        n => (format!("{n} characters"), PATINA),
    };
    section_noted(ui, "Key", &hint, color);
}

fn section(ui: &mut Ui, title: &str, note: &str) {
    section_noted(ui, title, note, PATINA);
}

fn section_noted(ui: &mut Ui, title: &str, note: &str, color: egui::Color32) {
    ui.horizontal(|ui| {
        ui.add_space(4.0);
        label(ui, title, theme::bold(13.0), ETCHED);
        ui.add_space(8.0);
        label(ui, note, theme::text(12.0), color);
    });
}

fn file_well(ui: &mut Ui, app: &mut App, ux: &Ux, dialogs: &mut Dialogs) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 80.0), Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(match &app.input {
        Some(chosen) => format!("{}\nClick to choose another file", chosen.path.display()),
        None => "Choose a file, or drop one anywhere on the window".to_owned(),
    });
    let name = app.input.as_ref().map_or("No file chosen".into(), |i| file_name(&i.path));
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("File: {name}")));
    if response.clicked() {
        dialogs.open(Ask::Input, app);
    }
    draw_file(ui, rect, &response, app, ux);
    if let Some(chosen) = &app.input {
        let name_at = if chosen.encrypted.is_some() { NAME_WITH_STATUS } else { NAME_ALONE };
        let place = Rect::from_min_size(rect.right_top() + vec2(-42.0, name_at + 2.0 - 16.0), vec2(32.0, 32.0));
        let mut spot = ui.new_child(UiBuilder::new().id_salt("remove file").max_rect(place));
        if ux.button(&mut spot, Button::icon(Kind::IconFlat, Icon::Close, "Remove this file")).clicked() {
            app.clear_input();
        }
    }
}

fn draw_file(ui: &Ui, rect: Rect, response: &egui::Response, app: &App, ux: &Ux) {
    let ctx = ui.ctx();
    let painter = ui.painter();
    let body = rect.shrink(2.0);
    ux.well(painter, body, 14.0, 1, WELL);
    let hovering_file = ctx.input(|i| !i.raw.hovered_files.is_empty());
    let lit = ux.anim(ctx, response.id.with("lit"), hovering_file, 160.0);
    lit_rim(painter, body, 14.0, LAMP, lit);
    let hover = ux.anim(ctx, response.id.with("hover"), response.hovered(), 150.0);
    let focus = ux.anim(ctx, response.id.with("focus"), response.has_focus(), 120.0);
    super::relief::focus_ring(painter, body, 14.0, alpha(LAMP, 0.95 * focus));

    let encrypted = app.input.as_ref().is_some_and(|i| i.encrypted.is_some());
    let icon = if encrypted { Icon::Lock } else { Icon::File };
    let icon_color = mix(PATINA, LAMP, lit.max(0.35 * hover));
    icons::paint(painter, icon, pos2(body.left() + 34.0, body.center().y), 30.0, icon_color);
    let left = body.left() + 68.0;
    let width = body.right() - 18.0 - left;
    let line = |y: f32, text: &str, font, color| {
        // The first line shares its row with the button that removes the file.
        let width = if y < 40.0 && app.input.is_some() { width - 26.0 } else { width };
        let galley = elided(painter, text, font, color, width);
        painter.galley(pos2(left, body.top() + y - galley.size().y / 2.0), galley, color);
    };
    let Some(chosen) = &app.input else {
        line(28.0, "Drop a file here", theme::bold(15.0), mix(PATINA, ETCHED, 0.4 + 0.6 * hover));
        return line(51.0, "or click to choose one", theme::text(13.0), PATINA);
    };
    let size = readable_size(chosen.size);
    let (meta, status) = match chosen.encrypted {
        Some(true) => (size, "Encrypted file · needs its private RSA key"),
        Some(false) => (size, "Encrypted file"),
        None => (format!("{size}  →  ~{}", readable_size(encrypted_size(chosen.size))), ""),
    };
    let top = if status.is_empty() { NAME_ALONE } else { NAME_WITH_STATUS };
    line(top, &file_name(&chosen.path), theme::bold(15.0), ETCHED);
    line(top + 21.0, &meta, theme::mono(12.0), PATINA);
    line(top + 41.0, status, theme::bold(12.0), LAMP);
}

/// Where the result will be saved, as large as the file it comes from.
fn output_card(ui: &mut Ui, app: &mut App, ux: &Ux, dialogs: &mut Dialogs) {
    let Some(output) = &app.output else { return };
    let custom = app.output_is_custom();
    let (name, full) = (file_name(output), output.display().to_string());
    let folder = output.parent().map(|f| f.display().to_string()).unwrap_or_default();
    let width = ui.available_width();
    let text_width = width - 32.0 - if custom { 74.0 } else { 42.0 };
    let name_rows = two_rows(ui.painter(), &name, theme::bold(14.0), ETCHED, text_width);
    let (note, color) = if output.exists() {
        ("Replaces the file that's already there".to_owned(), LAMP)
    } else {
        (format!("in {folder}"), PATINA)
    };
    let note = elided(ui.painter(), &note, theme::text(12.0), color, text_width);
    let text_height = name_rows.size().y + 4.0 + note.size().y;
    let (rect, response) = ui.allocate_exact_size(vec2(width, text_height + 28.0), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Save as {name}")));
    let response = response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!("{full}\nClick to change the name or folder"));
    let body = rect.shrink(2.0);
    let hover = ux.anim(ui.ctx(), response.id.with("hover"), response.hovered(), 150.0);
    let focus = ux.anim(ui.ctx(), response.id.with("focus"), response.has_focus(), 120.0);
    let painter = ui.painter();
    ux.well(painter, body, 14.0, 1, mix(WELL, theme::BENCH, 0.5 * hover));
    super::relief::focus_ring(painter, body, 14.0, alpha(LAMP, 0.95 * focus));
    let at = pos2(body.left() + 14.0, body.center().y - text_height / 2.0);
    let below = at + vec2(0.0, name_rows.size().y + 4.0);
    painter.galley(at, name_rows, ETCHED);
    painter.galley(below, note, color);

    let mut change = response.clicked();
    let mut right = body.right() - 6.0;
    let mut button = |ui: &mut Ui, id: &str, icon, hint: &str| {
        let place = Rect::from_min_size(pos2(right - 32.0, body.center().y - 16.0), vec2(32.0, 32.0));
        right -= 32.0;
        let mut spot = ui.new_child(UiBuilder::new().id_salt(id).max_rect(place));
        ux.button(&mut spot, Button::icon(Kind::IconFlat, icon, hint)).clicked()
    };
    change |= button(ui, "change output", Icon::Edit, "Choose where to save");
    if custom && button(ui, "suggest output", Icon::Refresh, "Go back to the suggested name") {
        app.suggest_output_again();
    }
    if change {
        dialogs.open(Ask::Output, app);
    }
}

/// A raised note over the bottom of the panel.
fn toast(ui: &mut Ui, rail: Rect, app: &mut App, ux: &Ux) {
    let ctx = ui.ctx().clone();
    let id = Id::unique("toast");
    let mut dismiss = false;
    let Some(toast) = &app.toast else { return };
    let left = TOAST_TIME.saturating_sub(toast.shown.elapsed());
    let age = toast.shown.elapsed().as_secs_f32();
    // Rises over the first 200 ms and sinks over the last.
    let t = if ux.motion { (age / 0.2).min(left.as_secs_f32() / 0.2).clamp(0.0, 1.0) } else { 1.0 };
    if t < 1.0 {
        ctx.request_repaint();
    } else {
        ctx.request_repaint_after(left.saturating_sub(Duration::from_millis(200)));
    }
    let width = rail.width() - 32.0;
    let room = if toast.folder.is_some() { 116.0 } else { 88.0 };
    let galley = ui.painter().layout(toast.text.clone(), theme::text(14.0), ETCHED, width - room);
    let height = (galley.size().y + 24.0).max(56.0);
    let at = pos2(rail.left() + 10.0, rail.bottom() - height + 6.0 + (1.0 - t) * 24.0);
    egui::Area::new(id).order(egui::Order::Foreground).fixed_pos(at).show(&ctx, |ui| {
        ui.multiply_opacity(t);
        let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &toast.text));
        ux.reliefs.raised(ui.painter(), rect, 14.0, 2, 1.0);
        let color = match toast.kind {
            ToastKind::Success => VERIFIED,
            ToastKind::Error => FAULT,
            ToastKind::Info => LAMP,
        };
        let dot = pos2(rect.left() + 22.0, rect.center().y);
        ui.painter().circle_filled(dot, 8.0, alpha(color, 0.25));
        ui.painter().circle_filled(dot, 4.0, color);
        ui.painter().galley(pos2(rect.left() + 40.0, rect.center().y - galley.size().y / 2.0), galley, ETCHED);
        let close = Rect::from_min_size(pos2(rect.right() - 40.0, rect.center().y - 16.0), vec2(32.0, 32.0));
        let mut spot = ui.new_child(UiBuilder::new().id_salt("close").max_rect(close));
        if ux.button(&mut spot, Button::icon(Kind::IconFlat, Icon::Close, "Dismiss")).clicked() {
            dismiss = true;
        }
        if let Some(folder) = &toast.folder {
            let place = close.translate(vec2(-32.0, 0.0));
            let mut spot = ui.new_child(UiBuilder::new().id_salt("open").max_rect(place));
            if ux.button(&mut spot, Button::icon(Kind::IconFlat, Icon::Folder, "Open folder")).clicked() {
                platform::open_folder(folder);
                dismiss = true;
            }
        }
    });
    // Reading it keeps it there.
    let over = ctx.pointer_latest_pos().is_some_and(|p| Rect::from_min_size(at, vec2(width, height)).contains(p));
    if dismiss || left.is_zero() {
        app.toast = None;
    } else if over
        && t >= 1.0
        && let Some(toast) = &mut app.toast
    {
        toast.shown = Instant::now() - Duration::from_millis(2500);
    }
}
