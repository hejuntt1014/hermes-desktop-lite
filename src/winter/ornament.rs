//! Hand-traced frames for the 冬夜 theme's ice panels: two wobbling white
//! lines that lift off now and then, a small flake in the top-right corner,
//! and on the session list a few faint prints (cat faces, paws, flakes) with a
//! line of paw prints walking out of it. Each frame is rasterized once per
//! panel size into a texture and reused while the panel keeps its size.

use std::{
    collections::HashMap,
    f32::consts::{PI, TAU},
    sync::Arc,
};

use gpui::{Bounds, ContentMask, Corners, Pixels, RenderImage, Window, point, px, size};
use image::{Frame, RgbaImage};

use super::{BUBBLE_CORNERS, PANEL_CORNERS, Surface};

// Room around a panel for the wobble and the glow.
const MARGIN: f32 = 9.;
// The session list's texture reaches this far right for the paw trail.
const TRAIL_REACH: f32 = 26.;
// Frames unused for this long release their texture.
const KEEP_FRAMES: u64 = 120;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Panel,
    Bubble,
    Sidebar,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    kind: Kind,
    seed: u32,
    width: u32,
    height: u32,
    scale: u32,
}

struct Entry {
    image: Arc<RenderImage>,
    size: (f32, f32),
    used: u64,
}

#[derive(Default)]
pub(super) struct Ornaments {
    cache: HashMap<Key, Entry>,
}

impl Ornaments {
    /// Paints the frame of every framed surface; user messages are clipped to
    /// the conversation pane.
    pub fn paint(
        &mut self,
        framed: &[(Surface, Bounds<Pixels>)],
        area: Option<Bounds<Pixels>>,
        frame: u64,
        window: &mut Window,
    ) {
        let scale = window.scale_factor();
        for (surface, bounds) in framed {
            let (kind, seed) = match surface {
                Surface::Sidebar => (Kind::Sidebar, 7),
                Surface::Composer => (Kind::Panel, 3),
                Surface::Message(row) => (Kind::Bubble, *row as u32),
                _ => continue,
            };
            let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            if width < 16. || height < 16. {
                continue;
            }
            let mask = match surface {
                Surface::Message(_) => match area {
                    Some(area) if area.intersects(bounds) => Some(ContentMask { bounds: area }),
                    _ => continue,
                },
                _ => None,
            };
            let key = Key {
                kind,
                seed,
                width: width.round() as u32,
                height: height.round() as u32,
                scale: (scale * 100.).round() as u32,
            };
            let entry = self.cache.entry(key).or_insert_with(|| draw(key, scale));
            entry.used = frame;
            let at = Bounds::new(
                point(bounds.origin.x - px(MARGIN), bounds.origin.y - px(MARGIN)),
                size(px(entry.size.0), px(entry.size.1)),
            );
            let image = entry.image.clone();
            window.with_content_mask(mask, |window| {
                let _ = window.paint_image(at, at, Corners::default(), image, 0, false);
            });
        }
    }

    /// Textures no panel has shown for a while, for the window to release.
    pub fn sweep(&mut self, frame: u64) -> Vec<Arc<RenderImage>> {
        let stale: Vec<Key> = self
            .cache
            .iter()
            .filter(|(_, entry)| frame.saturating_sub(entry.used) > KEEP_FRAMES)
            .map(|(key, _)| *key)
            .collect();
        stale
            .into_iter()
            .filter_map(|key| self.cache.remove(&key))
            .map(|entry| entry.image)
            .collect()
    }

    pub fn into_images(self) -> Vec<Arc<RenderImage>> {
        self.cache.into_values().map(|entry| entry.image).collect()
    }
}

fn draw(key: Key, scale: f32) -> Entry {
    let (width, height) = (key.width as f32, key.height as f32);
    let reach = if key.kind == Kind::Sidebar { TRAIL_REACH } else { 0. };
    let size = (width + MARGIN * 2. + reach, height + MARGIN * 2.);
    let mut ink = Ink::new(size, scale);
    let limit = width.min(height) / 2.;
    let corners = match key.kind {
        Kind::Bubble => BUBBLE_CORNERS,
        Kind::Panel | Kind::Sidebar => PANEL_CORNERS,
    }
    .map(|radius| radius.min(limit));
    let outline = perimeter(MARGIN, MARGIN, width, height, corners, 3.);
    let seed = key.seed as f32 * 3.1 + 1.;
    trace(&mut ink, &outline, seed);
    let flake_size = if key.kind == Kind::Bubble { 5. } else { 6.5 };
    flake(&mut ink, MARGIN + width - 14., MARGIN + 14., flake_size, 0.55, 0.3);
    if key.kind == Kind::Sidebar {
        prints(&mut ink, MARGIN, MARGIN, width, height);
    }
    Entry { image: Arc::new(ink.into_image()), size, used: 0 }
}

