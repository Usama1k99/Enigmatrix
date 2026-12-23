//! The window's own title bar, in place of the system's: the name, a strip to drag
//! the window by, and Mac-coloured buttons where Windows has them.

use eframe::egui::{
    self, Color32, ColorImage, Context, CursorIcon, Id, Painter, Pos2, Rect, ResizeDirection, Role, Sense, Shape,
    Stroke, TextureHandle, TextureOptions, Ui, ViewportCommand, WidgetInfo, pos2, vec2,
};

use super::relief::focus_ring;
use super::theme::{self, BENCH_LIT, BENCH_SHADE, DIM, ETCHED, LAMP, PATINA, WELL, alpha, mix};
use super::widgets::Ux;
use crate::platform;

pub const HEIGHT: f32 = 42.0;
/// How close to the window's edge a press resizes it, and how far that reaches round a corner.
const GRIP: f32 = 5.0;
const CORNER: f32 = 14.0;
/// Between the middles of two buttons.
const STEP: f32 = 27.0;
const RADIUS: f32 = 8.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Control {
    Minimize,
    Maximize,
    Close,
}

/// How the window sits on the screen.
#[derive(Clone, Copy)]
struct Placement {
    maximized: bool,
    fullscreen: bool,
    focused: bool,
}

impl Placement {
    fn of(ctx: &Context) -> Self {
        ctx.input(|i| Placement {
            maximized: i.viewport().maximized == Some(true),
            fullscreen: i.viewport().fullscreen == Some(true),
            focused: i.focused,
        })
    }
    fn fills_screen(self) -> bool {
        self.maximized || self.fullscreen
    }
    /// What the green button and a double click do.
    fn toggled(self) -> ViewportCommand {
        if self.fullscreen { ViewportCommand::Fullscreen(false) } else { ViewportCommand::Maximized(!self.maximized) }
    }
}

pub struct TitleBar {
    icon: Option<TextureHandle>,
    admin: bool,
    was_fullscreen: Option<bool>,
    rounded: Option<bool>,
}

impl TitleBar {
    pub fn new() -> Self {
        TitleBar { icon: None, admin: platform::is_admin(), was_fullscreen: None, rounded: None }
    }

    /// Round the window's corners, except where they'd show gaps at the screen's edges.
    pub fn shape(&mut self, ctx: &Context, frame: &eframe::Frame) {
        let round = !Placement::of(ctx).fills_screen();
        if self.rounded.replace(round) != Some(round) {
            platform::round_corners(frame, round);
        }
    }

    /// Draw this after everything else, so Tab reaches the window's buttons last.
    pub fn show(&mut self, ui: &mut Ui, window: Rect, margin: f32, ux: &Ux) {
        let ctx = ui.ctx().clone();
        let place = Placement::of(&ctx);
        if self.was_fullscreen.replace(place.fullscreen).is_some_and(|was| was != place.fullscreen) {
            // Has the window's shadow follow: none in fullscreen, where it would leave a line on top.
            ctx.send_viewport_cmd(ViewportCommand::Decorations(false));
        }
        let bar = Rect::from_min_size(window.min, vec2(window.width(), HEIGHT));

        let strip = ui.interact(bar, Id::unique("title bar"), Sense::click_and_drag());
        let from_grip = ctx.input(|i| i.pointer.press_origin()).is_some_and(|p| grip(window, p).is_some());
        if strip.double_clicked() {
            ctx.send_viewport_cmd(place.toggled());
        } else if strip.drag_started_by(egui::PointerButton::Primary)
            && !place.fullscreen
            && (place.maximized || !from_grip)
        {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }

        self.name(ui, bar, margin, place, ux);
        self.controls(ui, bar, margin, place, ux);
        if !place.fills_screen() {
            resize(&ctx, window);
        }
    }

