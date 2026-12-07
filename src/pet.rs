//! Desktop pet core: the activity → animation priority, the gateway's
//! spritesheet payload, and the decoded sprite art. The rules and pixel preparation run without a window;
//! finished pages acquire their GPU lifetime on publication; `app/pet_*` owns the timers, windows and RPCs.
//!
//! The priority order mirrors `agent/pet/state.py` on the gateway so Lite,
//! the TUI and the official desktop all show the same pose for the same work.

use std::{collections::HashMap, sync::{Arc, OnceLock}};

use anyhow::{Context, Result};
use base64::Engine;
use gpui::RenderImage;
use image::{Frame, imageops::FilterType};
use serde_json::Value;

pub const FRAME_W: u32 = 192;
/// Largest texture side the GPU backends take (wgpu's default on Linux).
#[cfg(target_os = "linux")]
const MAX_TEXTURE: u32 = 8192;
#[cfg(not(target_os = "linux"))]
const MAX_TEXTURE: u32 = 16384;
pub const FRAME_H: u32 = 208;
pub const LOOP_MS: u32 = 1100;
pub const DEFAULT_SCALE: f32 = 0.33;
pub const MIN_SCALE: f32 = 0.1;
pub const MAX_SCALE: f32 = 3.0;
const DEFAULT_FRAMES: u32 = 8;

/// The pet's files (looks, moves, games, shared records) live in the default
/// profile: one mascot for the whole app, however many profiles the open tabs use.
pub const PET_PROFILE: &str = "default";

/// The brain talks in a profile of its own, so Hermes' after-turn reviews of
/// its perception reports never grow skills or memories in the profile the
/// owner works in, and the owner's skills and memories stay out of the pet.
pub const BRAIN_PROFILE: &str = "lite-pet";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PetState {
    #[default]
    Idle,
    Wave,
    Run,
    Failed,
    Review,
    Jump,
    Waiting,
}

impl PetState {
    pub const ALL: [Self; 7] = [
        Self::Idle,
        Self::Wave,
        Self::Run,
        Self::Review,
        Self::Waiting,
        Self::Jump,
        Self::Failed,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Wave => "wave",
            Self::Run => "run",
            Self::Failed => "failed",
            Self::Review => "review",
            Self::Jump => "jump",
            Self::Waiting => "waiting",
        }
    }

    /// Row names that may hold this state, best first: current Petdex sheets
    /// name some rows differently from the legacy 8-row atlas.
    fn row_aliases(self) -> &'static [&'static str] {
        match self {
            Self::Wave => &["wave", "waving"],
            Self::Jump => &["jump", "jumping"],
            Self::Run => &["run", "running"],
            Self::Idle => &["idle"],
            Self::Failed => &["failed"],
            Self::Review => &["review"],
            Self::Waiting => &["waiting"],
        }
    }
}

/// Coarse activity signals; only one pose can show, so the most salient wins.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Signals {
    pub error: bool,
    pub celebrate: bool,
    pub just_completed: bool,
    pub awaiting_input: bool,
    pub tool_running: bool,
    pub reasoning: bool,
    pub busy: bool,
}

impl Signals {
    /// Several tabs can work at once; the pet shows their union.
    pub fn merge(self, other: Self) -> Self {
        Self {
            error: self.error || other.error,
            celebrate: self.celebrate || other.celebrate,
            just_completed: self.just_completed || other.just_completed,
            awaiting_input: self.awaiting_input || other.awaiting_input,
            tool_running: self.tool_running || other.tool_running,
            reasoning: self.reasoning || other.reasoning,
            busy: self.busy || other.busy,
        }
    }
}

pub fn derive_state(signals: Signals) -> PetState {
    // A paused turn waits on the user even mid tool call, so `awaiting_input`
    // outranks the in-flight signals below it.
    [
        (signals.error, PetState::Failed),
        (signals.celebrate, PetState::Jump),
        (signals.just_completed, PetState::Wave),
        (signals.awaiting_input, PetState::Waiting),
        (signals.tool_running, PetState::Run),
        (signals.reasoning, PetState::Review),
        (signals.busy, PetState::Run),
    ]
    .into_iter()
    .find_map(|(active, state)| active.then_some(state))
    .unwrap_or(PetState::Idle)
}

/// `pet.info.meta`: enough to tell whether the cached sheet is still current.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PetMeta {
    pub enabled: bool,
    pub slug: String,
    pub display_name: String,
    pub scale: f32,
    pub revision: String,
}

