//! Raised and sunken surfaces. Each shadow shape is blurred once into a small
//! texture and stretched from its middle to any size, so drawing one is a few triangles.

use std::cell::RefCell;
use std::collections::HashMap;

use eframe::egui::epaint::{Mesh, PathShape, PathStroke, Vertex};
use eframe::egui::{
    self, Color32, ColorImage, Painter, Pos2, Rect, Shape, TextureHandle, TextureOptions, Vec2, pos2, vec2,
};

use super::theme::{BENCH, BENCH_LIT, BENCH_SHADE, ETCHED, WELL, alpha, mix};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Cast {
    /// Around the shape.
    Outer,
    /// Inside it, from its rim, moved this far right and down.
    Inner(i32),
}

#[derive(PartialEq, Eq, Hash)]
struct Key {
    cast: Cast,
    size: [i32; 2],
    radius: i32,
    blur: i32,
    /// Pixels per point, in 1/64.
    scale: i32,
}

#[derive(Default)]
pub struct Reliefs(RefCell<HashMap<Key, TextureHandle>>);

struct Depth {
    offset: f32,
    blur: f32,
    light: f32,
    dark: f32,
}

const fn raise(level: u8) -> Depth {
    match level {
        2 => Depth { offset: 5.0, blur: 12.0, light: 0.60, dark: 0.85 },
        _ => Depth { offset: 3.0, blur: 7.0, light: 0.55, dark: 0.75 },
    }
}
const fn sink(level: u8) -> Depth {
    match level {
        2 => Depth { offset: 4.0, blur: 10.0, light: 0.40, dark: 0.90 },
        _ => Depth { offset: 2.0, blur: 5.0, light: 0.45, dark: 0.85 },
    }
}

impl Reliefs {
    /// A surface standing out of the bench by `amount`, 0 to 1.
    pub fn raised(&self, painter: &Painter, rect: Rect, radius: f32, level: u8, amount: f32) {
        let amount = amount.clamp(0.0, 1.2);
        let depth = raise(level);
        if amount > 0.01 {
            let shift = Vec2::splat(depth.offset * amount);
            let opacity = amount.min(1.0);
            let dark = alpha(BENCH_SHADE, depth.dark * opacity);
            let light = alpha(BENCH_LIT, depth.light * opacity);
            self.shadow(painter, rect.translate(shift), radius, depth.blur, Cast::Outer, dark, false);
            self.shadow(painter, rect.translate(-shift), radius, depth.blur, Cast::Outer, light, false);
        }
        let from = mix(BENCH, BENCH_LIT, 0.35 * amount);
        let to = mix(BENCH, BENCH_SHADE, 0.18 * amount);
        fill(painter, rect, radius, from, to);
        edge(painter, rect, radius, alpha(mix(BENCH_LIT, ETCHED, 0.12), 0.9), alpha(BENCH_SHADE, 0.7));
    }

    /// A well sunk into the bench.
    pub fn sunken(&self, painter: &Painter, rect: Rect, radius: f32, level: u8, amount: f32, color: Color32) {
        fill(painter, rect, radius, color, color);
        let depth = sink(level);
        let amount = amount.clamp(0.0, 1.0);
        if amount > 0.01 {
            let cast = Cast::Inner(depth.offset as i32);
            let dark = alpha(BENCH_SHADE, depth.dark * amount);
            let light = alpha(BENCH_LIT, depth.light * amount);
            self.shadow(painter, rect, radius, depth.blur, cast, dark, false);
            self.shadow(painter, rect, radius, depth.blur, cast, light, true);
        }
        edge(painter, rect, radius, alpha(BENCH_SHADE, 0.9), alpha(BENCH_LIT, 0.9));
    }

    /// Raised above 0, sunken below, flat at 0.
    pub fn at_depth(&self, painter: &Painter, rect: Rect, radius: f32, depth: f32, level: u8) {
        if depth >= 0.0 {
            self.raised(painter, rect, radius, level, depth);
        } else {
            self.sunken(painter, rect, radius, 1, -depth, mix(WELL, BENCH, 0.4));
        }
    }

