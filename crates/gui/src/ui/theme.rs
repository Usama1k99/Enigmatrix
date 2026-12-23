//! The "cipher bench" look: one gunmetal slab, one lamp accent.
//! Things you press stick out, things that hold data sink in.

use std::sync::Arc;

use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, FontId, Stroke};

use crate::terminal::screen::Style;

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

pub const BENCH: Color32 = hex(0x262B33);
pub const BENCH_LIT: Color32 = hex(0x353C49);
pub const BENCH_SHADE: Color32 = hex(0x15181D);
pub const WELL: Color32 = hex(0x1F232A);
/// Main text.
pub const ETCHED: Color32 = hex(0xD9E0E8);
/// Secondary text.
pub const PATINA: Color32 = hex(0x8E99A8);
pub const DIM: Color32 = hex(0x5D6673);
/// The only accent: lit, focused, in progress.
pub const LAMP: Color32 = hex(0xF2BE4E);
pub const VERIFIED: Color32 = hex(0x7CCFA8);
pub const FAULT: Color32 = hex(0xE5696B);

// The window's buttons, as on a Mac.
pub const CLOSE: Color32 = hex(0xFF5F57);
pub const MINIMIZE: Color32 = hex(0xFEBC2E);
pub const MAXIMIZE: Color32 = hex(0x28C840);

// The terminal keeps the original phosphor palette.
pub const CRT_GLASS: Color32 = hex(0x020503);
pub const CRT_TEXT: Color32 = hex(0x00FF00);
pub const CRT_BRIGHT: Color32 = hex(0xB9FFB9);
pub const CRT_MUTED: Color32 = hex(0x00B32D);
pub const CRT_DIM: Color32 = hex(0x0B6B22);
pub const CRT_SELECTION: Color32 = hex(0x005500);
pub const CRT_ERROR: Color32 = hex(0xFF5C5C);
pub const CRT_AMBER: Color32 = hex(0xFFC24A);

pub fn crt(style: Style) -> Color32 {
    match style {
        Style::Plain | Style::Prompt => CRT_TEXT,
        Style::Muted => CRT_MUTED,
        Style::Dim => CRT_DIM,
        Style::Amber => CRT_AMBER,
        Style::Error => CRT_ERROR,
        Style::Success | Style::Path | Style::Head => CRT_BRIGHT,
    }
}

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    a.lerp_to_gamma(b, t.clamp(0.0, 1.0))
}

pub fn alpha(color: Color32, a: f32) -> Color32 {
    color.gamma_multiply(a.clamp(0.0, 1.0))
}

pub fn text(size: f32) -> FontId {
    FontId::proportional(size)
}
pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}
pub fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::empty();
    let files: [(&str, &'static [u8]); 3] = [
        ("regular", include_bytes!("../../assets/fonts/Geist-Regular.ttf")),
        ("bold", include_bytes!("../../assets/fonts/Geist-SemiBold.ttf")),
        ("mono", include_bytes!("../../assets/fonts/GeistMono-Regular.ttf")),
    ];
    for (name, bytes) in files {
        fonts.font_data.insert(name.into(), Arc::new(FontData::from_static(bytes)));
    }
    let list = |names: &[&str]| names.iter().map(|n| n.to_string()).collect();
    fonts.families.insert(FontFamily::Proportional, list(&["regular", "mono"]));
    fonts.families.insert(FontFamily::Name("bold".into()), list(&["bold", "mono"]));
    fonts.families.insert(FontFamily::Monospace, list(&["mono", "regular"]));
    ctx.set_fonts(fonts);

    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(0.0, 6.0);
        style.spacing.scroll = egui::style::ScrollStyle {
            bar_width: 8.0,
            floating: true,
            floating_width: 4.0,
            floating_allocated_width: 0.0,
            foreground_color: true,
            ..egui::style::ScrollStyle::floating()
        };
        let v = &mut style.visuals;
        v.panel_fill = BENCH;
        v.window_fill = WELL;
        v.window_stroke = Stroke::new(1.0, BENCH_LIT);
        v.extreme_bg_color = WELL;
        v.override_text_color = Some(ETCHED);
        v.selection.bg_fill = alpha(LAMP, 0.35);
        v.selection.stroke = Stroke::new(1.0, ETCHED);
        v.text_cursor.stroke = Stroke::new(2.0, LAMP);
        v.widgets.inactive.fg_stroke.color = DIM;
        v.widgets.hovered.fg_stroke.color = PATINA;
        v.widgets.active.fg_stroke.color = PATINA;
    });
}
