//! The rippling net of light the surface throws on everything below it: a
//! coarse texture recomputed a few dozen times a second and stretched over
//! the upper part of the window, fading with depth.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::RenderImage;
use image::{Frame, RgbaImage};

/// Window pixels per texture pixel.
pub(super) const CELL: f32 = 8.;
/// How much of the window's height the light reaches.
pub(super) const DEPTH: f32 = 0.8;
const EVERY: Duration = Duration::from_millis(45);
// Sunlit water, in the texture's BGRA order.
const TINT: [u8; 3] = [246, 255, 214];

#[derive(Default)]
pub(super) struct Caustics {
    image: Option<Arc<RenderImage>>,
    stale: Vec<Arc<RenderImage>>,
    drawn: Option<Instant>,
}

impl Caustics {
    pub fn update(&mut self, size: (f32, f32), t: f32, strength: f32) {
        if self.drawn.is_some_and(|drawn| drawn.elapsed() < EVERY) {
            return;
        }
        self.drawn = Some(Instant::now());
        let columns = (size.0 / CELL).ceil().max(1.) as usize;
        let rows = (size.1 * DEPTH / CELL).ceil().max(1.) as usize;
        let mut pixels = Vec::with_capacity(columns * rows * 4);
        for row in 0..rows {
            let y = row as f32 * CELL;
            let depth = row as f32 / rows as f32;
            let fade = (1. - depth).powf(1.6) * strength;
            for column in 0..columns {
                let x = column as f32 * CELL;
                let light = brightness(x, y, t) * fade;
                pixels.extend_from_slice(&[TINT[0], TINT[1], TINT[2], (light.min(1.) * 255.) as u8]);
            }
        }
        let image = RgbaImage::from_raw(columns as u32, rows as u32, pixels)
            .expect("the buffer matches the texture size");
        if let Some(previous) = self.image.replace(Arc::new(RenderImage::new([Frame::new(image)]))) {
            self.stale.push(previous);
        }
    }

    pub fn image(&self) -> Option<Arc<RenderImage>> {
        self.image.clone()
    }

    pub fn take_stale(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.stale)
    }

    pub fn into_images(mut self) -> Vec<Arc<RenderImage>> {
        self.stale.extend(self.image.take());
        self.stale
    }
}

/// Bright where two warped wave fields cross their zero lines.
fn brightness(x: f32, y: f32, t: f32) -> f32 {
    let (u, v) = (x * 0.024, y * 0.03);
    let a = (u + (v * 1.3 + t * 0.45).sin() * 1.3 + t * 0.32).sin();
    let b = (v * 1.2 + (u * 0.8 - t * 0.37).sin() * 1.4 - t * 0.27).sin();
    let c = ((u - v) * 0.9 + t * 0.21).sin();
    let first = (1. - (a + b * 0.6).abs().min(1.)).powi(4);
    let second = (1. - (b - c * 0.7).abs().min(1.)).powi(4);
    (first + second) * 0.75
}