    #[expect(clippy::too_many_arguments)]
    fn shadow(
        &self,
        painter: &Painter,
        rect: Rect,
        radius: f32,
        blur: f32,
        cast: Cast,
        color: Color32,
        mirrored: bool,
    ) {
        let radius = radius.min(rect.width() / 2.0).min(rect.height() / 2.0);
        // Beyond this, only the straight middle grows. It's odd, so there's one texel to stretch.
        let enough = 2 * (radius + 2.0 * blur).ceil() as i32 + 5;
        let size = [rect.width(), rect.height()].map(|side| (side.round() as i32).clamp(1, enough));
        let ppp = painter.pixels_per_point();
        let key = Key { cast, size, radius: radius.round() as i32, blur: blur as i32, scale: (ppp * 64.0) as i32 };
        let mut cache = self.0.borrow_mut();
        if cache.len() > 400 {
            // Only while something is being resized through many small sizes.
            cache.clear();
        }
        let texture = cache.entry(key).or_insert_with(|| {
            let image = shadow_image(cast, size, radius, blur, ppp);
            painter.ctx().load_texture("relief", image, TextureOptions::LINEAR)
        });
        let pad = if cast == Cast::Outer { margin(blur) as f32 } else { 0.0 };
        let area = rect.expand(pad);
        let texels = vec2(size[0] as f32, size[1] as f32) + Vec2::splat(2.0 * pad);
        painter.add(nine_slice(texture.id(), area, texels, color, mirrored));
    }
}

fn margin(blur: f32) -> i32 {
    blur as i32 + 2
}

fn nine_slice(texture: egui::TextureId, area: Rect, texels: Vec2, color: Color32, mirrored: bool) -> Mesh {
    let mut mesh = Mesh::with_texture(texture);
    let stops = |from: f32, to: f32, texels: f32| {
        let corner = (texels.min(to - from) - 1.0).max(0.0) / 2.0;
        let share = corner / texels;
        [(from, 0.0), (from + corner, share), (to - corner, 1.0 - share), (to, 1.0)]
    };
    let flip = |t: f32| if mirrored { 1.0 - t } else { t };
    for (y, v) in stops(area.top(), area.bottom(), texels.y) {
        for (x, u) in stops(area.left(), area.right(), texels.x) {
            mesh.vertices.push(Vertex { pos: pos2(x, y), uv: pos2(flip(u), flip(v)), color });
        }
    }
    for row in 0..3 {
        for column in 0..3 {
            let a = row * 4 + column;
            mesh.add_triangle(a, a + 1, a + 4);
            mesh.add_triangle(a + 1, a + 5, a + 4);
        }
    }
    mesh
}

/// How much of the pixel at `p` a rounded rectangle covers.
fn coverage(p: Vec2, half: Vec2, radius: f32) -> f32 {
    let q = p.abs() - half + Vec2::splat(radius);
    let distance = q.max(Vec2::ZERO).length() + q.x.max(q.y).min(0.0) - radius;
    (0.5 - distance).clamp(0.0, 1.0)
}

fn shadow_image(cast: Cast, size: [i32; 2], radius: f32, blur: f32, ppp: f32) -> ColorImage {
    let pad = margin(blur) + if let Cast::Inner(offset) = cast { 2 * offset } else { 0 };
    let to_pixels = |points: i32| (points as f32 * ppp).round() as usize;
    let (w, h, pad) = (to_pixels(size[0]), to_pixels(size[1]), to_pixels(pad));
    let (full_w, full_h) = (w + 2 * pad, h + 2 * pad);
    let half = vec2(w as f32, h as f32) / 2.0;
    let radius = radius * ppp;
    let at = |i: usize, shift: f32| {
        let (x, y) = ((i % full_w) as f32, (i / full_w) as f32);
        let center = vec2(full_w as f32, full_h as f32) / 2.0;
        coverage(vec2(x + 0.5 - shift, y + 0.5 - shift) - center, half, radius)
    };
    let mut mask: Vec<f32> = (0..full_w * full_h)
        .map(|i| match cast {
            Cast::Outer => at(i, 0.0),
            Cast::Inner(offset) => 1.0 - at(i, offset as f32 * ppp),
        })
        .collect();
    // Three box blurs are close to a Gaussian.
    let reach = ((blur * ppp / 3.0).round() as usize).max(1);
    for _ in 0..3 {
        blur_rows(&mut mask, full_w, reach);
        blur_columns(&mut mask, full_w, reach);
    }
    let white = |value: f32| {
        let v = (value.clamp(0.0, 1.0) * 255.0).round() as u8;
        Color32::from_rgba_premultiplied(v, v, v, v)
    };
    if cast == Cast::Outer {
        return ColorImage::new([full_w, full_h], mask.into_iter().map(white).collect());
    }
    let inside = (pad..pad + h).flat_map(|y| (pad..pad + w).map(move |x| y * full_w + x));
    ColorImage::new([w, h], inside.map(|i| white(mask[i] * at(i, 0.0))).collect())
}