/// Points around a rounded rectangle, `step` apart.
fn perimeter(x: f32, y: f32, w: f32, h: f32, corners: [f32; 4], step: f32) -> Vec<(f32, f32)> {
    let [tl, tr, br, bl] = corners;
    let mut points = Vec::new();
    let arc = |points: &mut Vec<(f32, f32)>, cx: f32, cy: f32, r: f32, from: f32, to: f32| {
        let n = ((r * (to - from).abs() / step).ceil() as usize).max(2);
        for i in 0..=n {
            let a = from + (to - from) * i as f32 / n as f32;
            points.push((cx + a.cos() * r, cy + a.sin() * r));
        }
    };
    let line = |points: &mut Vec<(f32, f32)>, x0: f32, y0: f32, x1: f32, y1: f32| {
        let n = (((x1 - x0).hypot(y1 - y0) / step).ceil() as usize).max(1);
        for i in 1..n {
            let t = i as f32 / n as f32;
            points.push((x0 + (x1 - x0) * t, y0 + (y1 - y0) * t));
        }
    };
    arc(&mut points, x + tl, y + tl, tl, PI, PI * 1.5);
    line(&mut points, x + tl, y, x + w - tr, y);
    arc(&mut points, x + w - tr, y + tr, tr, -PI / 2., 0.);
    line(&mut points, x + w, y + tr, x + w, y + h - br);
    arc(&mut points, x + w - br, y + h - br, br, 0., PI / 2.);
    line(&mut points, x + w - br, y + h, x + bl, y + h);
    arc(&mut points, x + bl, y + h - bl, bl, PI / 2., PI);
    line(&mut points, x, y + h - bl, x, y + tl);
    points
}

/// Two wobbling passes around the outline, the first with a faint glow, each
/// lifting off the paper here and there.
fn trace(ink: &mut Ink, outline: &[(f32, f32)], seed: f32) {
    let n = outline.len();
    let normal = |i: usize| {
        let (a, c) = (outline[(i + n - 1) % n], outline[(i + 1) % n]);
        let (tx, ty) = (c.0 - a.0, c.1 - a.1);
        let length = tx.hypot(ty).max(0.001);
        (ty / length, -tx / length)
    };
    for (pass, width, alpha, drift, lift) in [(0., 1.6, 0.7, 0., 0.86), (1., 1.1, 0.38, 3.6, 0.35)] {
        let s = seed + pass * 17.3;
        let mut runs: Vec<Vec<(f32, f32)>> = vec![Vec::new()];
        for i in 0..=n {
            let k = i % n;
            let f = i as f32;
            let gap = (f * 0.031 + s * 3.7).sin() > lift;
            if gap {
                if !runs.last().is_some_and(Vec::is_empty) {
                    runs.push(Vec::new());
                }
                continue;
            }
            let wobble = 2.2 * (f * 0.05 + s).sin()
                + 1.1 * (f * 0.19 + s * 2.1).sin()
                + 0.5 * (f * 0.61 + s * 4.3).sin()
                + drift * (f * 0.013 + s).sin();
            let (nx, ny) = normal(k);
            runs.last_mut().expect("starts with a run").push((outline[k].0 + nx * wobble, outline[k].1 + ny * wobble));
        }
        for run in runs.iter().filter(|run| run.len() > 1) {
            if pass == 0. {
                ink.stroke(run, 4.5, 0.13);
            }
            ink.stroke(run, width, alpha);
        }
    }
}

/// A six-armed flake.
fn flake(ink: &mut Ink, x: f32, y: f32, r: f32, alpha: f32, turn: f32) {
    for arm in 0..6 {
        let a = turn + arm as f32 * TAU / 6.;
        let (dx, dy) = (a.cos(), a.sin());
        ink.stroke(&[(x, y), (x + dx * r, y + dy * r)], 1.1, alpha);
        for (along, twig) in [(0.5, 0.32), (0.75, 0.22)] {
            let (bx, by) = (x + dx * r * along, y + dy * r * along);
            for side in [-1., 1.] {
                let b = a + side * PI / 3.;
                ink.stroke(&[(bx, by), (bx + b.cos() * r * twig, by + b.sin() * r * twig)], 1.1, alpha);
            }
        }
    }
}