impl PetMeta {
    pub fn parse(value: &Value) -> Self {
        let enabled = value["enabled"] == true;
        Self {
            enabled,
            slug: text(value, "slug"),
            display_name: text(value, "displayName"),
            scale: value["scale"]
                .as_f64()
                .map_or(DEFAULT_SCALE, |scale| scale as f32)
                .clamp(MIN_SCALE, MAX_SCALE),
            revision: text(value, "spritesheetRevision"),
        }
    }

    pub fn name(&self) -> &str {
        if self.display_name.is_empty() {
            &self.slug
        } else {
            &self.display_name
        }
    }
}

/// Frame geometry for one spritesheet (`pet.info` / `pet.hatch` payloads).
#[derive(Clone, Debug, PartialEq)]
pub struct SheetLayout {
    pub frame_w: u32,
    pub frame_h: u32,
    pub frames_per_state: u32,
    pub loop_ms: u32,
    pub rows: Vec<String>,
    frames_by_row: HashMap<String, u32>,
    frames_by_state: HashMap<String, u32>,
}

impl Default for SheetLayout {
    fn default() -> Self {
        Self {
            frame_w: FRAME_W,
            frame_h: FRAME_H,
            frames_per_state: DEFAULT_FRAMES,
            loop_ms: LOOP_MS,
            rows: ["idle", "wave", "run", "failed", "review", "jump", "extra1", "extra2"]
                .map(str::to_owned)
                .into(),
            frames_by_row: HashMap::new(),
            frames_by_state: HashMap::new(),
        }
    }
}

impl SheetLayout {
    pub fn parse(value: &Value) -> Self {
        let fallback = Self::default();
        let positive = |key: &str, default: u32| {
            value[key]
                .as_u64()
                .filter(|value| *value > 0)
                .map_or(default, |value| value.min(4096) as u32)
        };
        let counts = |key: &str| {
            value[key]
                .as_object()
                .map(|map| {
                    map.iter()
                        .filter_map(|(name, count)| Some((name.clone(), count.as_u64()? as u32)))
                        .collect()
                })
                .unwrap_or_default()
        };
        let rows: Vec<String> = value["stateRows"]
            .as_array()
            .map(|rows| {
                rows.iter()
                    .filter_map(|row| row.as_str().map(str::to_owned))
                    .collect()
            })
            .filter(|rows: &Vec<String>| !rows.is_empty())
            .unwrap_or(fallback.rows);
        Self {
            frame_w: positive("frameW", FRAME_W),
            frame_h: positive("frameH", FRAME_H),
            frames_per_state: positive("framesPerState", DEFAULT_FRAMES),
            loop_ms: positive("loopMs", LOOP_MS),
            rows,
            frames_by_row: counts("framesByRow"),
            frames_by_state: counts("framesByState"),
        }
    }

    /// The same sheet with every cell `factor` times larger (a redrawn copy).
    pub fn scaled(&self, factor: u32) -> Self {
        Self { frame_w: self.frame_w * factor, frame_h: self.frame_h * factor, ..self.clone() }
    }

    pub fn row_index(&self, name: &str) -> Option<usize> {
        self.rows.iter().position(|row| row == name)
    }

    /// Limit learned strips independently of the base sheet. A large custom
    /// single-frame pet with no learned rows keeps its full native resolution.
    pub fn display_cell(&self, requested: (u32, u32), has_moves: bool) -> (u32, u32) {
        let (w, h) = if requested.0 >= self.frame_w || requested.1 >= self.frame_h {
            (self.frame_w, self.frame_h)
        } else {
            (requested.0.max(1), requested.1.max(1))
        };
        if has_moves {
            fit_texture_cell(w, h, crate::pet_moves::MAX_FRAMES as u32, 2)
        } else {
            (w, h)
        }
    }

    /// Row for `state`; idle (row 0) when the sheet has no such row.
    pub fn state_row(&self, state: PetState) -> usize {
        state
            .row_aliases()
            .iter()
            .find_map(|name| self.row_index(name))
            .unwrap_or(0)
    }

    /// Real frames in `row` so the animation never steps into blank padding.
    pub fn frames_in_row(&self, row: usize, state: Option<PetState>) -> u32 {
        let by_row = self
            .rows
            .get(row)
            .and_then(|name| self.frames_by_row.get(name));
        let by_state = state.and_then(|state| self.frames_by_state.get(state.key()));
        by_row
            .or(by_state)
            .copied()
            .unwrap_or(self.frames_per_state)
            .max(1)
    }

    pub fn frame_ms(&self, frames: u32) -> u64 {
        u64::from(self.loop_ms / frames.max(1)).max(40)
    }
}

