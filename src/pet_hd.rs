//! Sharper pets. A pet's sheet has small frames (192×208), so on screen it is
//! usually drawn larger than it was painted and turns soft and jagged. With
//! 高清 on, a small anime super-resolution model (Real-ESRGAN
//! realesr-animevideov3, BSD-3-Clause) redraws the sheet at twice the size,
//! once per sheet, in the background; the result is kept on disk under the
//! sheet's content, so outfits, restarts and other gateways reuse it.
//!
//! Learned moves are usually drawn large already, and `PetArt` cuts them
//! straight to the on-screen cell. Only a move drawn smaller than the redrawn
//! sheet's figure (many frames squeezed into one picture) goes through the
//! model too, so it never looks softer than the rest of her.
//!
//! ONNX Runtime is linked statically on macOS and Linux. On Windows its DLL
//! is embedded (see build.rs) and written beside the cache on first use.

use std::{
    io::Cursor,
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicU32, Ordering},
    },
};

use anyhow::{Context as _, Result, anyhow};
use image::{ImageFormat, Rgb, RgbImage, Rgba, RgbaImage, imageops};
use ort::{
    environment::Environment,
    session::{Session, builder::GraphOptimizationLevel},
    value::Tensor,
};
use sha2::{Digest, Sha256};

/// The redrawn sheet's cells are this many times the original's.
pub const FACTOR: u32 = 2;
const MODEL: &[u8] = include_bytes!("../assets/pet/hd/realesr-animevideov3.onnx");
/// The model always draws ×4; the result is then reduced to `FACTOR`.
const MODEL_SCALE: u32 = 4;
/// Part of every cached file's name: a new model, factor or finish starts afresh.
const VERSION: &str = "animevideov3-x2-r3";
/// Background work, so it leaves the other cores to the owner.
const THREADS: usize = 2;
/// Sheets kept on disk (a few MB each); the oldest go first.
const KEEP: usize = 16;
/// Alpha at or below this is background.
const CLEAR: u8 = 16;
/// Transparent margin kept around each pose, so the model sees its edges.
const MARGIN: u32 = 6;
/// A move whose poses are shorter than this (strip pixels) is redrawn: it's
/// most of the redrawn sheet's cell height, about her height there.
const SMALL_POSE: u32 = crate::pet::FRAME_H * FACTOR * 85 / 100;
/// Strips go through the model in tiles this size (overlapping, so the
/// seams match), which keeps its memory small whatever the picture's size.
const TILE: u32 = 256;
const OVERLAP: u32 = 16;

/// How far the redraw in progress has got, read by the settings page.
#[derive(Default)]
pub struct Progress {
    done: AtomicU32,
    total: AtomicU32,
}

impl Progress {
    /// 0..=1 once the work is counted.
    pub fn fraction(&self) -> Option<f32> {
        let total = self.total.load(Ordering::Relaxed);
        (total > 0).then(|| self.done.load(Ordering::Relaxed) as f32 / total as f32)
    }