    fn name(&mut self, ui: &Ui, bar: Rect, margin: f32, place: Placement, ux: &Ux) {
        let ctx = ui.ctx();
        let mut painter = ui.painter().clone();
        painter.multiply_opacity(ux.reveal(ctx, bar));
        let focus = ux.anim(ctx, Id::unique("title focus"), place.focused, 160.0);
        let mut at = pos2(bar.left() + margin + 6.0, bar.center().y);
        if self.icon.is_none() {
            self.icon = load_icon(ctx);
        }
        if let Some(icon) = &self.icon {
            let spot = Rect::from_center_size(at + vec2(10.0, 0.0), vec2(20.0, 20.0));
            let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            painter.image(icon.id(), spot, whole, Color32::WHITE.gamma_multiply(0.55 + 0.45 * focus));
            at.x += 30.0;
        }
        let name = painter.layout_no_wrap("Enigmatrix".into(), theme::bold(15.0), Color32::PLACEHOLDER);
        let width = name.size().x;
        painter.galley(at - vec2(0.0, name.size().y / 2.0), name, mix(PATINA, ETCHED, focus));
        if self.admin {
            let left = at + vec2(width + 10.0, 0.0);
            painter.text(left, egui::Align2::LEFT_CENTER, "Admin", theme::text(12.0), mix(DIM, LAMP, focus));
        }
    }

    fn controls(&self, ui: &mut Ui, bar: Rect, margin: f32, place: Placement, ux: &Ux) {
        let ctx = ui.ctx().clone();
        let well = Rect::from_min_max(
            pos2(bar.right() - margin - 3.0 * STEP - 10.0, bar.center().y - 15.0),
            pos2(bar.right() - margin, bar.center().y + 15.0),
        );
        ux.well(ui.painter(), well, 15.0, 1, WELL);
        // Like on a Mac, the signs show on all three when the pointer is over any.
        let over = ctx.pointer_hover_pos().is_some_and(|p| well.contains(p));
        let signs = ux.anim(&ctx, Id::unique("window signs"), over, 120.0);
        let awake = ux.anim(&ctx, Id::unique("window lamps"), over || place.focused, 160.0);

        for (i, control) in [Control::Minimize, Control::Maximize, Control::Close].into_iter().enumerate() {
            let center = pos2(well.left() + 5.0 + STEP * (i as f32 + 0.5), well.center().y);
            let mut area = Rect::from_center_size(center, vec2(STEP, well.height()));
            if place.fills_screen() {
                // Throwing the pointer at the top or the corner of the screen hits them.
                area.min.y = bar.top();
                if control == Control::Close {
                    area.max.x = bar.right();
                }
            }
            let (color, name) = match control {
                Control::Minimize => (theme::MINIMIZE, "Minimize"),
                Control::Maximize if place.fills_screen() => (theme::MAXIMIZE, "Restore"),
                Control::Maximize => (theme::MAXIMIZE, "Maximize"),
                Control::Close => (theme::CLOSE, "Close"),
            };
            let response = ui.interact(area, Id::unique("window button").with(i), Sense::click());
            response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
            let pressed = ux.anim(&ctx, response.id.with("press"), response.is_pointer_button_down_on(), 80.0);
            let hover = ux.anim(&ctx, response.id.with("hover"), response.hovered(), 120.0);
            let focus = ux.anim(&ctx, response.id.with("focus"), response.has_focus(), 120.0);

            let mut painter = ui.painter().clone();
            painter.multiply_opacity(ux.reveal(&ctx, well));
            let lit = mix(mix(color, Color32::WHITE, 0.12 * hover), BENCH_SHADE, 0.3 * pressed);
            let fill = mix(mix(BENCH_LIT, DIM, 0.4), lit, awake);
            painter.circle_filled(center, RADIUS + 2.5, alpha(color, 0.22 * hover * awake));
            painter.circle(center, RADIUS, fill, Stroke::new(1.0, mix(fill, BENCH_SHADE, 0.3)));
            sign(&painter, control, center, place.fills_screen(), alpha(mix(color, Color32::BLACK, 0.82), signs));
            focus_ring(&painter, Rect::from_center_size(center, vec2(14.0, 14.0)), 7.0, alpha(LAMP, 0.95 * focus));

            if response.clicked() {
                ctx.send_viewport_cmd(match control {
                    Control::Minimize => ViewportCommand::Minimized(true),
                    Control::Maximize => place.toggled(),
                    Control::Close => ViewportCommand::Close,
                });
            }
        }
    }
}