/// Full `pet.info`/`pet.hatch` payload: identity, geometry and (when sent)
/// the encoded spritesheet.
pub struct SheetPayload {
    pub meta: PetMeta,
    pub layout: SheetLayout,
    pub bytes: Option<Vec<u8>>,
    pub unchanged: bool,
}

impl SheetPayload {
    pub fn parse(value: &Value) -> Self {
        let mut meta = PetMeta::parse(value);
        if !value["enabled"].is_boolean() {
            // `pet.hatch` previews carry no `enabled` flag but are always drawable.
            meta.enabled = !meta.slug.is_empty();
        }
        Self {
            meta,
            layout: SheetLayout::parse(value),
            bytes: value["spritesheetBase64"].as_str().and_then(|data| {
                base64::engine::general_purpose::STANDARD
                    .decode(data.as_bytes())
                    .ok()
            }),
            unchanged: value["spritesheetUnchanged"] == true,
        }
    }
}

/// The decoded sheet, resampled once to the on-screen cell size so drawing is
/// a clipped offset into one texture rather than per-frame images.
#[derive(Clone)]
pub struct PetArt {
    base: Arc<PetPage>,
    moves: Vec<MovePage>,
    footing: (u32, u32),
    /// Cell size in device pixels.
    pub cell_w: u32,
    pub cell_h: u32,
    pub cols: u32,
    pub rows: u32,

    /// (rest, blink) idle frames when the sheet has a blink: standing pets
    /// hold the rest frame and blink instead of looping the idle sway.
    pub blink: Option<(u32, u32)>,
    /// Empty space under the feet, as a fraction of the cell height.
    pub foot_gap: f32,
    /// Half the painted body width, as a fraction of the cell width.
    pub body_half: f32,
    /// Painted height of the standing pet, relative to one cell.
    pub body_height: f32,
    /// Where guide lines put each learned move's seat or wall edge.
    pub guides: std::collections::HashMap<String, crate::pet_moves::Guides>,
    /// Her main colour (0xRRGGBB): the game frame and its stickers follow it.
    pub accent: u32,
}

/// One immutable GPU image. Base poses share a page; each learned move shares a
/// page with its mirror. Hit testing reads the very same pixels that are painted.
pub struct PetPage {
    pub image: Arc<RenderImage>,
    pub cols: u32,
    pub rows: u32,
    lifetime: OnceLock<gpui::Entity<()>>,
}

impl PetPage {
    fn new(mut rgba: image::RgbaImage, w: u32, h: u32) -> Arc<Self> {
        let (cols, rows) = (rgba.width() / w, rgba.height() / h);
        for pixel in rgba.pixels_mut() {
            pixel.0.swap(0, 2);
        }
        Arc::new(Self {
            image: Arc::new(RenderImage::new([Frame::new(rgba)])),
            cols,
            rows,
            lifetime: OnceLock::new(),
        })
    }

    fn publish(&self, cx: &mut gpui::App) {
        self.lifetime
            .get_or_init(|| crate::media::image_lifetime(self.image.clone(), cx));
    }
}

#[derive(Clone)]
struct MovePage {
    name: String,
    source: Arc<Vec<u8>>,
    frames: u32,
    page: Arc<PetPage>,
    guide: crate::pet_moves::Guides,
}

/// Her main colour: the most common clearly coloured hue in the first idle
/// frame (skin, outlines and greys don't count), averaged within its bucket.
fn accent_color(sheet: &image::RgbaImage, cell_w: u32, cell_h: u32, row: u32) -> u32 {
    const BUCKETS: usize = 24;
    let mut sums = [[0f64; 4]; BUCKETS];
    let top = row * cell_h;
    for y in top..(top + cell_h).min(sheet.height()) {
        for x in 0..cell_w.min(sheet.width()) {
            let [r, g, b, a] = sheet.get_pixel(x, y).0;
            if a < 200 {
                continue;
            }
            let (rf, gf, bf) = (f64::from(r) / 255., f64::from(g) / 255., f64::from(b) / 255.);
            let (max, min) = (rf.max(gf).max(bf), rf.min(gf).min(bf));
            let (light, chroma) = ((max + min) / 2., max - min);
            if chroma < 0.18 || !(0.25..=0.88).contains(&light) {
                continue;
            }
            let hue = if max == rf {
                ((gf - bf) / chroma).rem_euclid(6.)
            } else if max == gf {
                (bf - rf) / chroma + 2.
            } else {
                (rf - gf) / chroma + 4.
            } * 60.;
            // Skin and hair-blonde tones are everywhere and say little.
            if (15.0..45.0).contains(&hue) && light > 0.6 {
                continue;
            }
            let bucket = ((hue / 360. * BUCKETS as f64) as usize).min(BUCKETS - 1);
            let sum = &mut sums[bucket];
            sum[0] += f64::from(r);
            sum[1] += f64::from(g);
            sum[2] += f64::from(b);
            sum[3] += 1.;
        }
    }
    let Some(best) = sums.iter().max_by(|a, b| a[3].total_cmp(&b[3])).filter(|sum| sum[3] >= 30.) else {
        return 0x9b7fd6;
    };
    let channel = |i: usize| ((best[i] / best[3]).round() as u32).min(255);
    (channel(0) << 16) | (channel(1) << 8) | channel(2)
}