    fn start(&self, total: u32) {
        self.done.store(0, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
    }

    fn step(&self) {
        self.done.fetch_add(1, Ordering::Relaxed);
    }
}

/// Where the redrawn copy of `sheet` lives (or will).
pub fn cache_path(dir: &Path, sheet: &[u8]) -> PathBuf {
    let digest = Sha256::digest(sheet);
    let name: String = digest.iter().take(16).map(|byte| format!("{byte:02x}")).collect();
    dir.join(format!("{name}.{VERSION}.webp"))
}

/// The redrawn sheet (lossless WebP): from the disk cache, or drawn now and cached.
/// Slow (tens of seconds): call it off the UI thread.
pub fn sharpen(dir: &Path, sheet: &[u8], frame: (u32, u32), progress: &Progress) -> Result<Vec<u8>> {
    cached(dir, sheet, || upscale_sheet(dir, sheet, frame, progress))
}

/// A learned move's strip redrawn at twice the size when its poses are drawn
/// small; `None` when they're large enough as they are. Off the UI thread.
pub fn sharpen_move(dir: &Path, strip: &[u8], progress: &Progress) -> Result<Option<Vec<u8>>> {
    if let Ok(bytes) = std::fs::read(cache_path(dir, strip)) {
        return Ok(Some(bytes));
    }
    let image = image::load_from_memory(strip).context("unreadable move picture")?.into_rgba8();
    if pose_height(&image) >= SMALL_POSE {
        return Ok(None);
    }
    cached(dir, strip, || {
        let mut session = session(dir)?;
        encode(&upscale_tiled(&mut session, &image, progress)?)
    })
    .map(Some)
}

/// How tall her poses are in a strip: the height of the painted columns,
/// taken near the top of the range so a few thin guide lines running the
/// whole picture don't count.
fn pose_height(strip: &RgbaImage) -> u32 {
    let mut heights: Vec<u32> = (0..strip.width())
        .filter_map(|x| {
            let painted = |y: &u32| strip.get_pixel(x, *y).0[3] > CLEAR;
            let top = (0..strip.height()).find(painted)?;
            let bottom = (0..strip.height()).rev().find(painted)?;
            Some(bottom + 1 - top)
        })
        .collect();
    heights.sort_unstable();
    heights.get(heights.len() * 95 / 100).copied().unwrap_or(0)
}

fn cached(dir: &Path, source: &[u8], draw: impl FnOnce() -> Result<Vec<u8>>) -> Result<Vec<u8>> {
    let path = cache_path(dir, source);
    if let Ok(bytes) = std::fs::read(&path) {
        return Ok(bytes);
    }
    let bytes = draw()?;
    std::fs::create_dir_all(dir)?;
    // Write beside and rename, so a half-written file is never read as done.
    let partial = path.with_extension("part");
    std::fs::write(&partial, &bytes)?;
    std::fs::rename(&partial, &path)?;
    prune(dir);
    Ok(bytes)
}

/// Keep the newest `KEEP` redraws; ones made by an older model or finish
/// are never read again, so they go at once.
fn prune(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let current = format!(".{VERSION}.webp");
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let path = entry.path();
            (path.extension()? == "webp").then_some(())?;
            if !path.to_string_lossy().ends_with(&current) {
                let _ = std::fs::remove_file(&path);
                return None;
            }
            Some((entry.metadata().ok()?.modified().ok()?, path))
        })
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, path) in files.into_iter().skip(KEEP) {
        let _ = std::fs::remove_file(path);
    }
}

/// The process's one ONNX Runtime environment (a second can't be made).
fn environment(dir: &Path) -> Result<Environment> {
    static ENVIRONMENT: OnceLock<Result<Environment, String>> = OnceLock::new();
    ENVIRONMENT
        .get_or_init(|| start(dir).map_err(|error| format!("{error:#}")))
        .clone()
        .map_err(|error| anyhow!("ONNX Runtime didn't start: {error}"))
}

#[cfg(windows)]
fn start(dir: &Path) -> Result<Environment> {
    const RUNTIME: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/onnxruntime.dll.deflate"));
    let path = dir.join(format!("onnxruntime-{}.dll", env!("HERMES_LITE_ONNXRUNTIME")));
    if !path.exists() {
        let dll = miniz_oxide::inflate::decompress_to_vec(RUNTIME).map_err(|error| anyhow!("{error:?}"))?;
        std::fs::create_dir_all(dir)?;
        let partial = path.with_extension("part");
        std::fs::write(&partial, dll)?;
        std::fs::rename(&partial, &path)?;
    }
    Ok(ort::init_from(&path)?.with_name("hermes-lite-pet-hd").build()?)
}

#[cfg(not(windows))]
fn start(_: &Path) -> Result<Environment> {
    Ok(ort::init().with_name("hermes-lite-pet-hd").build()?)
}

fn session(dir: &Path) -> Result<Session> {
    let environment = environment(dir)?;
    Session::builder(&environment)
        .and_then(|builder| Ok(builder.with_optimization_level(GraphOptimizationLevel::Level3)?.with_intra_threads(THREADS)?))
        .and_then(|mut builder| builder.commit_from_memory(MODEL))
        .map_err(|error| anyhow!("could not load the sharpening model: {error}"))
}

fn encode(image: &RgbaImage) -> Result<Vec<u8>> {
    let mut webp = Vec::new();
    image.write_to(&mut Cursor::new(&mut webp), ImageFormat::WebP)?;
    Ok(webp)
}