fn load_icon(ctx: &Context) -> Option<TextureHandle> {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../../assets/Enigmatrix.png")).ok()?;
    let image = ColorImage::from_rgba_unmultiplied([icon.width as usize, icon.height as usize], &icon.rgba);
    let smooth = TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..TextureOptions::LINEAR };
    Some(ctx.load_texture("title icon", image, smooth))
}

fn sign(painter: &Painter, control: Control, center: Pos2, restore: bool, color: Color32) {
    let stroke = Stroke::new(2.0, color);
    let at = |x: f32, y: f32| center + vec2(x, y);
    match control {
        Control::Minimize => {
            painter.line_segment([at(-4.2, 0.0), at(4.2, 0.0)], stroke);
        }
        Control::Close => {
            painter.line_segment([at(-3.1, -3.1), at(3.1, 3.1)], stroke);
            painter.line_segment([at(-3.1, 3.1), at(3.1, -3.1)], stroke);
        }
        // Two corners, pointing apart to grow and together to shrink.
        Control::Maximize => {
            for side in [-1.0, 1.0] {
                let (tip, arm) = if restore { (0.7, 4.6) } else { (3.7, -5.2) };
                let corner = at(side * tip, -side * tip);
                let points = vec![corner, corner + vec2(side * arm, 0.0), corner + vec2(0.0, -side * arm)];
                painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
            }
        }
    }
}

/// Which way a press at `p` resizes the window, if it's on the edge.
fn grip(window: Rect, p: Pos2) -> Option<ResizeDirection> {
    let near = |reach: f32| {
        let inner = window.shrink(reach);
        (p.y < inner.top(), p.y >= inner.bottom(), p.x < inner.left(), p.x >= inner.right())
    };
    let (top, bottom, left, right) = near(GRIP);
    if !(top || bottom || left || right) {
        return None;
    }
    // On an edge, the corners reach further along it.
    let (up, down, west, east) = near(CORNER);
    Some(match (up, down, west, east) {
        (true, _, true, _) => ResizeDirection::NorthWest,
        (true, _, _, true) => ResizeDirection::NorthEast,
        (_, true, true, _) => ResizeDirection::SouthWest,
        (_, true, _, true) => ResizeDirection::SouthEast,
        _ if top => ResizeDirection::North,
        _ if bottom => ResizeDirection::South,
        _ if left => ResizeDirection::West,
        _ => ResizeDirection::East,
    })
}

