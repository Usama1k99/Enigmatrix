//! The window: the title bar, the bench, the panel and the terminal.

mod console;
mod icons;
mod rail;
mod relief;
pub mod theme;
mod titlebar;
mod widgets;

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use eframe::egui::{self, Key, Modifiers, Rect, Ui, ViewportCommand, pos2, vec2};

use self::console::{Console, prompt_id};
use self::rail::{FOLDED, Rail, WIDTH};
use self::titlebar::TitleBar;
use self::widgets::Ux;
use crate::app::{App, WindowRequest};
use crate::jobs::Wake;
use crate::services::Op;
use crate::settings::{UiMode, WindowMode};
use crate::terminal::completer::quote;

/// The opening animation's length, in milliseconds.
const LAUNCH: f32 = 780.0;

pub enum Ask {
    Input,
    Output,
    /// Where the results of several files go.
    OutputFolder,
    RsaKey,
    RsaFolder {
        then_new_pair: bool,
    },
}

/// System file dialogs, on their own thread so the window keeps drawing.
pub struct Dialogs {
    open: Option<(Ask, Receiver<Vec<PathBuf>>)>,
    wake: Wake,
}

impl Dialogs {
    fn open(&mut self, ask: Ask, app: &App) {
        if self.open.is_some() {
            return;
        }
        let dialog = rfd::FileDialog::new();
        let first = app.many.as_ref().and_then(|m| m.items.first()).map(|i| &i.path);
        let input_folder = app.input.as_ref().map(|i| &i.path).or(first).and_then(|path| path.parent());
        let pick: Box<dyn FnOnce() -> Vec<PathBuf> + Send> = match ask {
            Ask::Input => {
                let dialog =
                    dialog.set_title("Choose one or more files").set_directory(input_folder.unwrap_or(&app.cwd));
                Box::new(move || dialog.pick_files().unwrap_or_default())
            }
            Ask::OutputFolder => {
                let folder = app.many.as_ref().and_then(|m| m.to.as_deref()).or(input_folder);
                let dialog = dialog.set_title("Choose a folder for the results");
                let dialog = dialog.set_directory(folder.unwrap_or(&app.cwd));
                Box::new(move || dialog.pick_folder().into_iter().collect())
            }
            Ask::Output => {
                let mut dialog = dialog.set_title("Save as");
                if let Some(output) = &app.output {
                    dialog = dialog.set_file_name(crate::paths::file_name(output));
                    dialog = dialog.set_directory(output.parent().unwrap_or(&app.cwd));
                }
                Box::new(move || dialog.save_file().into_iter().collect())
            }
            Ask::RsaKey => {
                let chosen = app.rsa_file.as_deref().map(Path::new).and_then(Path::parent).filter(|p| p.is_absolute());
                let folder = chosen.or(app.settings.rsa_folder().filter(|f| f.is_dir())).or(input_folder);
                let dialog = dialog.set_title("Choose an RSA key").set_directory(folder.unwrap_or(&app.cwd));
                let dialog = dialog.add_filter("RSA keys (*.pem)", &["pem"]).add_filter("All files", &["*"]);
                Box::new(move || dialog.pick_file().into_iter().collect())
            }
            Ask::RsaFolder { .. } => {
                let folder = app.settings.rsa_folder().unwrap_or(&app.cwd);
                let dialog = dialog.set_title("Choose the RSA key folder").set_directory(folder);
                Box::new(move || dialog.pick_folder().into_iter().collect())
            }
        };
        let (sender, receiver) = mpsc::channel();
        let wake = self.wake.clone();
        let run = move || {
            let _ = sender.send(pick());
            wake();
        };
        // macOS only allows dialogs on the main thread.
        if cfg!(target_os = "macos") {
            run()
        } else {
            drop(std::thread::spawn(run))
        }
        self.open = Some((ask, receiver));
    }

    fn poll(&mut self, app: &mut App) {
        let Some((ask, receiver)) = self.open.take() else { return };
        let paths = match receiver.try_recv() {
            Err(mpsc::TryRecvError::Empty) => {
                self.open = Some((ask, receiver));
                return;
            }
            Ok(paths) => paths,
            Err(_) => return,
        };
        let Some(path) = paths.first().cloned() else { return };
        match ask {
            Ask::Input => app.use_paths(paths),
            Ask::OutputFolder => app.use_output_folder(Some(&path)),
            Ask::Output => app.use_output(&path),
            Ask::RsaKey => app.use_rsa_file(&path),
            Ask::RsaFolder { then_new_pair } => match app.set_rsa_folder(&path) {
                Ok(()) => {
                    app.screen.muted(format!("RSA folder: {}", path.display()));
                    if then_new_pair {
                        app.panel.pair_name = Some(String::new());
                    }
                }
                Err(problem) => app.panel.problems = vec![problem],
            },
        }
    }
}

pub struct View {
    app: App,
    files: Vec<PathBuf>,
    ux: Ux,
    title: TitleBar,
    rail: Rail,
    console: Console,
    dialogs: Dialogs,
    started: Option<Instant>,
    last_frame: Instant,
    mode: UiMode,
}

