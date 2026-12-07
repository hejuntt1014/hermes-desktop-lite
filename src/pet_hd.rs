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
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
};

use anyhow::{Context as _, Result, anyhow};
use image::{ImageFormat, Rgba, RgbaImage, imageops};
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
const VERSION: &str = "animevideov3-x2-k";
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
    cancelled: AtomicBool,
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

    pub fn cancel(&self) { self.cancelled.store(true, Ordering::Relaxed); }

    pub fn cancelled(&self) -> bool { self.cancelled.load(Ordering::Relaxed) }

    fn check(&self) -> Result<()> {
        anyhow::ensure!(!self.cancelled(), "cancelled");
        Ok(())
    }

    fn step(&self) -> Result<()> {
        self.check()?;
        self.done.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

// Default geometry retains the existing disk cache key. A custom frame grid
// changes the model's input crops even when the source bytes are identical.
fn cache_path(dir: &Path, source: &[u8], grid: Option<(u32, u32)>) -> PathBuf {
    let digest = Sha256::digest(source);
    let name: String = digest
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let grid = grid
        .filter(|g| *g != (crate::pet::FRAME_W, crate::pet::FRAME_H))
        .map_or_else(String::new, |(w, h)| format!("-{w}x{h}"));
    dir.join(format!("{name}{grid}.{VERSION}.webp"))
}

// Xiaoke's immutable release assets use the same source hash and model version
// as the disk cache. Edited drawings automatically use the ordinary model path.
type Baked = (&'static str, &'static [u8]);

macro_rules! baked {
    ($name:literal) => { ($name, include_bytes!(concat!("../assets/pet/hd/bundled/", $name))) };
}

const SHEET: Baked = baked!("b20675276aff6e08d8dee4a7eb108925.animevideov3-x2-k.webp");
const DANCE: Baked = baked!("ea45cdc69131ffa07f1cdd5edefed9f3.animevideov3-x2-k.webp");

fn cached_bytes(path: &Path, baked: Baked) -> Option<Vec<u8>> {
    if path.file_name()?.to_str()? == baked.0 { Some(baked.1.to_vec()) } else { std::fs::read(path).ok() }
}

pub fn sharpen(
    dir: &Path,
    sheet: &[u8],
    frame: (u32, u32),
    progress: &Progress,
) -> Result<(Vec<u8>, bool)> {
    progress.check()?;
    let path = cache_path(dir, sheet, Some(frame));
    if let Some(bytes) = cached_bytes(&path, SHEET) {
        return Ok((bytes, false));
    }
    let bytes = upscale_sheet(dir, sheet, frame, progress)?;
    Ok((store(dir, &path, bytes)?, true))
}

/// A learned move's strip redrawn at twice the size when its poses are drawn
/// small; `None` when they're large enough as they are. Off the UI thread.
pub fn sharpen_move(dir: &Path, strip: &[u8], progress: &Progress) -> Result<Option<Vec<u8>>> {
    progress.check()?;
    let path = cache_path(dir, strip, None);
    if let Some(bytes) = cached_bytes(&path, DANCE) {
        return Ok(Some(bytes));
    }
    let image = image::load_from_memory(strip)
        .context("unreadable move picture")?
        .into_rgba8();
    if pose_height(&image) >= SMALL_POSE {
        return Ok(None);
    }
    progress.check()?;
    let mut session = session(dir)?;
    let bytes = encode(&upscale_tiled(&mut session, &image, progress)?)?;
    store(dir, &path, bytes).map(Some)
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

fn store(dir: &Path, path: &Path, bytes: Vec<u8>) -> Result<Vec<u8>> {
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
            progress.step()?;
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
    let mut sheet = image::load_from_memory(bytes).context("unreadable pet sheet")?.into_rgba8();
    // Before the model sees them, or it spreads the specks into her.
    crate::pet::clear_key_fringe(&mut sheet);
    let (cols, rows) = (sheet.width() / frame_w, sheet.height() / frame_h);
    anyhow::ensure!(cols > 0 && rows > 0, "the pet sheet is smaller than one frame");
    progress.check()?;
    let mut session = session(dir)?;
    progress.start(cols * rows);
    let mut out = RgbaImage::new(cols * frame_w * FACTOR, rows * frame_h * FACTOR);
    for row in 0..rows {
        for col in 0..cols {
            let cell = imageops::crop_imm(&sheet, col * frame_w, row * frame_h, frame_w, frame_h).to_image();
            progress.step()?;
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

/// One pose ×`MODEL_SCALE`: colour and transparency each through the model.
fn upscale(session: &mut Session, pose: &RgbaImage) -> Result<RgbaImage> {
    let (w, h) = pose.dimensions();
    let colour = run(session, &bled(pose), w, h)?;
    let alpha: Vec<f32> = pose.pixels().flat_map(|pixel| [f32::from(pixel.0[3]) / 255.; 3]).collect();
    let alpha = run(session, &alpha, w, h)?;
    let (big_w, big_h) = (w * MODEL_SCALE, h * MODEL_SCALE);
    let plane = (big_w * big_h) as usize;
    let byte = |value: f32| (value.clamp(0., 1.) * 255.).round() as u8;
    Ok(RgbaImage::from_fn(big_w, big_h, |x, y| {
        let at = (y * big_w + x) as usize;
        let a = (alpha[at] + alpha[plane + at] + alpha[2 * plane + at]) / 3.;
        // The model leaves a faint haze around her; clear it (colour too, so
        // the cached file stays small).
        if a < 0.04 {
            return Rgba([0; 4]);
        }
        Rgba([byte(colour[at]), byte(colour[plane + at]), byte(colour[2 * plane + at]), byte(a)])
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stock_hd_is_available_offline_without_creating_a_runtime_or_disk_cache() {
        let dir = tempfile::tempdir().unwrap();
        let grid = (crate::pet::FRAME_W, crate::pet::FRAME_H);
        let progress = Progress::default();
        let (sheet, generated) =
            sharpen(dir.path(), crate::pet_bundle::SHEET, grid, &progress).unwrap();
        assert!(!generated);
        let dance = include_bytes!("../assets/pet/xiaoke/dance.webp");
        assert!(
            sharpen_move(dir.path(), dance, &progress)
                .unwrap()
                .is_some()
        );
        assert!(dir.path().read_dir().unwrap().next().is_none());
        assert!(image::guess_format(&sheet).is_ok());
        // The same bytes with a different cell grid require different model crops.
        assert!(
            cached_bytes(&cache_path(
                dir.path(),
                crate::pet_bundle::SHEET,
                Some((96, 104))
            ), SHEET)
            .is_none()
        );
    }

    #[test]
    #[ignore = "runs the offline super-resolution model"]
    fn baked_assets_match_local_model_pixels() {
        let dir = tempfile::tempdir().unwrap();
        let progress = Progress::default();
        let compare = |source: &[u8], grid, generated: Vec<u8>| {
            let packed = cached_bytes(&cache_path(dir.path(), source, grid), if grid.is_some() { SHEET } else { DANCE }).unwrap();
            let pixels = |data: &[u8]| image::load_from_memory(data).unwrap().into_rgba8();
            let (lhs, rhs) = (pixels(&packed), pixels(&generated));
            assert_eq!(lhs.dimensions(), rhs.dimensions());
            assert!(lhs.as_raw() == rhs.as_raw());
        };
        let grid = (crate::pet::FRAME_W, crate::pet::FRAME_H);
        compare(
            crate::pet_bundle::SHEET,
            Some(grid),
            upscale_sheet(dir.path(), crate::pet_bundle::SHEET, grid, &progress).unwrap(),
        );
        let dance = include_bytes!("../assets/pet/xiaoke/dance.webp");
        let image = image::load_from_memory(dance).unwrap().into_rgba8();
        let mut model = session(dir.path()).unwrap();
        compare(
            dance,
            None,
            encode(&upscale_tiled(&mut model, &image, &progress).unwrap()).unwrap(),
        );
    }

    #[test]
    fn a_cancelled_job_does_not_open_the_model_or_write_a_cache_file() {
        let dir = tempfile::tempdir().unwrap();
        let progress = Progress::default();
        progress.cancel();
        assert!(sharpen(dir.path(), b"custom", (192, 208), &progress).is_err());
        assert!(progress.step().is_err());
        assert!(dir.path().read_dir().unwrap().next().is_none());
    }
}
