//! Enigmatrix, the desktop app. `Enigmatrix <file>` opens with that file chosen.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod bulk;
mod jobs;
mod paths;
mod platform;
mod services;
mod settings;
mod terminal;
#[cfg(test)]
mod tests;
mod ui;

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{SystemTheme, ViewportBuilder, ViewportCommand, vec2};

use crate::app::{App, WindowRequest};
use crate::settings::{Settings, WindowMode};

fn main() -> eframe::Result {
    platform::set_app_id();
    let settings = Settings::load(Settings::default_path());
    let title = if platform::is_admin() { "(Admin) Enigmatrix" } else { "Enigmatrix" };
    let mut viewport = ViewportBuilder::default()
        .with_title(title)
        .with_app_id("enigmatrix")
        // `ui::titlebar` draws its own.
        .with_decorations(false)
        .with_min_inner_size(vec2(960.0, 650.0))
        .with_inner_size(vec2(1200.0, 830.0));
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../assets/Enigmatrix.png")) {
        viewport = viewport.with_icon(icon);
    }
    viewport = match settings.window_mode() {
        WindowMode::Maximize => viewport.with_maximized(true),
        mode => viewport.with_inner_size(ui::window_size(mode).unwrap_or(vec2(1200.0, 830.0))),
    };
    let options = eframe::NativeOptions { viewport, centered: true, ..Default::default() };
    eframe::run_native(
        "Enigmatrix",
        options,
        Box::new(|cc| {
            ui::theme::install(&cc.egui_ctx);
            cc.egui_ctx.send_viewport_cmd(ViewportCommand::SetTheme(SystemTheme::Dark));
            let ctx = cc.egui_ctx.clone();
            let wake: jobs::Wake = Arc::new(move || ctx.request_repaint());
            let cwd = std::env::current_dir().unwrap_or_default();
            let mut app = App::new(settings, cwd, wake.clone());
            if app.settings.window_mode() == WindowMode::Fullscreen {
                // Asking for it before the window exists leaves it at its normal size.
                app.window.push(WindowRequest::Mode(WindowMode::Fullscreen));
            }
            let files = std::env::args_os().skip(1).map(PathBuf::from).collect();
            Ok(Box::new(ui::View::new(app, wake, files)))
        }),
    )
}