/// Any picture at `FACTOR`×, a tile at a time; empty tiles stay empty.
fn upscale_tiled(session: &mut Session, image: &RgbaImage, progress: &Progress) -> Result<RgbaImage> {
    let (w, h) = image.dimensions();
    progress.start(w.div_ceil(TILE) * h.div_ceil(TILE));
    let mut out = RgbaImage::new(w * FACTOR, h * FACTOR);
    for ty in (0..h).step_by(TILE as usize) {
        for tx in (0..w).step_by(TILE as usize) {
            let (x0, y0) = (tx.saturating_sub(OVERLAP), ty.saturating_sub(OVERLAP));
            let (x1, y1) = ((tx + TILE + OVERLAP).min(w), (ty + TILE + OVERLAP).min(h));
            let tile = imageops::crop_imm(image, x0, y0, x1 - x0, y1 - y0).to_image();
            progress.step();
            if painted(&tile).is_none() {
                continue;
            }
            let large = upscale(session, &tile)?;
            let sized = imageops::resize(&large, tile.width() * FACTOR, tile.height() * FACTOR, imageops::FilterType::Lanczos3);
            // Keep the tile's own part; the overlap was only context.
            let (own_w, own_h) = (TILE.min(w - tx), TILE.min(h - ty));
            let own = imageops::crop_imm(&sized, (tx - x0) * FACTOR, (ty - y0) * FACTOR, own_w * FACTOR, own_h * FACTOR).to_image();
            imageops::replace(&mut out, &own, i64::from(tx * FACTOR), i64::from(ty * FACTOR));
        }
    }
    Ok(out)
}

fn upscale_sheet(dir: &Path, bytes: &[u8], (frame_w, frame_h): (u32, u32), progress: &Progress) -> Result<Vec<u8>> {
    let sheet = image::load_from_memory(bytes).context("unreadable pet sheet")?.into_rgba8();
    let (cols, rows) = (sheet.width() / frame_w, sheet.height() / frame_h);
    anyhow::ensure!(cols > 0 && rows > 0, "the pet sheet is smaller than one frame");
    let mut session = session(dir)?;
    progress.start(cols * rows);
    let mut out = RgbaImage::new(cols * frame_w * FACTOR, rows * frame_h * FACTOR);
    for row in 0..rows {
        for col in 0..cols {
            let cell = imageops::crop_imm(&sheet, col * frame_w, row * frame_h, frame_w, frame_h).to_image();
            progress.step();
            // Only the pose (plus a margin) goes through the model: most of a
            // cell is empty, and an empty cell stays empty.
            let Some((left, top, right, bottom)) = painted(&cell) else { continue };
            let (left, top) = (left.saturating_sub(MARGIN), top.saturating_sub(MARGIN));
            let (right, bottom) = ((right + MARGIN).min(frame_w), (bottom + MARGIN).min(frame_h));
            let pose = imageops::crop_imm(&cell, left, top, right - left, bottom - top).to_image();
            let large = upscale(&mut session, &pose)?;
            let sized = imageops::resize(&large, pose.width() * FACTOR, pose.height() * FACTOR, imageops::FilterType::Lanczos3);
            let (x, y) = ((col * frame_w + left) * FACTOR, (row * frame_h + top) * FACTOR);
            imageops::replace(&mut out, &sized, i64::from(x), i64::from(y));
        }
    }
    encode(&out)
}

/// Painted bounds `(left, top, right, bottom)` (exclusive) of a cell.
fn painted(cell: &RgbaImage) -> Option<(u32, u32, u32, u32)> {
    let (mut left, mut top, mut right, mut bottom) = (u32::MAX, u32::MAX, 0, 0);
    for (x, y, pixel) in cell.enumerate_pixels() {
        if pixel.0[3] > CLEAR {
            (left, top) = (left.min(x), top.min(y));
            (right, bottom) = (right.max(x + 1), bottom.max(y + 1));
        }
    }
    (left < right).then_some((left, top, right, bottom))
}

/// How much of what the model darkened beyond the original goes back.
const LIFT: f32 = 0.6;