fn paw(ink: &mut Ink, x: f32, y: f32, s: f32, angle: f32, alpha: f32) {
    let place = |ox: f32, oy: f32| {
        let (sin, cos) = angle.sin_cos();
        (x + ox * cos - oy * sin, y + ox * sin + oy * cos)
    };
    let (px_, py_) = place(0., s * 0.35);
    ink.ellipse(px_, py_, s * 0.46, s * 0.38, angle, alpha);
    for (tx, ty) in [(-0.52, -0.2), (-0.2, -0.5), (0.2, -0.5), (0.52, -0.2)] {
        let (cx, cy) = place(tx * s, ty * s);
        ink.ellipse(cx, cy, s * 0.17, s * 0.21, angle + tx * 0.5, alpha);
    }
}

fn cat_face(ink: &mut Ink, x: f32, y: f32, s: f32, alpha: f32) {
    let mut outline = vec![(-0.62, -0.05), (-0.58, -0.78), (-0.2, -0.48)];
    // The brow between the ears, then the round cheeks back to the start.
    for i in 1..=6 {
        let t = i as f32 / 6.;
        let (a, c, b) = ((-0.2, -0.48), (0., -0.56), (0.2, -0.48));
        outline.push(quad(a, c, b, t));
    }
    outline.extend([(0.58, -0.78), (0.62, -0.05)]);
    for i in 1..=12 {
        let t = i as f32 / 12.;
        outline.push(cubic((0.62, -0.05), (0.66, 0.5), (-0.66, 0.5), (-0.62, -0.05), t));
    }
    let points: Vec<(f32, f32)> = outline.into_iter().map(|(px_, py_)| (x + px_ * s, y + py_ * s)).collect();
    ink.polygon(&points, alpha);
}

fn quad(a: (f32, f32), c: (f32, f32), b: (f32, f32), t: f32) -> (f32, f32) {
    let u = 1. - t;
    (u * u * a.0 + 2. * u * t * c.0 + t * t * b.0, u * u * a.1 + 2. * u * t * c.1 + t * t * b.1)
}

fn cubic(a: (f32, f32), c1: (f32, f32), c2: (f32, f32), b: (f32, f32), t: f32) -> (f32, f32) {
    let u = 1. - t;
    let (w0, w1, w2, w3) = (u * u * u, 3. * u * u * t, 3. * u * t * t, t * t * t);
    (w0 * a.0 + w1 * c1.0 + w2 * c2.0 + w3 * b.0, w0 * a.1 + w1 * c1.1 + w2 * c2.1 + w3 * b.1)
}

/// A few faint prints in the lower part of the session list, and paw prints
/// walking out of its lower right.
fn prints(ink: &mut Ink, x: f32, y: f32, w: f32, h: f32) {
    let at = |fx: f32, fy: f32| (x + w * fx, y + h * fy);
    let (cx, cy) = at(0.8, 0.5);
    cat_face(ink, cx, cy, 13., 0.11);
    let (cx, cy) = at(0.22, 0.62);
    flake(ink, cx, cy, 6., 0.16, 0.4);
    let (cx, cy) = at(0.68, 0.72);
    paw(ink, cx, cy, 9., -0.3, 0.12);
    let (cx, cy) = at(0.3, 0.84);
    cat_face(ink, cx, cy, 12., 0.1);
    let from = (x + 34., y + h - 20.);
    let to = (x + w + TRAIL_REACH - 12., y + h - 120.);
    let heading = (to.1 - from.1).atan2(to.0 - from.0);
    let steps = 7;
    for i in 0..steps {
        let t = i as f32 / (steps - 1) as f32;
        let side = if i % 2 == 0 { -1. } else { 1. };
        let across = heading + PI / 2.;
        let px_ = from.0 + (to.0 - from.0) * t + across.cos() * side * 6.;
        let py_ = from.1 + (to.1 - from.1) * t + across.sin() * side * 6.;
        paw(ink, px_, py_, 8., heading + PI / 2. + side * 0.15, 0.16 + 0.06 * (t * 3.).sin());
    }
}