impl View {
    /// `file` is chosen once the terminal has said hello.
    pub fn new(app: App, wake: Wake, files: Vec<PathBuf>) -> Self {
        View {
            ux: Ux { reliefs: Default::default(), motion: app.motion, launch: Some(0.0) },
            mode: app.ui_mode,
            app,
            files,
            title: TitleBar::new(),
            rail: Rail::default(),
            console: Console::default(),
            dialogs: Dialogs { open: None, wake },
            started: None,
            last_frame: Instant::now(),
        }
    }

    /// The surfaces rise once, then the terminal says hello.
    fn launch(&mut self, ctx: &egui::Context) {
        let Some(launch) = &mut self.ux.launch else { return };
        *launch = self.started.get_or_insert_with(Instant::now).elapsed().as_secs_f32() * 1000.0;
        if *launch >= LAUNCH || !self.ux.motion {
            self.ux.launch = None;
            self.app.welcome();
            let files = std::mem::take(&mut self.files);
            if !files.is_empty() {
                self.app.use_paths(files);
            }
            ctx.memory_mut(|m| m.request_focus(prompt_id()));
        }
        ctx.request_repaint();
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let pressed = |key| ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, key));
        let app = &mut self.app;
        if pressed(Key::O) {
            self.dialogs.open(Ask::Input, app);
        }
        for (key, op) in [(Key::E, Op::Encrypt), (Key::D, Op::Decrypt)] {
            if pressed(key) && !app.busy() && app.has_input() {
                app.ui_mode = UiMode::Gui;
                app.panel_start(op);
            }
        }
        if pressed(Key::T) {
            app.ui_mode = if app.ui_mode == UiMode::Gui { UiMode::Terminal } else { UiMode::Gui };
        }
        if pressed(Key::K) {
            ctx.memory_mut(|m| m.request_focus(prompt_id()));
        }
    }

    fn dropped(&mut self, ctx: &egui::Context) {
        let paths: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_owned()).collect());
        let app = &mut self.app;
        match app.ui_mode {
            _ if paths.is_empty() => {}
            UiMode::Gui => app.use_paths(paths),
            UiMode::Terminal => {
                let words: Vec<_> = paths.iter().map(|p| quote(&p.to_string_lossy())).collect();
                app.prompt.insert(&(words.join(" ") + " "));
                ctx.memory_mut(|m| m.request_focus(prompt_id()));
            }
        }
    }

    fn window_requests(&mut self, ctx: &egui::Context) {
        for request in std::mem::take(&mut self.app.window) {
            let send = |command| ctx.send_viewport_cmd(command);
            match request {
                WindowRequest::Close => send(ViewportCommand::Close),
                WindowRequest::Mode(mode) => {
                    send(ViewportCommand::Fullscreen(mode == WindowMode::Fullscreen));
                    send(ViewportCommand::Maximized(mode == WindowMode::Maximize));
                    if let Some(size) = window_size(mode) {
                        send(ViewportCommand::InnerSize(size));
                    }
                }
            }
        }
    }
}

/// Sizes include our own title bar.
pub fn window_size(mode: WindowMode) -> Option<egui::Vec2> {
    match mode {
        WindowMode::Normal => Some(vec2(1200.0, 830.0)),
        WindowMode::Small => Some(vec2(1200.0, 730.0)),
        _ => None,
    }
}

impl eframe::App for View {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.dialogs.poll(&mut self.app);
        self.app.poll();
        self.ux.motion = self.app.motion;
        self.launch(ctx);
        let now = Instant::now();
        let since = now - std::mem::replace(&mut self.last_frame, now);
        if self.app.screen.typing() {
            self.app.screen.advance(since.as_secs_f32().min(0.05));
            ctx.request_repaint();
        }
        if self.app.job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(33));
        }
        if ctx.input(|i| i.focused && i.events.iter().any(|e| matches!(e, egui::Event::WindowFocused(true)))) {
            // Keys may have been added or removed meanwhile.
            self.app.refresh_keys();
        }
        self.window_requests(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.title.shape(&ctx, frame);
        self.shortcuts(&ctx);
        self.dropped(&ctx);
        let window = ctx.content_rect();
        ui.painter().rect_filled(window, 0.0, theme::BENCH);
        const MARGIN: f32 = 22.0;
        let top = window.top() + titlebar::HEIGHT + 4.0;
        let area = Rect::from_min_max(pos2(window.left() + MARGIN, top), window.max - vec2(MARGIN, 20.0));
        let app = &mut self.app;
        if std::mem::replace(&mut self.mode, app.ui_mode) != app.ui_mode && app.ui_mode == UiMode::Terminal {
            ctx.memory_mut(|m| m.request_focus(prompt_id()));
        }
        let open = self.ux.slide(&ctx, egui::Id::unique("rail width"), app.ui_mode == UiMode::Gui, 260.0);
        let width = FOLDED + (WIDTH - FOLDED) * open;
        let rail = Rect::from_min_size(area.min, vec2(width, area.height()));
        let terminal = Rect::from_min_max(pos2(rail.right() + 18.0, area.top()), area.max);
        self.rail.show(ui, rail, app, &self.ux, &mut self.dialogs);
        self.console.show(ui, terminal, app, &self.ux);
        self.title.show(ui, window, MARGIN, &self.ux);
    }

    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        theme::BENCH.to_normalized_gamma_f32()
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.app.shut_down();
    }
}