/// Find a blink in the idle row: the frame whose eye area has clearly fewer
/// dark "pupil" pixels than the others. Returns (rest, blink): the pet stands
/// on the open-eyed frame closest to the blink pose, so a blink changes only
/// the eyes even when the sheet's idle row also sways.
fn blink_frame(sheet: &image::RgbaImage, row: u32, frames: u32, cell_w: u32, cell_h: u32) -> Option<(u32, u32)> {
    if frames < 2 {
        return None;
    }
    let pixel = |frame: u32, x: u32, y: u32| sheet.get_pixel(frame * cell_w + x, row * cell_h + y).0;
    let eyes_y = (cell_h * 28 / 100)..(cell_h * 46 / 100);
    let eyes_x = (cell_w * 30 / 100)..(cell_w * 70 / 100);
    let (dark, painted): (Vec<u32>, Vec<u32>) = (0..frames)
        .map(|frame| {
            let (mut dark, mut painted) = (0, 0);
            for y in eyes_y.clone() {
                for x in eyes_x.clone() {
                    let [r, g, b, a] = pixel(frame, x, y);
                    let luma = (u32::from(r) * 3 + u32::from(g) * 6 + u32::from(b)) / 10;
                    if a > 200 {
                        painted += 1;
                        if luma < 110 {
                            dark += 1;
                        }
                    }
                }
            }
            (dark, painted)
        })
        .unzip();
    // Ragged rows pad with blank frames; only frames with a face count.
    let painted_floor = painted[0] / 2;
    let real: Vec<usize> = (0..frames as usize).filter(|frame| painted[*frame] > painted_floor).collect();
    let mut sorted: Vec<u32> = real.iter().map(|frame| dark[*frame]).collect();
    sorted.sort_unstable();
    let median = *sorted.get(sorted.len() / 2)? as f32;
    let blink = *real.iter().min_by_key(|frame| dark[**frame])?;
    let fewest = dark[blink] as f32;
    // Clearly fewer pupils than the other real frames.
    if real.len() < 2 || median < 8. || fewest > median * 0.8 {
        return None;
    }
    let blink = blink as u32;
    let distance = |frame: u32| -> u64 {
        let mut total = 0u64;
        for y in (0..cell_h).step_by(2) {
            for x in (0..cell_w).step_by(2) {
                let (a, b) = (pixel(frame, x, y), pixel(blink, x, y));
                total += (0..4).map(|i| u64::from(a[i].abs_diff(b[i]))).sum::<u64>();
            }
        }
        total
    };
    let rest = (0..frames)
        .filter(|frame| *frame != blink && painted[*frame as usize] > painted_floor && dark[*frame as usize] as f32 > fewest / 0.8)
        .min_by_key(|frame| distance(*frame))?;
    Some((rest, blink))
}