/// An alpha mask in logical coordinates, rasterized at the window's scale.
struct Ink {
    width: usize,
    height: usize,
    scale: f32,
    alpha: Vec<f32>,
}

impl Ink {
    fn new(size: (f32, f32), scale: f32) -> Self {
        let width = (size.0 * scale).ceil() as usize;
        let height = (size.1 * scale).ceil() as usize;
        Self { width, height, scale, alpha: vec![0.; width * height] }
    }

    /// Visits the device pixels under a logical box with each pixel's
    /// logical center; overlapping marks keep the stronger one.
    fn cover(&mut self, left: f32, top: f32, right: f32, bottom: f32, coverage: impl Fn(f32, f32) -> f32) {
        let x0 = ((left * self.scale).floor().max(0.)) as usize;
        let y0 = ((top * self.scale).floor().max(0.)) as usize;
        let x1 = ((right * self.scale).ceil() as usize).min(self.width);
        let y1 = ((bottom * self.scale).ceil() as usize).min(self.height);
        for row in y0..y1 {
            for column in x0..x1 {
                let value = coverage((column as f32 + 0.5) / self.scale, (row as f32 + 0.5) / self.scale);
                let cell = &mut self.alpha[row * self.width + column];
                *cell = cell.max(value);
            }
        }
    }

    fn stroke(&mut self, points: &[(f32, f32)], width: f32, alpha: f32) {
        let half = width / 2.;
        let scale = self.scale;
        for pair in points.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let pad = half + 1.;
            self.cover(a.0.min(b.0) - pad, a.1.min(b.1) - pad, a.0.max(b.0) + pad, a.1.max(b.1) + pad, |x, y| {
                let distance = segment_distance((x, y), a, b);
                ((half - distance) * scale + 0.5).clamp(0., 1.) * alpha
            });
        }
    }

    fn ellipse(&mut self, cx: f32, cy: f32, rx: f32, ry: f32, angle: f32, alpha: f32) {
        let reach = rx.max(ry) + 1.;
        let (sin, cos) = angle.sin_cos();
        let scale = self.scale;
        self.cover(cx - reach, cy - reach, cx + reach, cy + reach, |x, y| {
            let (dx, dy) = (x - cx, y - cy);
            let (lx, ly) = (dx * cos + dy * sin, -dx * sin + dy * cos);
            let q = (lx / rx).hypot(ly / ry);
            ((1. - q) * rx.min(ry) * scale + 0.5).clamp(0., 1.) * alpha
        });
    }

    fn polygon(&mut self, points: &[(f32, f32)], alpha: f32) {
        let (mut left, mut top, mut right, mut bottom) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for (x, y) in points {
            left = left.min(*x);
            top = top.min(*y);
            right = right.max(*x);
            bottom = bottom.max(*y);
        }
        let step = 0.25 / self.scale;
        self.cover(left, top, right, bottom, |x, y| {
            let inside = [(-1., -1.), (1., -1.), (-1., 1.), (1., 1.)]
                .iter()
                .filter(|(ox, oy)| contains(points, x + ox * step, y + oy * step))
                .count();
            inside as f32 / 4. * alpha
        });
    }

    fn into_image(self) -> RenderImage {
        // Snow white with a breath of blue, in the texture's BGRA order.
        let pixels = self
            .alpha
            .into_iter()
            .flat_map(|alpha| [255, 250, 248, (alpha.min(1.) * 255.) as u8])
            .collect();
        let image = RgbaImage::from_raw(self.width as u32, self.height as u32, pixels)
            .expect("the buffer matches the texture size");
        RenderImage::new([Frame::new(image)])
    }
}

fn segment_distance(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (abx, aby) = (b.0 - a.0, b.1 - a.1);
    let length = abx * abx + aby * aby;
    let t = if length > 0. { (((p.0 - a.0) * abx + (p.1 - a.1) * aby) / length).clamp(0., 1.) } else { 0. };
    (p.0 - a.0 - abx * t).hypot(p.1 - a.1 - aby * t)
}

fn contains(points: &[(f32, f32)], x: f32, y: f32) -> bool {
    let mut inside = false;
    let mut previous = points[points.len() - 1];
    for &current in points {
        if (current.1 > y) != (previous.1 > y)
            && x < (previous.0 - current.0) * (y - current.1) / (previous.1 - current.1) + current.0
        {
            inside = !inside;
        }
        previous = current;
    }
    inside
}