/// Without a system frame, the window's edges are ours to handle too.
fn resize(ctx: &Context, window: Rect) {
    let Some(direction) = ctx.pointer_hover_pos().and_then(|p| grip(window, p)) else { return };
    let (pressed, held) = ctx.input(|i| (i.pointer.primary_pressed(), i.pointer.any_down()));
    if pressed {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
    } else if held {
        // Something else is being dragged past the edge.
        return;
    }
    ctx.set_cursor_icon(match direction {
        ResizeDirection::North | ResizeDirection::South => CursorIcon::ResizeVertical,
        ResizeDirection::East | ResizeDirection::West => CursorIcon::ResizeHorizontal,
        ResizeDirection::NorthEast | ResizeDirection::SouthWest => CursorIcon::ResizeNeSw,
        ResizeDirection::NorthWest | ResizeDirection::SouthEast => CursorIcon::ResizeNwSe,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Event, Modifiers, PointerButton, RawInput, ViewportId};

    /// The title bar alone in a window, driven by a made-up pointer.
    struct Window {
        ctx: Context,
        bar: TitleBar,
        place: Placement,
        time: f64,
    }

    impl Window {
        fn new(maximized: bool, fullscreen: bool) -> Self {
            let ctx = Context::default();
            theme::install(&ctx);
            let place = Placement { maximized, fullscreen, focused: true };
            let mut window = Window { ctx, bar: TitleBar::new(), place, time: 0.0 };
            window.frame(vec![]);
            window.frame(vec![]);
            window
        }

        fn width(&self) -> f32 {
            if self.place.fills_screen() { 1920.0 } else { 1200.0 }
        }

        fn frame(&mut self, events: Vec<Event>) -> Vec<ViewportCommand> {
            self.time += 0.02;
            let area = Rect::from_min_size(Pos2::ZERO, vec2(self.width(), 830.0));
            let time = Some(self.time);
            let mut input = RawInput { screen_rect: Some(area), time, events, focused: true, ..Default::default() };
            let info = input.viewports.entry(ViewportId::ROOT).or_default();
            info.maximized = Some(self.place.maximized);
            info.fullscreen = Some(self.place.fullscreen);
            let ux = Ux { reliefs: Default::default(), motion: false, launch: None };
            let mut output = self.ctx.run_ui(input, |ui| self.bar.show(ui, area, 22.0, &ux));
            output.textures_delta.clear();
            output.viewport_output.remove(&ViewportId::ROOT).map(|v| v.commands).unwrap_or_default()
        }

        fn button(pos: Pos2, pressed: bool) -> Event {
            Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }
        }

        fn click(&mut self, x: f32, y: f32) -> Vec<ViewportCommand> {
            let p = pos2(x, y);
            let mut commands = self.frame(vec![Event::PointerMoved(p)]);
            commands.extend(self.frame(vec![Self::button(p, true)]));
            commands.extend(self.frame(vec![Self::button(p, false)]));
            commands
        }

        fn drag(&mut self, x: f32, y: f32) -> Vec<ViewportCommand> {
            let p = pos2(x, y);
            let mut commands = self.frame(vec![Event::PointerMoved(p)]);
            commands.extend(self.frame(vec![Self::button(p, true)]));
            commands.extend(self.frame(vec![Event::PointerMoved(p + vec2(30.0, 12.0))]));
            commands
        }
    }

    /// The middle of the button this many places from the right.
    fn from_right(window: &Window, places: f32) -> f32 {
        window.width() - 22.0 - 5.0 - STEP * (places + 0.5)
    }

    #[test]
    fn buttons() {
        use ViewportCommand::{Close, Fullscreen, Maximized, Minimized};
        for (maximized, fullscreen, green) in
            [(false, false, Maximized(true)), (true, false, Maximized(false)), (false, true, Fullscreen(false))]
        {
            for (places, command) in [(2.0, Minimized(true)), (1.0, green), (0.0, Close)] {
                let mut window = Window::new(maximized, fullscreen);
                let x = from_right(&window, places);
                assert_eq!(window.click(x, 21.0), [command], "{maximized} {fullscreen}");
            }
        }
        // The very corner of the screen closes, but only when the window reaches it.
        assert_eq!(Window::new(true, false).click(1919.0, 0.0), [Close]);
        let resize = ViewportCommand::BeginResize(ResizeDirection::NorthEast);
        assert_eq!(Window::new(false, false).click(1199.0, 0.0), [resize]);
    }

    #[test]
    fn dragging_and_double_click() {
        assert_eq!(Window::new(false, false).drag(600.0, 20.0), [ViewportCommand::StartDrag]);
        assert_eq!(Window::new(true, false).drag(600.0, 0.0), [ViewportCommand::StartDrag]);
        assert_eq!(Window::new(false, true).drag(600.0, 20.0), []);
        let resize = ViewportCommand::BeginResize(ResizeDirection::North);
        assert_eq!(Window::new(false, false).drag(600.0, 1.0), [resize]);
        let mut window = Window::new(false, false);
        assert_eq!(window.click(600.0, 20.0), []);
        assert_eq!(window.click(600.0, 20.0), [ViewportCommand::Maximized(true)]);
    }

    #[test]
    fn edges_and_corners() {
        let window = Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 830.0));
        let at = |x, y| grip(window, pos2(x, y));
        assert_eq!(at(600.0, 400.0), None);
        // Inside a corner but off the edges.
        assert_eq!(at(10.0, 10.0), None);
        assert_eq!(at(600.0, 1.0), Some(ResizeDirection::North));
        assert_eq!(at(600.0, 829.0), Some(ResizeDirection::South));
        assert_eq!(at(1.0, 400.0), Some(ResizeDirection::West));
        assert_eq!(at(1199.0, 400.0), Some(ResizeDirection::East));
        assert_eq!(at(10.0, 1.0), Some(ResizeDirection::NorthWest));
        assert_eq!(at(1199.0, 10.0), Some(ResizeDirection::NorthEast));
        assert_eq!(at(1.0, 825.0), Some(ResizeDirection::SouthWest));
        assert_eq!(at(1190.0, 829.0), Some(ResizeDirection::SouthEast));
    }
}