/// The gateway draws a pet on a flat #FF00FF backdrop (#00FF00 when she
/// wears magenta) and keys it out with a hard cut, so a few pixels on her
/// edge keep a tint of it: pink specks on lilac hair, which a larger drawing
/// (高清) makes plainer still. Those take the colour of her untinted
/// neighbours; nothing is removed, so her shape stays as drawn.
///
/// Only a sheet that looks keyed is touched: the tint sits on the cut edge,
/// and inside her it is next to absent (under 0.1% of her pixels; a pet that
/// really wears the colour has it by the thousand). Of the two backdrops,
/// only the one whose leftovers dominate is treated, so a green-haired pet
/// keyed on magenta keeps her hair.
pub fn clear_key_fringe(sheet: &mut image::RgbaImage) {
    const EDGE: i64 = 2;
    let (w, h) = sheet.dimensions();
    let painted = |pixel: &image::Rgba<u8>| pixel.0[3] > 16;
    let magenta = |[r, g, b, _]: [u8; 4]| r > 150 && b > 150 && f32::from(g) < 0.6 * f32::from(r.min(b));
    let green = |[r, g, b, _]: [u8; 4]| g > 150 && f32::from(r) < 0.6 * f32::from(g) && f32::from(b) < 0.6 * f32::from(g);
    // Within EDGE pixels of transparency.
    let near_clear = |x: u32, y: u32| {
        (-EDGE..=EDGE).any(|dy| {
            (-EDGE..=EDGE).any(|dx| {
                let (nx, ny) = (i64::from(x) + dx, i64::from(y) + dy);
                nx < 0 || ny < 0 || nx >= i64::from(w) || ny >= i64::from(h) || !painted(sheet.get_pixel(nx as u32, ny as u32))
            })
        })
    };
    let mut total = 0usize;
    let (mut edges, mut insides): ([Vec<(u32, u32)>; 2], [usize; 2]) = ([Vec::new(), Vec::new()], [0, 0]);
    for (x, y, pixel) in sheet.enumerate_pixels() {
        if !painted(pixel) {
            continue;
        }
        total += 1;
        for (index, tinted) in [magenta(pixel.0), green(pixel.0)].into_iter().enumerate() {
            if !tinted {
                continue;
            }
            if near_clear(x, y) {
                edges[index].push((x, y));
            } else {
                insides[index] += 1;
            }
        }
    }
    let key = if edges[0].len() >= edges[1].len() { 0 } else { 1 };
    let tinted = |pixel: [u8; 4]| if key == 0 { magenta(pixel) } else { green(pixel) };
    if edges[key].is_empty() || insides[key] * 1000 > total {
        return;
    }
    for &(x, y) in &edges[key] {
        let (mut sum, mut count) = ([0u32; 3], 0u32);
        for dy in -EDGE..=EDGE {
            for dx in -EDGE..=EDGE {
                let (nx, ny) = (i64::from(x) + dx, i64::from(y) + dy);
                if nx < 0 || ny < 0 || nx >= i64::from(w) || ny >= i64::from(h) {
                    continue;
                }
                let near = sheet.get_pixel(nx as u32, ny as u32).0;
                if near[3] > 16 && !tinted(near) {
                    (0..3).for_each(|c| sum[c] += u32::from(near[c]));
                    count += 1;
                }
            }
        }
        if count > 0 {
            let pixel = sheet.get_pixel_mut(x, y);
            (0..3).for_each(|c| pixel.0[c] = (sum[c] / count) as u8);
        }
    }
}

fn fit_texture_cell(w: u32, h: u32, cols: u32, rows: u32) -> (u32, u32) {
    let fit = (MAX_TEXTURE as f32 / (rows * h) as f32).min(MAX_TEXTURE as f32 / (cols * w) as f32);
    if fit < 1. { (((w as f32 * fit) as u32).max(1), ((h as f32 * fit) as u32).max(1)) }
    else { (w, h) }
}

impl PetArt {
    pub fn decode(bytes: &[u8], layout: &SheetLayout, device_scale: f32) -> Result<Self> {
        let cell = |side: u32| (side as f32 * device_scale).round() as u32;
        Self::decode_base(bytes, layout, (cell(layout.frame_w), cell(layout.frame_h)))
    }

    pub fn decode_base(bytes: &[u8], layout: &SheetLayout, cell: (u32, u32)) -> Result<Self> {
        use image::imageops;
        let format = image::guess_format(bytes).context("unknown spritesheet format")?;
        let mut sheet = crate::media::decode_raster(bytes, format)?.into_rgba8();
        clear_key_fringe(&mut sheet);
        let (fw, fh) = (layout.frame_w, layout.frame_h);
        let (cols, rows) = (sheet.width() / fw, sheet.height() / fh);
        anyhow::ensure!(cols > 0 && rows > 0, "sheet is smaller than one frame");
        let (w, h) = layout.display_cell(cell, false);
        let (w, h) = fit_texture_cell(w, h, cols, rows);
        let base = if sheet.dimensions() == (cols * fw, rows * fh) {
            sheet
        } else {
            imageops::crop_imm(&sheet, 0, 0, cols * fw, rows * fh).to_image()
        };
        let idle = layout.state_row(PetState::Idle).min(rows as usize - 1);
        let original_idle = imageops::crop_imm(&base, 0, idle as u32 * fh, fw, fh).to_image();
        let (height, foot) = crate::pet_moves::footing(&original_idle, fw, fh);
        let scaled = |value: u32| (value as f32 * h as f32 / fh as f32).round() as u32;
        let footing = (scaled(height), scaled(foot));
        let base = if (w, h) == (fw, fh) {
            base
        } else {
            imageops::resize(&base, cols * w, rows * h, FilterType::CatmullRom)
        };
        let idle_cell = imageops::crop_imm(&base, 0, idle as u32 * h, w, h).to_image();
        let alpha: Vec<_> = idle_cell.pixels().map(|p| p[3]).collect();
        let (foot_gap, body_half) = body_metrics(&alpha, w as usize, w, h, 0);
        let blink = blink_frame(
            &base,
            idle as u32,
            layout.frames_in_row(idle, Some(PetState::Idle)).min(cols),
            w,
            h,
        );
        let accent = accent_color(&base, w, h, idle as u32);
        Ok(Self {
            base: PetPage::new(base, w, h),
            moves: Vec::new(),
            footing,
            cell_w: w,
            cell_h: h,
            cols,
            rows,
            blink,
            foot_gap,
            body_half,
            body_height: footing.0 as f32 / h as f32,
            guides: HashMap::new(),
            accent,
        })
    }

