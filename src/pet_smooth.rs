//! Smoother moves. A pet's rows have only 4–8 frames a loop (about 7 a
//! second), and each frame is painted on its own, so she steps rather than
//! moves. With 补帧 on, a frame interpolation model (RIFE v4.25, MIT) draws
//! `TWEENS` in-between frames for each pair of neighbouring frames in a row
//! (the last one to the first, as rows loop), once per sheet, in the
//! background; the result is kept on disk under the sheet's content.
//!
//! The in-betweens go in a sheet of their own: row for row as the pet's
//! sheet, pair `i`'s in-betweens at columns `i * TWEENS ..`. The pet's own
//! frames and their numbering stay as they are (blinks, held poses and moves
//! name frames by number), and a row's in-betweens play between them.
//!
//! The model (see `assets/pet/smooth`) takes two straight-alpha RGBA frames
//! and a time, finds the motion on the frames laid over grey, and moves
//! premultiplied RGBA by it, so her edges carry no backdrop colour.

use std::path::Path;

use anyhow::{Context as _, Result, anyhow};
use image::{Rgba, RgbaImage, imageops};
use ort::{session::Session, value::Tensor};

use crate::pet_hd::Progress;

/// In-between frames drawn for each pair of neighbouring frames.
pub const TWEENS: u32 = 2;
const MODEL: &[u8] = include_bytes!("../assets/pet/smooth/rife-v4.25.onnx");
/// Part of every cached file's name: a new model or count starts afresh.
const VERSION: &str = "rife425-t2";
/// The model works on sides that are a multiple of this.
const ALIGN: u32 = 64;
/// Alpha at or below this is background.
const CLEAR: u8 = 16;

/// The in-between sheet for `sheet` (lossless WebP): from the disk cache, or
/// drawn now and cached. Slow (seconds to tens of seconds): off the UI thread.
pub fn tween(dir: &Path, sheet: &[u8], frame: (u32, u32), progress: &Progress) -> Result<Vec<u8>> {
    crate::pet_hd::cached(dir, sheet, VERSION, || tween_sheet(sheet, frame, progress))
}

/// Whether `sheet` has its in-betweens on disk already.
pub fn is_cached(dir: &Path, sheet: &[u8]) -> bool {
    crate::pet_hd::versioned_path(dir, sheet, VERSION).exists()
}

/// How many frames lead a row: they run from the first column to the first
/// empty one (rows shorter than the sheet are padded with empty cells).
pub fn leading_frames(sheet: &RgbaImage, row: u32, (frame_w, frame_h): (u32, u32)) -> u32 {
    let cols = sheet.width() / frame_w;
    (0..cols)
        .take_while(|col| crate::pet_hd::painted(&imageops::crop_imm(sheet, col * frame_w, row * frame_h, frame_w, frame_h).to_image()).is_some())
        .count() as u32
}

fn tween_sheet(bytes: &[u8], (frame_w, frame_h): (u32, u32), progress: &Progress) -> Result<Vec<u8>> {
    let mut sheet = image::load_from_memory(bytes).context("unreadable pet sheet")?.into_rgba8();
    // As drawn on screen, and before the model spreads the specks.
    crate::pet::clear_key_fringe(&mut sheet);
    let rows = sheet.height() / frame_h;
    anyhow::ensure!(rows > 0 && sheet.width() >= frame_w, "the pet sheet is smaller than one frame");
    let counts: Vec<u32> = (0..rows).map(|row| leading_frames(&sheet, row, (frame_w, frame_h))).collect();
    let widest = counts.iter().copied().max().unwrap_or(0).max(1);
    let mut session = crate::pet_hd::load(MODEL).context("could not load the frame interpolation model")?;
    progress.start(counts.iter().map(|count| count * TWEENS).sum());
    let mut out = RgbaImage::new(widest * TWEENS * frame_w, rows * frame_h);
    let cell = |row: u32, col: u32| imageops::crop_imm(&sheet, col * frame_w, row * frame_h, frame_w, frame_h).to_image();
    for (row, &count) in counts.iter().enumerate() {
        let row = row as u32;
        for col in 0..count {
            let (from, to) = (cell(row, col), cell(row, (col + 1) % count));
            for step in 1..=TWEENS {
                progress.step();
                // A one-frame row holds still.
                let between = if count == 1 {
                    from.clone()
                } else {
                    interpolate(&mut session, &from, &to, step as f32 / (TWEENS + 1) as f32)?
                };
                let x = (col * TWEENS + step - 1) * frame_w;
                imageops::replace(&mut out, &between, i64::from(x), i64::from(row * frame_h));
            }
        }
    }
    crate::pet_hd::encode(&out)
}

/// The frame `time` (0..1) of the way from `from` to `to`.
fn interpolate(session: &mut Session, from: &RgbaImage, to: &RgbaImage, time: f32) -> Result<RgbaImage> {
    let (w, h) = from.dimensions();
    let (pad_w, pad_h) = (w.div_ceil(ALIGN) * ALIGN, h.div_ceil(ALIGN) * ALIGN);
    let planar = |image: &RgbaImage| {
        let plane = (pad_w * pad_h) as usize;
        let mut values = vec![0f32; 4 * plane];
        for (x, y, pixel) in image.enumerate_pixels() {
            let at = (y * pad_w + x) as usize;
            (0..4).for_each(|c| values[c * plane + at] = f32::from(pixel.0[c]) / 255.);
        }
        Tensor::from_array(([1usize, 4, pad_h as usize, pad_w as usize], values)).map_err(|error| anyhow!("{error}"))
    };
    let time = Tensor::from_array(([1usize, 1, 1, 1], vec![time])).map_err(|error| anyhow!("{error}"))?;
    let outputs = session
        .run(ort::inputs!["a" => planar(from)?, "b" => planar(to)?, "t" => time])
        .map_err(|error| anyhow!("{error}"))?;
    let (_, values) = outputs["out"].try_extract_tensor::<f32>().map_err(|error| anyhow!("{error}"))?;
    let plane = (pad_w * pad_h) as usize;
    let byte = |value: f32| (value.clamp(0., 1.) * 255.).round() as u8;
    Ok(RgbaImage::from_fn(w, h, |x, y| {
        let at = (y * pad_w + x) as usize;
        let alpha = values[3 * plane + at].clamp(0., 1.);
        if byte(alpha) <= CLEAR {
            return Rgba([0; 4]);
        }
        // Premultiplied out of the model.
        let colour = |c: usize| byte(values[c * plane + at] / alpha);
        Rgba([colour(0), colour(1), colour(2), byte(alpha)])
    }))
}
