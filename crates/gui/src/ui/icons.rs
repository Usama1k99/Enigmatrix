//! Line icons on a 24×24 grid, drawn as strokes so they're sharp at any scale.

use std::f32::consts::TAU;

use eframe::egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Eye,
    EyeOff,
    Refresh,
    Copy,
    Edit,
    Folder,
    Add,
    File,
    Lock,
    Terminal,
    Panel,
    Close,
}

enum Part {
    /// Joined points.
    Line(&'static [(f32, f32)]),
    /// Centre, radii, and the start and end in turns.
    Arc((f32, f32), (f32, f32), (f32, f32)),
}
use Part::{Arc, Line};

fn parts(icon: Icon) -> &'static [Part] {
    match icon {
        Icon::Eye => &[
            Arc((12.0, 17.5), (11.5, 11.5), (0.578, 0.922)),
            Arc((12.0, 6.5), (11.5, 11.5), (0.078, 0.422)),
            Arc((12.0, 12.0), (3.0, 3.0), (0.0, 1.0)),
        ],
        Icon::EyeOff => &[
            Arc((12.0, 17.5), (11.5, 11.5), (0.578, 0.922)),
            Arc((12.0, 6.5), (11.5, 11.5), (0.078, 0.422)),
            Arc((12.0, 12.0), (3.0, 3.0), (0.0, 1.0)),
            Line(&[(4.0, 20.0), (20.0, 4.0)]),
        ],
        Icon::Refresh => &[Arc((12.0, 12.0), (8.0, 8.0), (0.0, 0.82)), Line(&[(20.0, 3.5), (18.2, 7.4), (14.2, 6.2)])],
        Icon::Copy => &[
            Line(&[(9.0, 9.0), (20.0, 9.0), (20.0, 21.0), (9.0, 21.0), (9.0, 9.0)]),
            Line(&[(5.5, 15.0), (4.0, 15.0), (4.0, 3.0), (15.0, 3.0), (15.0, 5.5)]),
        ],
        Icon::Edit => &[
            Line(&[(4.0, 20.0), (5.0, 15.5), (16.5, 4.0), (20.0, 7.5), (8.5, 19.0), (4.0, 20.0)]),
            Line(&[(14.0, 6.5), (17.5, 10.0)]),
        ],
        Icon::Folder => {
            &[Line(&[(3.0, 5.0), (9.0, 5.0), (11.5, 8.0), (21.0, 8.0), (21.0, 19.0), (3.0, 19.0), (3.0, 5.0)])]
        }
        Icon::Add => &[Line(&[(12.0, 5.0), (12.0, 19.0)]), Line(&[(5.0, 12.0), (19.0, 12.0)])],
        Icon::File => &[
            Line(&[(14.0, 3.0), (5.0, 3.0), (5.0, 21.0), (19.0, 21.0), (19.0, 8.0), (14.0, 3.0)]),
            Line(&[(14.0, 3.0), (14.0, 8.0), (19.0, 8.0)]),
        ],
        Icon::Lock => &[
            Line(&[(5.0, 11.0), (19.0, 11.0), (19.0, 21.0), (5.0, 21.0), (5.0, 11.0)]),
            Line(&[(8.0, 11.0), (8.0, 7.5)]),
            Arc((12.0, 7.5), (4.0, 4.0), (0.5, 1.0)),
            Line(&[(16.0, 7.5), (16.0, 11.0)]),
        ],
        Icon::Terminal => &[Line(&[(5.0, 6.0), (11.0, 12.0), (5.0, 18.0)]), Line(&[(13.0, 18.0), (20.0, 18.0)])],
        Icon::Panel => {
            &[Line(&[(3.0, 4.5), (21.0, 4.5), (21.0, 19.5), (3.0, 19.5), (3.0, 4.5)]), Line(&[(9.5, 4.5), (9.5, 19.5)])]
        }
        Icon::Close => &[Line(&[(6.0, 6.0), (18.0, 18.0)]), Line(&[(18.0, 6.0), (6.0, 18.0)])],
    }
}

pub fn paint(painter: &Painter, icon: Icon, center: Pos2, size: f32, color: Color32) {
    let scale = size / 24.0;
    let area = Rect::from_center_size(center, vec2(size, size));
    let place = |x: f32, y: f32| area.min + vec2(x, y) * scale;
    let stroke = Stroke::new((1.9 * scale).max(1.2), color);
    for part in parts(icon) {
        let points: Vec<Pos2> = match part {
            Line(points) => points.iter().map(|(x, y)| place(*x, *y)).collect(),
            Arc(center, radii, (from, to)) => (0..=24)
                .map(|i| {
                    let angle = TAU * (from + (to - from) * i as f32 / 24.0);
                    let p = pos2(center.0 + radii.0 * angle.cos(), center.1 + radii.1 * angle.sin());
                    place(p.x, p.y)
                })
                .collect(),
        };
        painter.add(Shape::line(points, stroke));
    }
}