    pub fn with_moves(mut self, moves: &[(String, Arc<Vec<u8>>, u32)]) -> Self {
        let prior = std::mem::take(&mut self.moves);
        self.guides.clear();
        for (name, bytes, frames) in moves {
            let entry =
                if let Some(old) = prior.iter().find(|m| {
                    m.name == *name && m.frames == *frames && Arc::ptr_eq(&m.source, bytes)
                }) {
                    old.clone()
                } else {
                    let (w, h) = (self.cell_w, self.cell_h);
                    let Ok((strip, guide)) =
                        crate::pet_moves::fit_strip(bytes, w, h, *frames, self.footing)
                    else {
                        continue;
                    };
                    let mut page = image::RgbaImage::new(strip.width(), 2 * h);
                    image::imageops::replace(&mut page, &strip, 0, 0);
                    for col in 0..strip.width() / w {
                        let mirrored = image::imageops::flip_horizontal(
                            &*image::imageops::crop_imm(&strip, col * w, 0, w, h),
                        );
                        image::imageops::replace(&mut page, &mirrored, (col * w) as i64, h as i64);
                    }
                    MovePage {
                        name: name.clone(),
                        source: bytes.clone(),
                        frames: *frames,
                        page: PetPage::new(page, w, h),
                        guide,
                    }
                };
            self.guides.insert(name.clone(), entry.guide);
            self.moves.push(entry);
        }
        self
    }

    pub fn publish(&self, cx: &mut gpui::App) {
        self.base.publish(cx);
        for m in &self.moves {
            m.page.publish(cx);
        }
    }

    pub fn move_rows(&self) -> HashMap<String, (usize, u32)> {
        self.moves
            .iter()
            .enumerate()
            .flat_map(|(i, m)| {
                let row = self.base.rows as usize + i * 2;
                [
                    (m.name.clone(), (row, m.page.cols)),
                    (format!("{}~", m.name), (row + 1, m.page.cols)),
                ]
            })
            .collect()
    }

    pub fn page(&self, row: usize) -> (&PetPage, u32) {
        if let Some(i) = row.checked_sub(self.base.rows as usize)
            && let Some(m) = self.moves.get(i / 2)
        {
            return (&m.page, (i % 2) as u32);
        }
        (&self.base, row.min(self.base.rows as usize - 1) as u32)
    }

    /// Whether the sprite has paint under a point (device pixels inside the
    /// cell) — the desktop overlay lets clicks through everywhere else.
    /// Tip of a right-facing outstretched limb in the lower half of a sprite.
    pub fn low_reach(&self, row: usize, col: u32, top: f32) -> (f32, f32) {
        let w = self.cell_w;
        let h = self.cell_h;
        for x in (w / 2..w).rev() {
            let mut total = 0;
            let mut count = 0;
            for y in (h as f32 * top) as u32..h {
                if self.opaque_at(row, col, x as f32, y as f32) {
                    total += y;
                    count += 1;
                }
            }
            if count >= 2 { return (x as f32 / w as f32, total as f32 / (count * h) as f32); }
        }
        (0.5, 0.85)
    }

    pub fn opaque_at(&self, row: usize, col: u32, x: f32, y: f32) -> bool {
        if x < 0. || y < 0. || x >= self.cell_w as f32 || y >= self.cell_h as f32 {
            return false;
        }
        let (page, row) = self.page(row);
        let px = col.min(page.cols - 1) * self.cell_w + x as u32;
        let py = row * self.cell_h + y as u32;
        let index = py as usize * (page.cols * self.cell_w) as usize + px as usize;
        page.image.as_bytes(0).and_then(|pixels| pixels.get(4 * index + 3)).is_some_and(|a| *a > 24)
    }
}

/// Decode a `data:image/...;base64,` URI (pet thumbnails and drafts).
pub fn data_uri_bytes(uri: &str) -> Option<Vec<u8>> {
    let (_, data) = uri.split_once(";base64,")?;
    base64::engine::general_purpose::STANDARD
        .decode(data.trim().as_bytes())
        .ok()
}