fn blur_rows(mask: &mut [f32], width: usize, reach: usize) {
    let mut line = vec![0.0; width];
    for row in mask.chunks_exact_mut(width) {
        line.copy_from_slice(row);
        let mean = |x: usize| {
            let window = (x as isize - reach as isize)..=(x + reach) as isize;
            let sum: f32 = window.map(|i| line[i.clamp(0, width as isize - 1) as usize]).sum();
            sum / (2 * reach + 1) as f32
        };
        for (x, out) in row.iter_mut().enumerate() {
            *out = mean(x);
        }
    }
}

fn blur_columns(mask: &mut [f32], width: usize, reach: usize) {
    let height = mask.len() / width;
    let mut turned: Vec<f32> = (0..mask.len()).map(|i| mask[(i % height) * width + i / height]).collect();
    blur_rows(&mut turned, height, reach);
    for (i, value) in turned.into_iter().enumerate() {
        mask[(i % height) * width + i / height] = value;
    }
}

/// The outline of a rounded rectangle.
fn outline(rect: Rect, radius: f32) -> Vec<Pos2> {
    let r = radius.min(rect.width() / 2.0).min(rect.height() / 2.0).max(0.0);
    let steps = (r.sqrt() * 3.0).ceil().max(1.0) as usize;
    let corners = [
        (rect.right() - r, rect.top() + r, -0.25),
        (rect.right() - r, rect.bottom() - r, 0.0),
        (rect.left() + r, rect.bottom() - r, 0.25),
        (rect.left() + r, rect.top() + r, 0.5),
    ];
    let corner = |(x, y, turn): (f32, f32, f32)| {
        (0..=steps).map(move |i| {
            let angle = std::f32::consts::TAU * (turn + 0.25 * i as f32 / steps as f32);
            pos2(x + r * angle.cos(), y + r * angle.sin())
        })
    };
    corners.into_iter().flat_map(corner).collect()
}

/// Fill with a gradient from the top left to the bottom right corner.
fn fill(painter: &Painter, rect: Rect, radius: f32, from: Color32, to: Color32) {
    let mut mesh = Mesh::default();
    let along = rect.size() / rect.size().length_sq().max(1.0);
    let color = |p: Pos2| mix(from, to, (p - rect.min).dot(along));
    let points = outline(rect.shrink(0.25), radius);
    mesh.colored_vertex(rect.center(), color(rect.center()));
    for point in &points {
        mesh.colored_vertex(*point, color(*point));
    }
    let n = points.len() as u32;
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    painter.add(Shape::mesh(mesh));
}

fn edge(painter: &Painter, rect: Rect, radius: f32, top: Color32, bottom: Color32) {
    let color = move |bounds: Rect, p: Pos2| mix(top, bottom, (p.y - bounds.top()) / bounds.height().max(1.0));
    let points = outline(rect.shrink(0.5), radius);
    painter.add(PathShape::closed_line(points, PathStroke::new_uv(1.0, color)));
}

/// A ring just outside a focused control.
pub fn focus_ring(painter: &Painter, rect: Rect, radius: f32, color: Color32) {
    if color.a() > 2 {
        painter.add(PathShape::closed_line(outline(rect.expand(3.0), radius + 3.0), PathStroke::new(2.0, color)));
    }
}

/// A lit rim just inside a surface.
pub fn rim(painter: &Painter, rect: Rect, radius: f32, color: Color32) {
    if color.a() > 2 {
        painter.add(PathShape::closed_line(outline(rect.shrink(1.0), radius), PathStroke::new(1.5, color)));
    }
}
