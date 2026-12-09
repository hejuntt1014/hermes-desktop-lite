//! Pictures as motes. GPUI draws a raster image upright and opaque, so each
//! sprite is fitted onto a square once and turned and faded ahead of time:
//! its frames are every combination of [`TURNS`] angles and [`FADES`]
//! opacities, and painting picks the nearest one.

use std::{f32::consts::TAU, sync::Arc};

use anyhow::{Context as _, Result};
use gpui::{Bounds, Corners, Pixels, RenderImage, Window, point, px, size};
use image::{Frame, RgbaImage, imageops::FilterType};

/// Side of the square a sprite is fitted onto, in pixels.
const SIDE: u32 = 72;
const TURNS: usize = 24;
const FADES: usize = 4;

pub(crate) struct Sprite {
    image: Arc<RenderImage>,
}

impl Sprite {
    pub(crate) fn decode(bytes: &[u8]) -> Result<Self> {
        let format = image::guess_format(bytes).context("sprite is not a readable image")?;
        let picture = crate::media::decode_raster(bytes, format)?.resize(SIDE, SIDE, FilterType::Lanczos3).into_rgba8();
        let mut square = RgbaImage::new(SIDE, SIDE);
        let (left, top) = ((SIDE - picture.width()) / 2, (SIDE - picture.height()) / 2);
        image::imageops::overlay(&mut square, &picture, i64::from(left), i64::from(top));
        let mut frames = Vec::with_capacity(TURNS * FADES);
        for turn in 0..TURNS {
            let turned = rotate(&square, turn as f32 / TURNS as f32 * TAU);
            for fade in 0..FADES {
                let alpha = (fade + 1) as f32 / FADES as f32;
                let mut frame = turned.clone();
                for pixel in frame.pixels_mut() {
                    // GPUI takes BGRA.
                    pixel.0.swap(0, 2);
                    pixel.0[3] = (f32::from(pixel.0[3]) * alpha).round() as u8;
                }
                frames.push(Frame::new(frame));
            }
        }
        Ok(Self { image: Arc::new(RenderImage::new(frames)) })
    }

    /// Paints it `extent` across centered on `(x, y)`, squashed sideways by
    /// `squash`, at the frame nearest `angle` and `alpha`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn paint(&self, window: &mut Window, x: f32, y: f32, extent: f32, angle: f32, squash: f32, alpha: f32) {
        if alpha < 0.08 || extent < 1. {
            return;
        }
        let turn = ((angle.rem_euclid(TAU) / TAU * TURNS as f32).round() as usize) % TURNS;
        let fade = ((alpha.clamp(0., 1.) * FADES as f32).round() as usize).clamp(1, FADES) - 1;
        let width = extent * squash.abs().max(0.14);
        let bounds: Bounds<Pixels> = Bounds::new(point(px(x - width / 2.), px(y - extent / 2.)), size(px(width), px(extent)));
        let _ = window.paint_image(bounds, bounds, Corners::default(), self.image.clone(), turn * FADES + fade, false);
    }
}

/// `image` turned clockwise by `angle` about its center, bilinear.
fn rotate(image: &RgbaImage, angle: f32) -> RgbaImage {
    let (width, height) = image.dimensions();
    let (cx, cy) = (width as f32 / 2. - 0.5, height as f32 / 2. - 0.5);
    let (sin, cos) = angle.sin_cos();
    let mut turned = RgbaImage::new(width, height);
    let sample = |x: i64, y: i64| -> [f32; 4] {
        if x < 0 || y < 0 || x >= i64::from(width) || y >= i64::from(height) {
            return [0.; 4];
        }
        let pixel = image.get_pixel(x as u32, y as u32).0;
        // Premultiplied while blending, so transparent edges don't darken.
        let a = f32::from(pixel[3]) / 255.;
        [f32::from(pixel[0]) * a, f32::from(pixel[1]) * a, f32::from(pixel[2]) * a, a]
    };
    for (x, y, pixel) in turned.enumerate_pixels_mut() {
        let (dx, dy) = (x as f32 - cx, y as f32 - cy);
        let sx = cos * dx + sin * dy + cx;
        let sy = -sin * dx + cos * dy + cy;
        let (x0, y0) = (sx.floor(), sy.floor());
        let (fx, fy) = (sx - x0, sy - y0);
        let (x0, y0) = (x0 as i64, y0 as i64);
        let mut blended = [0.; 4];
        for (ox, oy, weight) in [(0, 0, (1. - fx) * (1. - fy)), (1, 0, fx * (1. - fy)), (0, 1, (1. - fx) * fy), (1, 1, fx * fy)] {
            let value = sample(x0 + ox, y0 + oy);
            for channel in 0..4 {
                blended[channel] += value[channel] * weight;
            }
        }
        let alpha = blended[3];
        *pixel = if alpha <= 0.001 {
            image::Rgba([0, 0, 0, 0])
        } else {
            image::Rgba([
                (blended[0] / alpha).round().clamp(0., 255.) as u8,
                (blended[1] / alpha).round().clamp(0., 255.) as u8,
                (blended[2] / alpha).round().clamp(0., 255.) as u8,
                (alpha * 255.).round() as u8,
            ])
        };
    }
    turned
}
