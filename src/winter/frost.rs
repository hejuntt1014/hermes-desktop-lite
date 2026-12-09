//! Window frost for the 冬夜 theme: a fern-crystal pattern grown once on a
//! worker thread, and a coarse coverage mask the simulation grows from the
//! edges, wipes under the pointer and streaks under sliding drops. The two are
//! composited into one texture, re-uploaded only when the mask has changed.

use std::{
    ops::Range,
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

use gpui::RenderImage;
use image::{Frame, RgbaImage};

use super::Rng;

// The pattern is stretched over the window: frost hides the small distortion
// of a resize, and a fixed size keeps the composite cost flat.
const PATTERN_WIDTH: usize = 1280;
const PATTERN_HEIGHT: usize = 800;
const CELL: usize = 4;
const MASK_WIDTH: usize = PATTERN_WIDTH / CELL;
const MASK_HEIGHT: usize = PATTERN_HEIGHT / CELL;
const GROWTH_STEP: f32 = 0.4;
const FAST_UPLOAD: Duration = Duration::from_millis(80);
const SLOW_UPLOAD: Duration = Duration::from_millis(1000);
// Frost tint: a cold white, in the texture's BGRA order.
const TINT: [u8; 3] = [255, 246, 236];

pub struct Frost {
    pattern: Option<Vec<u8>>,
    pending: Option<mpsc::Receiver<Vec<u8>>>,
    mask: Vec<f32>,
    changed: Option<MaskRect>,
    image: Option<Arc<RenderImage>>,
    stale: Vec<Arc<RenderImage>>,
    dirty: bool,
    urgent: bool,
    uploaded: Instant,
    growth_clock: f32,
}

impl Frost {
    pub fn new(seed: u64) -> Self {
        let (send, receive) = mpsc::channel();
        thread::spawn(move || {
            let _ = send.send(grow_pattern(seed));
        });
        let mut mask = vec![0.; MASK_WIDTH * MASK_HEIGHT];
        // Start with a thin rim so the window looks cold from the first frame.
        for row in 0..MASK_HEIGHT {
            for column in 0..MASK_WIDTH {
                let edge = edge_distance(column, row, 1., 1.) * 8.;
                mask[row * MASK_WIDTH + column] = (1. - edge).clamp(0., 1.) * 0.55;
            }
        }
        Self {
            pattern: None,
            pending: Some(receive),
            mask,
            changed: None,
            image: None,
            stale: Vec::new(),
            dirty: true,
            urgent: true,
            uploaded: Instant::now() - SLOW_UPLOAD,
            growth_clock: 0.,
        }
    }

    /// Frost creeps in from the edges; the longer the pointer rests, the
    /// deeper it reaches.
    pub fn grow(&mut self, dt: f32, size: (f32, f32), idle: f32) {
        self.growth_clock += dt;
        if self.growth_clock < GROWTH_STEP {
            return;
        }
        let step = std::mem::take(&mut self.growth_clock);
        let (width, height) = size;
        // Frost stays a frame around the content: a rim along the edges that
        // swells into the corners, never a sheet over the text.
        let depth = 46. + idle.min(30.) * 1.6;
        let gain = if idle > 4. { 0.55 } else { 0.26 } * step;
        let evaporation = 0.12 * step;
        let mut changed = 0f32;
        for row in 0..MASK_HEIGHT {
            for column in 0..MASK_WIDTH {
                let distance = edge_distance(column, row, width, height);
                let corner = (1. - corner_distance(column, row, width, height) / 260.).clamp(0., 1.);
                let reach = (1. - distance / (depth * (1. + 1.6 * corner * corner))).clamp(0., 1.).powf(1.6);
                let value = &mut self.mask[row * MASK_WIDTH + column];
                let next = (*value + gain * reach * (1. - *value) - evaporation * *value).clamp(0., 1.);
                changed = changed.max((next - *value).abs());
                *value = next;
            }
        }
        // Settled frost needs no new texture.
        self.dirty |= changed > 0.004;
        if changed > 0. {
            self.changed = Some(MaskRect::FULL);
        }
    }

    /// The warm pointer clears a soft round patch.
    pub fn wipe(&mut self, center: (f32, f32), size: (f32, f32)) {
        self.touch(center, 42., size, |value, closeness| {
            value * (1. - 0.55 * closeness)
        });
    }

    /// A drop sliding down the glass leaves a clear streak.
    pub fn streak(&mut self, x: f32, from: f32, to: f32, size: (f32, f32)) {
        let (width, height) = size;
        let column = ((x / width) * MASK_WIDTH as f32) as isize;
        let first = (((from.min(to) / height) * MASK_HEIGHT as f32) as isize).max(0);
        let last = (((from.max(to) / height) * MASK_HEIGHT as f32).ceil() as isize)
            .min(MASK_HEIGHT as isize - 1);
        if (0..MASK_WIDTH as isize).contains(&column) && first <= last {
            for row in first..=last {
                self.mask[row as usize * MASK_WIDTH + column as usize] *= 0.45;
            }
            self.include(MaskRect {
                left: column as usize,
                top: first as usize,
                right: column as usize + 1,
                bottom: last as usize + 1,
            });
        }
        self.dirty = true;
        self.urgent = true;
    }

    /// Frost closes over a patch (the healed crack).
    pub fn freeze(&mut self, center: (f32, f32), radius: f32, amount: f32, size: (f32, f32)) {
        self.touch(center, radius, size, |value, closeness| {
            value + amount * closeness * (1. - value)
        });
    }

    fn touch(
        &mut self,
        center: (f32, f32),
        radius: f32,
        size: (f32, f32),
        change: impl Fn(f32, f32) -> f32,
    ) {
        let (width, height) = size;
        let scale_x = MASK_WIDTH as f32 / width;
        let scale_y = MASK_HEIGHT as f32 / height;
        let left = ((center.0 - radius) * scale_x).floor().max(0.) as usize;
        let right = (((center.0 + radius) * scale_x).ceil() as usize).min(MASK_WIDTH);
        let top = ((center.1 - radius) * scale_y).floor().max(0.) as usize;
        let bottom = (((center.1 + radius) * scale_y).ceil() as usize).min(MASK_HEIGHT);
        let mut changed = 0f32;
        for row in top..bottom {
            for column in left..right {
                let x = (column as f32 + 0.5) / scale_x - center.0;
                let y = (row as f32 + 0.5) / scale_y - center.1;
                let closeness = 1. - (x * x + y * y).sqrt() / radius;
                if closeness > 0. {
                    let value = &mut self.mask[row * MASK_WIDTH + column];
                    let next = change(*value, closeness).clamp(0., 1.);
                    changed = changed.max((next - *value).abs());
                    *value = next;
                }
            }
        }
        // A pointer resting on cleared glass changes nothing worth a new texture.
        if changed > 0. {
            self.include(MaskRect { left, top, right, bottom });
        }
        if changed > 0.01 {
            self.dirty = true;
            self.urgent = true;
        }
    }

    fn include(&mut self, rect: MaskRect) {
        self.changed = Some(self.changed.map_or(rect, |previous| previous.union(rect)));
    }

    /// The current frost texture, recomposited when the mask has changed and
    /// enough time has passed since the last upload.
    pub fn image(&mut self) -> Option<Arc<RenderImage>> {
        if self.pattern.is_none()
            && let Some(pattern) = self.pending.as_ref().and_then(|pending| pending.try_recv().ok())
        {
            self.pattern = Some(pattern);
            self.pending = None;
            self.dirty = true;
            self.urgent = true;
        }
        let wait = if self.urgent { FAST_UPLOAD } else { SLOW_UPLOAD };
        if self.dirty && self.uploaded.elapsed() >= wait && let Some(pattern) = &self.pattern {
            let previous = self.image.as_ref().and_then(|image| image.as_bytes(0));
            if let Some(rect) = self.changed.take().or_else(|| previous.is_none().then_some(MaskRect::FULL)) {
                let pixels = composite(pattern, &self.mask, rect, previous);
                let image = RgbaImage::from_raw(PATTERN_WIDTH as u32, PATTERN_HEIGHT as u32, pixels)
                    .expect("the buffer matches the pattern size");
                if let Some(previous) = self.image.replace(Arc::new(RenderImage::new([Frame::new(image)]))) {
                    self.stale.push(previous);
                }
            }
            self.dirty = false;
            self.urgent = false;
            self.uploaded = Instant::now();
        }
        self.image.clone()
    }

    /// Textures replaced since the last call, for the window to release.
    pub fn take_stale(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.stale)
    }

    /// Everything still held, for the window to release when frost goes away.
    pub fn into_images(mut self) -> Vec<Arc<RenderImage>> {
        self.stale.extend(self.image.take());
        self.stale
    }
}