/// One pose ×`MODEL_SCALE`: colour and transparency each through the model.
///
/// The model inks her outlines about half as thick again and darker than the
/// original, so she looks cut out with a black pen. Nothing is trimmed (thin
/// strands of hair stay whole): wherever it drew darker than the original's
/// colour at that spot, most of the difference is given back.
fn upscale(session: &mut Session, pose: &RgbaImage) -> Result<RgbaImage> {
    let (w, h) = pose.dimensions();
    let bled = bled(pose);
    let colour = run(session, &bled, w, h)?;
    let alpha: Vec<f32> = pose.pixels().flat_map(|pixel| [f32::from(pixel.0[3]) / 255.; 3]).collect();
    let alpha = run(session, &alpha, w, h)?;
    let (big_w, big_h) = (w * MODEL_SCALE, h * MODEL_SCALE);
    let plane = (big_w * big_h) as usize;
    // The original's colours at the same size, smoothly.
    let original = RgbImage::from_fn(w, h, |x, y| {
        let at = 3 * (y * w + x) as usize;
        Rgb([0, 1, 2].map(|c| (bled[at + c] * 255.).round() as u8))
    });
    let original = imageops::resize(&original, big_w, big_h, imageops::FilterType::CatmullRom);
    let luma = |[r, g, b]: [f32; 3]| 0.299 * r + 0.587 * g + 0.114 * b;
    let byte = |value: f32| (value.clamp(0., 1.) * 255.).round() as u8;
    Ok(RgbaImage::from_fn(big_w, big_h, |x, y| {
        let at = (y * big_w + x) as usize;
        let a = (alpha[at] + alpha[plane + at] + alpha[2 * plane + at]) / 3.;
        // The model leaves a faint haze around her; clear it (colour too, so
        // the cached file stays small).
        if a < 0.04 {
            return Rgba([0; 4]);
        }
        let drawn = [colour[at], colour[plane + at], colour[2 * plane + at]];
        let was = original.get_pixel(x, y).0.map(|c| f32::from(c) / 255.);
        let lift = LIFT * (luma(was) - luma(drawn)).max(0.);
        Rgba([byte(drawn[0] + lift), byte(drawn[1] + lift), byte(drawn[2] + lift), byte(a)])
    }))
}

/// Run the model on interleaved RGB (0..1); returns planar RGB ×4.
fn run(session: &mut Session, rgb: &[f32], w: u32, h: u32) -> Result<Vec<f32>> {
    let (w, h) = (w as usize, h as usize);
    let mut planar = vec![0f32; 3 * w * h];
    for (index, value) in rgb.iter().enumerate() {
        planar[(index % 3) * w * h + index / 3] = *value;
    }
    let input = Tensor::from_array(([1usize, 3, h, w], planar)).map_err(|error| anyhow!("{error}"))?;
    let outputs = session.run(ort::inputs!["in" => input]).map_err(|error| anyhow!("{error}"))?;
    let (_, values) = outputs["out"].try_extract_tensor::<f32>().map_err(|error| anyhow!("{error}"))?;
    Ok(values.to_vec())
}

/// Interleaved RGB (0..1) with each edge colour spread a few pixels into the
/// transparent area: transparent pixels are usually black, which the model
/// would otherwise draw as a dark rim around her.
fn bled(pose: &RgbaImage) -> Vec<f32> {
    let (w, h) = pose.dimensions();
    let mut known: Vec<bool> = pose.pixels().map(|pixel| pixel.0[3] > CLEAR).collect();
    let mut rgb: Vec<[f32; 3]> = pose.pixels().map(|pixel| pixel.0).map(|[r, g, b, _]| [r, g, b].map(|c| f32::from(c) / 255.)).collect();
    for _ in 0..MARGIN {
        let (before, colours) = (known.clone(), rgb.clone());
        for y in 0..h {
            for x in 0..w {
                let at = (y * w + x) as usize;
                if before[at] {
                    continue;
                }
                let (mut sum, mut count) = ([0f32; 3], 0f32);
                for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, 1), (-1, 1), (1, -1)] {
                    let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                    if nx < 0 || ny < 0 || nx >= i64::from(w) || ny >= i64::from(h) {
                        continue;
                    }
                    let near = (ny as u32 * w + nx as u32) as usize;
                    if before[near] {
                        (0..3).for_each(|c| sum[c] += colours[near][c]);
                        count += 1.;
                    }
                }
                if count > 0. {
                    rgb[at] = sum.map(|c| c / count);
                    known[at] = true;
                }
            }
        }
    }
    rgb.into_iter().flatten().collect()
}