pub fn render_data_uri(uri: &str, max_w: u32, max_h: u32) -> Option<Arc<RenderImage>> {
    crate::media::render_encoded_image(&data_uri_bytes(uri)?, max_w, max_h).ok()
}

fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn priority_matches_the_gateway_order() {
        let all = Signals {
            error: true,
            celebrate: true,
            just_completed: true,
            awaiting_input: true,
            tool_running: true,
            reasoning: true,
            busy: true,
        };
        assert_eq!(derive_state(all), PetState::Failed);
        assert_eq!(
            derive_state(Signals { error: false, ..all }),
            PetState::Jump
        );
        let waiting_mid_tool = Signals {
            awaiting_input: true,
            tool_running: true,
            busy: true,
            ..Default::default()
        };
        assert_eq!(derive_state(waiting_mid_tool), PetState::Waiting);
        let thinking = Signals {
            reasoning: true,
            busy: true,
            ..Default::default()
        };
        assert_eq!(derive_state(thinking), PetState::Review);
        let busy = Signals {
            busy: true,
            ..Default::default()
        };
        assert_eq!(derive_state(busy), PetState::Run);
        assert_eq!(derive_state(Signals::default()), PetState::Idle);
    }

    #[test]
    fn one_tab_waiting_outranks_another_tab_working() {
        let working = Signals {
            busy: true,
            tool_running: true,
            ..Default::default()
        };
        let asking = Signals {
            awaiting_input: true,
            ..Default::default()
        };
        assert_eq!(derive_state(working.merge(asking)), PetState::Waiting);
    }

    #[test]
    fn petdex_rows_resolve_through_aliases() {
        let layout = SheetLayout::parse(&json!({
            "stateRows": ["idle", "running-right", "running-left", "waving", "jumping",
                          "failed", "waiting", "running", "review"],
            "framesByRow": {"waving": 4, "running-right": 8},
            "framesByState": {"wave": 5},
        }));
        assert_eq!(layout.state_row(PetState::Wave), 3);
        assert_eq!(layout.state_row(PetState::Run), 7);
        assert_eq!(layout.state_row(PetState::Jump), 4);
        assert_eq!(layout.frames_in_row(3, Some(PetState::Wave)), 4);
        assert_eq!(layout.frames_in_row(0, Some(PetState::Idle)), 8);
        assert_eq!(layout.row_index("running-left"), Some(2));
    }

    #[test]
    fn legacy_sheets_fall_back_to_idle_for_missing_rows() {
        let layout = SheetLayout::parse(&json!({}));
        assert_eq!(layout.state_row(PetState::Wave), 1);
        assert_eq!(layout.state_row(PetState::Waiting), 0);
        assert_eq!(layout.frame_ms(8), 137);
    }

    #[test]
    fn hatch_payloads_without_enabled_flag_are_drawable() {
        let payload = SheetPayload::parse(&json!({"slug": "cat", "displayName": "Cat",
            "spritesheetBase64": "aGk=", "scale": 9.0}));
        assert!(payload.meta.enabled);
        assert_eq!(payload.meta.scale, MAX_SCALE);
        assert_eq!(payload.bytes.as_deref(), Some(b"hi".as_slice()));
        let off = SheetPayload::parse(&json!({"enabled": false}));
        assert!(!off.meta.enabled);
    }

    #[test]
    fn decoded_art_reports_opaque_pixels_per_cell() {
        let mut sheet = image::RgbaImage::new(FRAME_W * 2, FRAME_H);
        for (x, y, pixel) in sheet.enumerate_pixels_mut() {
            if x >= FRAME_W && (40..60).contains(&(x - FRAME_W)) && (40..60).contains(&y) {
                *pixel = image::Rgba([255, 0, 0, 255]);
            }
        }
        let mut encoded = Vec::new();
        sheet
            .write_to(
                &mut std::io::Cursor::new(&mut encoded),
                image::ImageFormat::Png,
            )
            .unwrap();
        let art = PetArt::decode(&encoded, &SheetLayout::default(), 0.5).unwrap();
        assert_eq!((art.cols, art.rows, art.cell_w, art.cell_h), (2, 1, 96, 104));
        assert!(art.opaque_at(0, 1, 25., 25.));
        assert!(!art.opaque_at(0, 0, 25., 25.));
        assert!(!art.opaque_at(0, 1, 2., 2.));
        assert!(!art.opaque_at(0, 1, -1., 25.));
    }

    #[test]
    fn standalone_custom_cells_are_not_limited_by_unrelated_action_strip_widths() {
        let layout = SheetLayout { frame_w: 2048, frame_h: 2048, ..Default::default() };
        assert_eq!(layout.display_cell((2048, 2048), false), (2048, 2048));
        assert!(layout.display_cell((2048, 2048), true).0 * crate::pet_moves::MAX_FRAMES as u32 <= MAX_TEXTURE);
    }

    #[test]
    fn learning_and_replacing_a_move_preserves_unaffected_pages_and_hit_masks() {
        let base = PetArt::decode(crate::pet_bundle::SHEET, &SheetLayout::default(), 0.33).unwrap();
        let dance = (
            "dance".to_owned(),
            Arc::new(include_bytes!("../assets/pet/xiaoke/dance.webp").to_vec()),
            8,
        );
        let sit = (
            "sit".to_owned(),
            Arc::new(include_bytes!("../assets/pet/xiaoke/sit.webp").to_vec()),
            4,
        );
        let first = base.clone().with_moves(std::slice::from_ref(&dance));
        let both = first.clone().with_moves(&[dance.clone(), sit.clone()]);
        let rows = both.move_rows();
        assert!(Arc::ptr_eq(&base.base, &both.base));
        assert!(Arc::ptr_eq(&first.moves[0].page, &both.moves[0].page));
        let (row, frames) = rows["dance"];
        assert_eq!(rows["dance~"], (row + 1, frames));
        let mut hit = false;
        for y in 0..both.cell_h {
            for x in 0..both.cell_w {
                let solid = both.opaque_at(row, 0, x as f32, y as f32);
                hit |= solid;
                assert_eq!(
                    solid,
                    both.opaque_at(row + 1, 0, (both.cell_w - 1 - x) as f32, y as f32)
                );
            }
        }
        assert!(hit);
        let replaced = both
            .clone()
            .with_moves(&[("dance".into(), sit.1.clone(), sit.2), sit]);
        assert!(!Arc::ptr_eq(&both.moves[0].page, &replaced.moves[0].page));
        assert!(Arc::ptr_eq(&both.moves[1].page, &replaced.moves[1].page));
        assert!(replaced.with_moves(&[]).move_rows().is_empty());
    }

    #[test]
    fn blink_is_found_and_a_sway_is_not_mistaken_for_one() {
        let (w, h) = (40u32, 50u32);
        let mut sheet = image::RgbaImage::new(w * 3, h);
        let body = |sheet: &mut image::RgbaImage, frame: u32, shift: u32, eyes_closed: bool| {
            for y in 5..48 {
                for x in 10..30 {
                    let colour = if (15..20).contains(&y) && (14..26).contains(&x) {
                        if eyes_closed { [250, 220, 200, 255] } else { [20, 20, 80, 255] }
                    } else {
                        [200, 160, 240, 255]
                    };
                    sheet.put_pixel(frame * w + x + shift, y, image::Rgba(colour));
                }
            }
        };
        body(&mut sheet, 0, 0, false);
        body(&mut sheet, 1, 4, false); // sways sideways
        body(&mut sheet, 2, 0, true); // blinks
        // The blink is found, and the pet rests on the open-eyed frame that
        // matches its pose (frame 0, not the swayed one).
        assert_eq!(blink_frame(&sheet, 0, 3, w, h), Some((0, 2)));
        // A sheet whose idle row only sways has no blink frame.
        assert_eq!(blink_frame(&sheet, 0, 2, w, h), None);
    }

    #[test]
    fn data_uris_decode() {
        assert_eq!(
            data_uri_bytes("data:image/png;base64,aGk=").as_deref(),
            Some(b"hi".as_slice())
        );
        assert!(data_uri_bytes("not a uri").is_none());
    }
}





/// Where the body sits in the first idle frame: (empty fraction under the
/// feet, half the painted width as a fraction of the cell).
fn body_metrics(alpha: &[u8], stride: usize, cell_w: u32, cell_h: u32, row: u32) -> (f32, f32) {
    let (mut left, mut right, mut bottom) = (cell_w, 0u32, 0u32);
    for y in 0..cell_h {
        for x in 0..cell_w {
            let index = (row * cell_h + y) as usize * stride + x as usize;
            if alpha.get(index).is_some_and(|alpha| *alpha > 40) {
                left = left.min(x);
                right = right.max(x + 1);
                bottom = bottom.max(y + 1);
            }
        }
    }
    if right <= left {
        return (0.05, 0.3);
    }
    (
        (cell_h - bottom) as f32 / cell_h as f32,
        (right - left) as f32 / 2. / cell_w as f32,
    )
}