fn edge_distance(column: usize, row: usize, width: f32, height: f32) -> f32 {
    let x = (column as f32 + 0.5) / MASK_WIDTH as f32 * width;
    let y = (row as f32 + 0.5) / MASK_HEIGHT as f32 * height;
    x.min(y).min(width - x).min(height - y)
}

fn corner_distance(column: usize, row: usize, width: f32, height: f32) -> f32 {
    let x = (column as f32 + 0.5) / MASK_WIDTH as f32 * width;
    let y = (row as f32 + 0.5) / MASK_HEIGHT as f32 * height;
    x.min(width - x).hypot(y.min(height - y))
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct MaskRect {
    left: usize,
    top: usize,
    right: usize,
    bottom: usize,
}

impl MaskRect {
    const FULL: Self = Self { left: 0, top: 0, right: MASK_WIDTH, bottom: MASK_HEIGHT };

    fn union(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }
}

// Bilinear sampling reaches half a cell beyond each changed cell's own pixels.
fn affected_pixels(start: usize, end: usize, limit: usize) -> Range<usize> {
    (start * CELL).saturating_sub(CELL / 2)..(end * CELL + CELL / 2).min(limit)
}

#[derive(Clone, Copy)]
struct Sample {
    near: usize,
    far: usize,
    fraction: f32,
}

const fn samples<const N: usize>() -> [Sample; N] {
    let mut result = [Sample { near: 0, far: 0, fraction: 0. }; N];
    let max = N / CELL - 1;
    let mut pixel = 0;
    while pixel < N {
        let offset = ((pixel as f32 + 0.5) / CELL as f32 - 0.5).clamp(0., max as f32);
        let near = offset as usize;
        let far = if near < max { near + 1 } else { max };
        result[pixel] = Sample { near, far, fraction: offset - near as f32 };
        pixel += 1;
    }
    result
}

static COLUMNS: [Sample; PATTERN_WIDTH] = samples();
static ROWS: [Sample; PATTERN_HEIGHT] = samples();

fn composite(pattern: &[u8], mask: &[f32], changed: MaskRect, previous: Option<&[u8]>) -> Vec<u8> {
    let (mut pixels, rect) = match previous {
        Some(pixels) if changed != MaskRect::FULL => (pixels.to_vec(), changed),
        _ => (vec![0; PATTERN_WIDTH * PATTERN_HEIGHT * 4], MaskRect::FULL),
    };
    let columns = affected_pixels(rect.left, rect.right, PATTERN_WIDTH);
    let rows = affected_pixels(rect.top, rect.bottom, PATTERN_HEIGHT);
    for y in rows {
        let row = ROWS[y];
        let near = &mask[row.near * MASK_WIDTH..][..MASK_WIDTH];
        let far = &mask[row.far * MASK_WIDTH..][..MASK_WIDTH];
        let start = y * PATTERN_WIDTH + columns.start;
        let end = y * PATTERN_WIDTH + columns.end;
        for ((&crystal, column), pixel) in pattern[start..end].iter()
            .zip(&COLUMNS[columns.clone()])
            .zip(pixels[start * 4..end * 4].chunks_exact_mut(4))
        {
            // Zero-valued pattern pixels are transparent in every composition.
            if crystal == 0 {
                continue;
            }
            let fx = column.fraction;
            let fy = row.fraction;
            let top = near[column.near] * (1. - fx) + near[column.far] * fx;
            let bottom = far[column.near] * (1. - fx) + far[column.far] * fx;
            let coverage = top * (1. - fy) + bottom * fy;
            let alpha = (f32::from(crystal) * coverage) as u8;
            let color = if alpha > 0 { [TINT[0], TINT[1], TINT[2], alpha] } else { [0; 4] };
            pixel.copy_from_slice(&color);
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full_reference(pattern: &[u8], mask: &[f32]) -> Vec<u8> {
        let mut pixels = vec![0; PATTERN_WIDTH * PATTERN_HEIGHT * 4];
        for y in 0..PATTERN_HEIGHT {
            let my = ((y as f32 + 0.5) / CELL as f32 - 0.5).clamp(0., (MASK_HEIGHT - 1) as f32);
            let row0 = my as usize;
            let row1 = (row0 + 1).min(MASK_HEIGHT - 1);
            let fy = my - row0 as f32;
            for x in 0..PATTERN_WIDTH {
                let index = y * PATTERN_WIDTH + x;
                let mx = ((x as f32 + 0.5) / CELL as f32 - 0.5).clamp(0., (MASK_WIDTH - 1) as f32);
                let column0 = mx as usize;
                let column1 = (column0 + 1).min(MASK_WIDTH - 1);
                let fx = mx - column0 as f32;
                let top = mask[row0 * MASK_WIDTH + column0] * (1. - fx)
                    + mask[row0 * MASK_WIDTH + column1] * fx;
                let bottom = mask[row1 * MASK_WIDTH + column0] * (1. - fx)
                    + mask[row1 * MASK_WIDTH + column1] * fx;
                let coverage = top * (1. - fy) + bottom * fy;
                let alpha = (f32::from(pattern[index]) * coverage) as u8;
                if alpha > 0 {
                    pixels[index * 4..index * 4 + 4].copy_from_slice(&[TINT[0], TINT[1], TINT[2], alpha]);
                }
            }
        }
        pixels
    }

    #[test]
    fn local_frost_composition_matches_every_pixel_of_full_composition() {
        let mut rng = Rng::new(0x27f0_7059);
        let pattern: Vec<_> = (0..PATTERN_WIDTH * PATTERN_HEIGHT)
            .map(|_| (rng.next() * 256.) as u8)
            .collect();
        let mut mask: Vec<_> = (0..MASK_WIDTH * MASK_HEIGHT).map(|_| rng.next()).collect();
        let mut pixels = composite(&pattern, &mask, MaskRect::FULL, None);
        assert!(pixels == full_reference(&pattern, &mask), "initial full composition");

        for (rect, value) in [
            (MaskRect { left: 0, top: 0, right: 7, bottom: 9 }, 0.),
            (MaskRect { left: 155, top: 68, right: 157, bottom: 75 }, 0.91),
            (MaskRect { left: MASK_WIDTH - 7, top: MASK_HEIGHT - 9, ..MaskRect::FULL }, 0.),
        ] {
            for y in rect.top..rect.bottom {
                mask[y * MASK_WIDTH + rect.left..y * MASK_WIDTH + rect.right].fill(value);
            }
            pixels = composite(&pattern, &mask, rect, Some(&pixels));
            assert!(pixels == full_reference(&pattern, &mask), "composition after local update");
        }
    }
}

/// Fern-like crystals rooted along every edge, heaviest in the corners, over a
/// faint haze.
fn grow_pattern(seed: u64) -> Vec<u8> {
    let (width, height) = (PATTERN_WIDTH as f32, PATTERN_HEIGHT as f32);
    let mut ink = vec![0f32; PATTERN_WIDTH * PATTERN_HEIGHT];
    for y in 0..PATTERN_HEIGHT {
        for x in 0..PATTERN_WIDTH {
            let edge = (x as f32).min(y as f32).min(width - x as f32).min(height - y as f32);
            ink[y * PATTERN_WIDTH + x] = 0.42 * (1. - edge / 150.).clamp(0., 1.).powi(2);
        }
    }
    let mut rng = Rng::new(seed);
    let mut pen = Pen { ink: &mut ink };
    let perimeter = 2. * (width + height);
    let count = (perimeter * 0.24) as usize;
    for _ in 0..count {
        let along = rng.next() * perimeter;
        let deep = rng.next().powf(2.3);
        let inset = deep * 70.;
        let (x, y, inward) = if along < width {
            (along, inset, std::f32::consts::FRAC_PI_2)
        } else if along < 2. * width {
            (along - width, height - inset, -std::f32::consts::FRAC_PI_2)
        } else if along < 2. * width + height {
            (inset, along - 2. * width, 0.)
        } else {
            (width - inset, along - 2. * width - height, std::f32::consts::PI)
        };
        let angle = inward + (rng.next() - 0.5) * 2.2;
        let length = (9. + rng.next() * 30.) * (1. - deep * 0.55);
        let depth = if rng.next() < 0.05 { 3 } else { 2 };
        pen.fern(&mut rng, x, y, angle, length, depth, 0.3);
    }
    let corners = [
        (0., 0., std::f32::consts::FRAC_PI_4),
        (width, 0., std::f32::consts::FRAC_PI_4 * 3.),
        (0., height, -std::f32::consts::FRAC_PI_4),
        (width, height, -std::f32::consts::FRAC_PI_4 * 3.),
    ];
    for (x, y, angle) in corners {
        for _ in 0..6 {
            let spread = (rng.next() - 0.5) * 1.3;
            let length = 60. + rng.next() * 80.;
            pen.fern(&mut rng, x, y, angle + spread, length, 3, 0.36);
        }
    }
    for _ in 0..1600 {
        let inset = rng.next().powi(2) * 140.;
        let (x, y) = match (rng.next() * 4.) as u8 {
            0 => (rng.next() * width, inset),
            1 => (rng.next() * width, height - inset),
            2 => (inset, rng.next() * height),
            _ => (width - inset, rng.next() * height),
        };
        pen.splat(x, y, 0.7);
    }
    ink.into_iter()
        .map(|value| ((1. - (-value * 1.6).exp()) * 255.) as u8)
        .collect()
}

struct Pen<'a> {
    ink: &'a mut [f32],
}

impl Pen<'_> {
    #[allow(clippy::too_many_arguments)]
    fn fern(&mut self, rng: &mut Rng, x: f32, y: f32, angle: f32, length: f32, depth: u8, strength: f32) {
        let (dx, dy) = (angle.cos(), angle.sin());
        self.line(x, y, x + dx * length, y + dy * length, strength);
        if depth == 0 || length < 3. {
            return;
        }
        let branches = 3 + (rng.next() * 4.) as usize;
        for branch in 1..=branches {
            let at = branch as f32 / (branches + 1) as f32 * 0.95;
            let (bx, by) = (x + dx * length * at, y + dy * length * at);
            let side = length * 0.4 * (1. - at * 0.6) * (0.7 + rng.next() * 0.6);
            let twist = (rng.next() - 0.5) * 0.25;
            self.fern(rng, bx, by, angle + 1.05 + twist, side, depth - 1, strength * 0.85);
            let other = side * (0.75 + rng.next() * 0.5);
            let twist = (rng.next() - 0.5) * 0.25;
            self.fern(rng, bx, by, angle - 1.05 + twist, other, depth - 1, strength * 0.85);
        }
    }

    fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, strength: f32) {
        let steps = ((x1 - x0).hypot(y1 - y0) / 0.7).ceil().max(1.) as usize;
        for step in 0..=steps {
            let t = step as f32 / steps as f32;
            self.splat(x0 + (x1 - x0) * t, y0 + (y1 - y0) * t, strength);
        }
    }

    fn splat(&mut self, x: f32, y: f32, amount: f32) {
        if x < 0. || y < 0. {
            return;
        }
        let (column, row) = (x as usize, y as usize);
        if column + 1 >= PATTERN_WIDTH || row + 1 >= PATTERN_HEIGHT {
            return;
        }
        let (fx, fy) = (x.fract(), y.fract());
        let index = row * PATTERN_WIDTH + column;
        self.ink[index] += amount * (1. - fx) * (1. - fy);
        self.ink[index + 1] += amount * fx * (1. - fy);
        self.ink[index + PATTERN_WIDTH] += amount * (1. - fx) * fy;
        self.ink[index + PATTERN_WIDTH + 1] += amount * fx * fy;
    }
}
