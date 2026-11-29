//! A small pixel-art egg drawn in code for the hatch flow: a few
//! squash-and-stretch bounce frames while the gateway works, then crack frames
//! when the pet arrives. Original art (no bundled sheet), rendered once at a
//! low resolution and scaled up nearest-neighbour so it stays crisp.

use std::sync::Arc;

use gpui::RenderImage;
use image::{Frame, Rgba, RgbaImage, imageops::FilterType};

const W: u32 = 22;
const H: u32 = 26;
const OUTLINE: [u8; 3] = [78, 66, 58];
const SHADOW: [u8; 3] = [214, 196, 164];
const LIGHT: [u8; 3] = [253, 249, 238];
const SPOT: [u8; 3] = [226, 172, 112];
const CRACK: [u8; 3] = [92, 70, 52];
const GLOW: [u8; 3] = [255, 228, 132];

/// (horizontal radius, vertical radius, vertical lift) per bounce frame.
const BOUNCE: [(f32, f32, f32); 6] = [
    (8.0, 10.6, 0.0),
    (8.8, 9.8, 0.0),
    (7.6, 11.2, 1.5),
    (7.4, 11.3, 3.0),
    (7.7, 11.0, 1.5),
    (8.4, 10.2, 0.0),
];

pub const CRACK_FRAMES: usize = 4;

pub struct EggFrames {
    pub bounce: Vec<Arc<RenderImage>>,
    pub crack: Vec<Arc<RenderImage>>,
}

impl EggFrames {
    pub fn new(scale: u32) -> Self {
        let scale = scale.clamp(1, 12);
        Self {
            bounce: BOUNCE
                .iter()
                .map(|&(rx, ry, lift)| render(&paint(rx, ry, lift, 0), scale))
                .collect(),
            crack: (1..=CRACK_FRAMES)
                .map(|stage| render(&paint(8.0, 10.6, 0.0, stage), scale))
                .collect(),
        }
    }
}

fn paint(rx: f32, ry: f32, lift: f32, crack: usize) -> RgbaImage {
    let mut canvas = RgbaImage::new(W, H);
    let cx = (W as f32 - 1.) / 2.;
    let base = H as f32 - 1.5 - lift;
    let cy = base - ry;
    let inside = |x: f32, y: f32| {
        let dy = (y - cy) / ry;
        // Eggs are narrower at the top.
        let taper = 1. - 0.2 * (-dy).max(0.);
        let dx = (x - cx) / (rx * taper);
        dx * dx + dy * dy <= 1.
    };
    // The top half lifts away on the final crack frame.
    let split = cy - 1.;
    let lifted = if crack >= CRACK_FRAMES { 3 } else { 0 };
    for y in 0..H {
        for x in 0..W {
            let (fx, fy) = (x as f32, y as f32);
            let source_y = if fy < split - lifted as f32 { fy + lifted as f32 } else { fy };
            if lifted > 0 && fy >= split - lifted as f32 && fy < split {
                continue;
            }
            if !inside(fx, source_y) {
                continue;
            }
            let edge = [(1., 0.), (-1., 0.), (0., 1.), (0., -1.)]
                .iter()
                .any(|(ox, oy)| !inside(fx + ox, source_y + oy));
            let color = if edge {
                OUTLINE
            } else {
                // Light from the upper left.
                let t = (0.62 - 0.32 * (fx - cx) / rx - 0.38 * (source_y - cy) / ry).clamp(0., 1.);
                let mut color = lerp(SHADOW, LIGHT, t);
                let spot = |sx: f32, sy: f32| (fx - (cx + sx)).abs() < 1. && (source_y - (cy + sy)).abs() < 1.;
                if spot(-3.5, -3.0) || spot(2.5, 1.5) || spot(-1.0, 5.0) || spot(4.0, -5.5) {
                    color = SPOT;
                }
                color
            };
            canvas.put_pixel(x, y, Rgba([color[0], color[1], color[2], 255]));
        }
    }
    if crack > 0 {
        // A zigzag crack that grows outward from the middle of the shell.
        let reach = (crack as f32 / CRACK_FRAMES as f32) * rx * 1.1;
        let y0 = split.round() as i32;
        for step in -(reach as i32)..=(reach as i32) {
            let x = cx.round() as i32 + step;
            let y = y0 + if step.rem_euclid(2) == 0 { 0 } else { 1 };
            if (0..W as i32).contains(&x) && (0..H as i32).contains(&y) {
                let pixel = canvas.get_pixel_mut(x as u32, y as u32);
                if pixel.0[3] > 0 {
                    *pixel = Rgba([CRACK[0], CRACK[1], CRACK[2], 255]);
                }
            }
        }
        if lifted > 0 {
            // Light spills out of the open shell.
            for x in (cx as u32 - 3)..=(cx as u32 + 4) {
                let y = split as u32 - lifted;
                if y < H {
                    canvas.put_pixel(x, y, Rgba([GLOW[0], GLOW[1], GLOW[2], 255]));
                }
            }
        }
    }
    canvas
}

fn lerp(from: [u8; 3], to: [u8; 3], t: f32) -> [u8; 3] {
    std::array::from_fn(|i| (from[i] as f32 + (to[i] as f32 - from[i] as f32) * t).round() as u8)
}

fn render(canvas: &RgbaImage, scale: u32) -> Arc<RenderImage> {
    let mut pixels = image::imageops::resize(canvas, W * scale, H * scale, FilterType::Nearest);
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Arc::new(RenderImage::new([Frame::new(pixels)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opaque(canvas: &RgbaImage) -> usize {
        canvas.pixels().filter(|pixel| pixel.0[3] > 0).count()
    }

    #[test]
    fn every_frame_draws_a_whole_egg_on_the_canvas() {
        for &(rx, ry, lift) in &BOUNCE {
            let canvas = paint(rx, ry, lift, 0);
            assert!(opaque(&canvas) > 200, "egg too small: {rx} {ry} {lift}");
            assert_eq!(canvas.get_pixel(0, 0).0[3], 0, "corners stay transparent");
        }
    }

    #[test]
    fn cracks_mark_the_shell_and_the_last_frame_opens_it() {
        let whole = paint(8.0, 10.6, 0.0, 0);
        let cracked = paint(8.0, 10.6, 0.0, 2);
        let count = |canvas: &RgbaImage, color: [u8; 3]| {
            canvas
                .pixels()
                .filter(|pixel| pixel.0[..3] == color && pixel.0[3] > 0)
                .count()
        };
        assert_eq!(count(&whole, CRACK), 0);
        assert!(count(&cracked, CRACK) > 3);
        assert!(count(&paint(8.0, 10.6, 0.0, CRACK_FRAMES), GLOW) > 0);
    }
}
