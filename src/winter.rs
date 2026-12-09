//! The 冬夜 theme's weather: snow falling behind and in front of the window,
//! settling on the composer, the status bar and the user's messages, icicles
//! under the tab strip that the pointer melts and snaps off, and frost it can
//! wipe off. The agent drives it: a running turn raises the wind, tool calls
//! grow the icicles, a finished turn sends an aurora across, a failed one
//! cracks the glass. `crate::ambience` places and schedules it.
//!
//! - `frost`: the frost texture and its coverage mask.
//! - `paint`: drawing the scene with GPUI's paint primitives.
//! - `ornament`: the hand-traced frames of the ice panels.

mod frost;
mod ornament;
mod paint;

use std::{
    collections::HashMap,
    f32::consts::TAU,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{Bounds, Pixels, RenderImage, Styled, Window};

use crate::ambience::{BUBBLE_CORNERS, Ground, PANEL_CORNERS, Rng, Surface, View};
use frost::Frost;
use ornament::Ornaments;

/// How deep snow may pile on a surface's top edge.
fn depth(surface: Surface) -> f32 {
    match surface {
        Surface::Composer => 11.,
        Surface::StatusBar => 15.,
        Surface::Message(_) => 9.,
        Surface::TranscriptArea | Surface::TabBar | Surface::Sidebar => 0.,
    }
}

/// A slab of ice floating over the dusk: white gauze, a bright bevel along
/// the top, shade pooled at the bottom and a soft shadow below.
pub fn ice<E: Styled>(element: E, corners: [f32; 4], strong: bool) -> E {
    let (top, bottom) = if strong { (0.27, 0.18) } else { (0.20, 0.11) };
    let shadow = |color: gpui::Hsla, y: f32, blur: f32, inset: bool| gpui::BoxShadow {
        color,
        offset: gpui::point(gpui::px(0.), gpui::px(y)),
        blur_radius: gpui::px(blur),
        spread_radius: gpui::px(0.),
        inset,
    };
    element
        .rounded_tl(gpui::px(corners[0]))
        .rounded_tr(gpui::px(corners[1]))
        .rounded_br(gpui::px(corners[2]))
        .rounded_bl(gpui::px(corners[3]))
        .bg(gpui::linear_gradient(
            170.,
            gpui::linear_color_stop(gpui::hsla(0., 0., 1., top), 0.),
            gpui::linear_color_stop(gpui::hsla(0.71, 0.8, 0.92, bottom), 1.),
        ))
        .shadow(vec![
            shadow(gpui::hsla(0.70, 0.55, 0.17, 0.32), 16., 34., false),
            shadow(gpui::hsla(0.70, 0.55, 0.17, 0.16), 3., 8., false),
            shadow(gpui::hsla(0., 0., 1., 0.5), 1.5, 0., true),
            shadow(gpui::hsla(0.70, 0.45, 0.28, 0.2), -14., 22., true),
        ])
}

impl Sim {
    /// Far snow and the aurora, behind the interface.
    pub(crate) fn paint_back(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        paint::back(self, bounds, window);
    }

    /// Steps the scene against this frame's interface and paints the front.
    pub(crate) fn frame(&mut self, view: &View, covered: bool, frame: u64, bounds: Bounds<Pixels>, window: &mut Window) {
        self.area = view.area;
        self.tab_bottom = view.tab_bottom;
        self.step(&view.grounds);
        if !covered {
            self.ornaments.paint(&view.framed, view.area, frame, window);
            paint::front(self, &view.grounds, bounds, window);
        }
        for image in self.frost.take_stale().into_iter().chain(self.ornaments.sweep(frame)) {
            let _ = window.drop_image(image);
        }
    }

    pub(crate) fn set_thinking(&mut self, on: bool) {
        self.think_target = if on { 1. } else { 0. };
    }

    pub(crate) fn complete(&mut self) {
        self.aurora = 1.;
        self.wave = Some(-0.2);
    }

    pub(crate) fn into_images(self) -> Vec<Arc<RenderImage>> {
        self.crystals
            .into_iter()
            .chain(self.ornaments.into_images())
            .chain(self.frost.into_images())
            .collect()
    }
}

/// The snow lying on one surface, as heights in 2px columns.
struct Pack {
    heights: Vec<f32>,
    mesh: Option<paint::CapMesh>,
    depth: f32,
    spill: [f32; 2],
    left: f32,
    top: Option<f32>,
    seen: Instant,
}

const COLUMN: f32 = 2.;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Dust,
    Crystal,
    Bokeh,
}

struct Flake {
    kind: Kind,
    x: f32,
    y: f32,
    prev_y: f32,
    vx: f32,
    vy: f32,
    z: f32,
    r: f32,
    alpha: f32,
    fall: f32,
    phase: f32,
    sway_rate: f32,
    sway: f32,
    angle: f32,
    spin: f32,
}

struct Far {
    x: f32,
    y: f32,
    r: f32,
    alpha: f32,
    fall: f32,
    z: f32,
    phase: f32,
    sway_rate: f32,
}

#[derive(Clone, Copy, PartialEq)]
enum BitKind {
    Clump,
    Drop,
    Splash,
    Spark,
}

struct Bit {
    kind: BitKind,
    x: f32,
    y: f32,
    prev_y: f32,
    vx: f32,
    vy: f32,
    r: f32,
    life: f32,
    skip: Option<Surface>,
    age: f32,
}

struct Glint {
    x: f32,
    y: f32,
    life: f32,
}

struct Icicle {
    x: f32,
    length: f32,
    reach: f32,
    width: f32,
    bend: f32,
    drip: f32,
    growing: bool,
    /// Seconds of warmth from the pointer: the ice thins, runs, then snaps.
    heat: f32,
    mesh: Option<paint::IceMesh>,
}

impl Icicle {
    fn new(x: f32, length: f32, reach: f32, width: f32, bend: f32, drip: f32, growing: bool) -> Self {
        Self { x, length, reach, width, bend, drip, growing, heat: 0., mesh: None }
    }
}

/// The lower part of an icicle that snapped off, falling until it shatters.
struct Shard {
    x: f32,
    top: f32,
    length: f32,
    width: f32,
    bend: f32,
    vx: f32,
    vy: f32,
}

// Icicles never hang lower than this, nor stand closer than about this apart.
const ICICLE_LONGEST: f32 = 60.;
const ICICLE_SPACING: f32 = 18.;

/// A water drop on the glass, left where the pointer wiped the frost.
struct Bead {
    x: f32,
    y: f32,
    r: f32,
    vy: f32,
}

struct Crack {
    lines: Vec<Vec<(f32, f32)>>,
    center: (f32, f32),
    age: f32,
    healed: bool,
}

pub(crate) struct Sim {
    rng: Rng,
    last: Instant,
    dt: f32,
    t: f32,
    size: (f32, f32),
    flakes: Vec<Flake>,
    far: Vec<Far>,
    bits: Vec<Bit>,
    glints: Vec<Glint>,
    icicles: Vec<Icicle>,
    ridge: Option<paint::RidgeMesh>,
    icicle_width: f32,
    shards: Vec<Shard>,
    beads: Vec<Bead>,
    packs: HashMap<Surface, Pack>,
    newest_message: Option<usize>,
    think: f32,
    think_target: f32,
    aurora: f32,
    wave: Option<f32>,
    crack: Option<Crack>,
    frost: Frost,
    crystals: Vec<Arc<RenderImage>>,
    ornaments: Ornaments,
    pointer: Option<(f32, f32)>,
    last_pointer: Option<(f32, f32)>,
    last_move: Instant,
    area: Option<Bounds<Pixels>>,
    tab_bottom: Option<f32>,
}

impl Sim {
    pub(crate) fn new(size: (f32, f32)) -> Self {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos() as u64)
            ^ 0x9e37_79b9_7f4a_7c15;
        let mut sim = Self {
            rng: Rng::new(seed),
            last: Instant::now(),
            dt: 0.,
            t: 0.,
            size,
            flakes: Vec::new(),
            far: Vec::new(),
            bits: Vec::new(),
            glints: Vec::new(),
            icicles: Vec::new(),
            ridge: None,
            icicle_width: 0.,
            shards: Vec::new(),
            beads: Vec::new(),
            packs: HashMap::new(),
            newest_message: None,
            think: 0.,
            think_target: 0.,
            aurora: 0.,
            wave: None,
            crack: None,
            frost: Frost::new(seed.rotate_left(17)),
            crystals: paint::crystal_sprites(),
            ornaments: Ornaments::default(),
            pointer: None,
            last_pointer: None,
            last_move: Instant::now(),
            area: None,
            tab_bottom: None,
        };
        sim.populate();
        sim
    }

    fn populate(&mut self) {
        let area = (self.size.0 * self.size.1 / 1_000_000.).max(0.3);
        let near = (260. * area).clamp(120., 560.) as usize;
        let far = (330. * area).clamp(140., 700.) as usize;
        while self.flakes.len() < near {
            let flake = self.flake(false);
            self.flakes.push(flake);
        }
        self.flakes.truncate(near);
        while self.far.len() < far {
            let flake = self.far_flake(false);
            self.far.push(flake);
        }
        self.far.truncate(far);
    }

    fn flake(&mut self, from_top: bool) -> Flake {
        let rng = &mut self.rng;
        let pick = rng.next();
        let (kind, z, r, alpha, fall) = if pick < 0.04 {
            (Kind::Bokeh, 1., 7. + rng.next() * 11., 0.1 + rng.next() * 0.14, 2.2 + rng.next() * 1.4)
        } else if pick < 0.16 {
            let z = 0.7 + rng.next() * 0.25;
            (Kind::Crystal, z, 2.6 + rng.next() * 2.4, 0.75 + rng.next() * 0.25, 0.8 + rng.next() * 0.7)
        } else {
            let z = 0.3 + rng.next() * 0.5;
            (Kind::Dust, z, 0.7 + z * 1.9, 0.4 + z * 0.55, 0.45 + z * 1.3)
        };
        let (width, height) = self.size;
        let y = if from_top { -20. - rng.next() * 60. } else { rng.next() * height };
        Flake {
            kind,
            x: rng.next() * (width + 120.) - 60.,
            y,
            prev_y: y,
            vx: 0.,
            vy: fall,
            z,
            r,
            alpha,
            fall,
            phase: rng.next() * TAU,
            sway_rate: 0.5 + rng.next() * 1.5,
            sway: 0.3 + rng.next(),
            angle: rng.next() * TAU,
            spin: rng.spread(0.035),
        }
    }

    fn far_flake(&mut self, from_top: bool) -> Far {
        let rng = &mut self.rng;
        let (width, height) = self.size;
        Far {
            x: rng.next() * (width + 100.) - 50.,
            y: if from_top { -8. } else { rng.next() * height },
            r: 0.35 + rng.next() * 0.8,
            alpha: 0.28 + rng.next() * 0.42,
            fall: 0.2 + rng.next() * 0.5,
            z: 0.1 + rng.next() * 0.25,
            phase: rng.next() * TAU,
            sway_rate: 0.4 + rng.next(),
        }
    }

    fn wind(&self) -> f32 {
        let t = self.t;
        let gust = (t * 0.23).sin() + 0.6 * (t * 0.61 + 1.3).sin() + 0.25 * (t * 1.7 + 0.4).sin();
        0.2 + gust * 0.32 + self.think * 2.1
    }

    pub(crate) fn tick(&mut self, size: (f32, f32), window: &Window) {
        let now = Instant::now();
        self.dt = (now - self.last).as_secs_f32().min(0.05);
        self.last = now;
        self.t += self.dt;
        if size != self.size {
            self.size = size;
            self.populate();
        }
        let pointer = window.is_window_hovered().then(|| {
            let position = window.mouse_position();
            (f32::from(position.x), f32::from(position.y))
        });
        if pointer.is_some() && pointer != self.pointer {
            self.last_move = now;
        }
        self.last_pointer = self.pointer;
        self.pointer = pointer;
        let k = self.dt * 60.;
        self.think += (self.think_target - self.think) * (0.03 * k).min(1.);
        self.aurora = (self.aurora - 0.0035 * k).max(0.);
        if let Some(wave) = &mut self.wave {
            *wave += 0.006 * k;
            if *wave > 1.4 {
                self.wave = None;
            }
        }
        let wind = self.wind();
        let (width, height) = self.size;
        for index in 0..self.far.len() {
            let flake = &mut self.far[index];
            flake.y += flake.fall * k * (1. + self.think * 0.3);
            flake.x += (wind * flake.z * 1.6 + (self.t * flake.sway_rate + flake.phase).sin() * 0.25) * k;
            if flake.x > width + 50. {
                flake.x -= width + 100.;
            } else if flake.x < -50. {
                flake.x += width + 100.;
            }
            if flake.y > height + 5. {
                self.far[index] = self.far_flake(true);
            }
        }
    }

    fn step(&mut self, grounds: &[Ground]) {
        let k = self.dt * 60.;
        self.settle_packs(grounds);
        self.step_flakes(grounds, k);
        self.step_bits(grounds, k);
        self.step_icicles(k);
        self.step_shards(grounds, k);
        self.step_glints(grounds, k);
        self.step_glass(k);
    }

    fn settle_packs(&mut self, grounds: &[Ground]) {
        let now = Instant::now();
        for ground in grounds {
            let depth = depth(ground.surface);
            let columns = (ground.width / COLUMN).ceil().max(1.) as usize;
            let fresh = match ground.surface {
                Surface::Message(row) => {
                    let newest = self.newest_message.is_some_and(|newest| row > newest);
                    self.newest_message = Some(self.newest_message.map_or(row, |newest| newest.max(row)));
                    newest
                }
                _ => false,
            };
            let rng = &mut self.rng;
            let pack = self.packs.entry(ground.surface).or_insert_with(|| Pack {
                heights: (0..columns)
                    .map(|column| {
                        if fresh {
                            0.
                        } else {
                            let c = column as f32;
                            depth * (0.42 + 0.2 * (c * 0.07 + rng.next()).sin() + 0.08 * (c * 0.31).sin())
                        }
                    })
                    .collect(),
                mesh: None,
                depth,
                spill: [0.; 2],
                left: ground.left,
                top: None,
                seen: now,
            });
            pack.seen = now;
            pack.left = ground.left;
            if pack.heights.len() != columns {
                let old = std::mem::take(&mut pack.heights);
                pack.heights = (0..columns)
                    .map(|column| old[column * old.len() / columns])
                    .collect();
            }
            if let Some(previous) = pack.top {
                let moved = (ground.top - previous).abs();
                if moved > 1.5 {
                    spill(pack, ground, (moved * 0.04).min(0.7), 5, &mut self.rng, &mut self.bits);
                }
            }
            pack.top = Some(ground.top);
            relax(pack, ground, &mut self.rng, &mut self.bits);
            if let Some((x, y)) = self.pointer
                && (ground.top - y).abs() < 56.
            {
                for (column, height) in pack.heights.iter_mut().enumerate() {
                    let distance = (ground.left + column as f32 * COLUMN - x).abs();
                    if distance < 46. {
                        *height = (*height - 0.07 * self.dt * 60. * (1. - distance / 46.)).max(0.);
                    }
                }
            }
        }
        self.packs.retain(|_, pack| {
            if pack.seen != now {
                pack.mesh = None;
            }
            now.duration_since(pack.seen) < Duration::from_secs(20)
        });
    }

    fn step_flakes(&mut self, grounds: &[Ground], k: f32) {
        let wind = self.wind();
        let vortex = grounds
            .iter()
            .find(|ground| ground.surface == Surface::Composer)
            .map(|ground| (ground.left + ground.width * 0.55, ground.top - 170.));
        let (width, height) = self.size;
        for index in 0..self.flakes.len() {
            let t = self.t;
            let think = self.think;
            let pointer = self.pointer;
            let flake = &mut self.flakes[index];
            let target_x = wind * (0.5 + flake.z) + (t * flake.sway_rate + flake.phase).sin() * flake.sway * flake.z;
            let target_y = flake.fall * (1. + think * 0.25) + (t * flake.sway_rate * 0.7 + flake.phase).cos() * 0.15;
            let ease = (0.045 * k).min(1.);
            flake.vx += (target_x - flake.vx) * ease;
            flake.vy += (target_y - flake.vy) * ease;
            if think > 0.02
                && let Some((cx, cy)) = vortex
            {
                let dx = flake.x - cx;
                let dy = (flake.y - cy) * 1.6;
                let distance = dx.hypot(dy) + 1.;
                if distance < 300. {
                    let force = think * 1.9 * (1. - distance / 300.);
                    flake.vx += (-dy / distance * force - dx / distance * force * 0.12) * k * 0.4;
                    flake.vy += (dx / distance * force * 0.55 - force * 0.35) * k * 0.4;
                }
            }
            let mut melted = false;
            if flake.kind != Kind::Bokeh
                && let Some((px, py)) = pointer
            {
                let dx = flake.x - px;
                let dy = flake.y - py;
                let distance = dx.hypot(dy) + 0.01;
                if distance < 95. {
                    let force = (1. - distance / 95.) * 1.5;
                    flake.vx += dx / distance * force * 0.22 * k;
                    flake.vy += dy / distance * force * 0.12 * k;
                }
                if distance < 30. {
                    flake.r *= 0.93f32.powf(k);
                    melted = flake.r < 0.35;
                }
            }
            flake.prev_y = flake.y;
            flake.x += flake.vx * k;
            flake.y += flake.vy * k;
            flake.angle += flake.spin * k * (1. + think * 3.);
            if flake.x > width + 60. {
                flake.x -= width + 120.;
            } else if flake.x < -60. {
                flake.x += width + 120.;
            }
            let landed = flake.kind != Kind::Bokeh
                && flake.z > 0.45
                && land(grounds, &self.packs, flake.x, flake.prev_y, flake.y, None).is_some_and(|ground| {
                    let amount = 0.45 + flake.r * flake.r * 0.35;
                    let pack = self.packs.get_mut(&ground.surface).expect("land found it");
                    deposit(pack, &ground, flake.x, amount);
                    true
                });
            if melted || landed || flake.y > height + 20. {
                self.flakes[index] = self.flake(true);
            }
        }
    }

    fn step_bits(&mut self, grounds: &[Ground], k: f32) {
        let height = self.size.1;
        let mut splashes = Vec::new();
        self.bits.retain_mut(|bit| {
            match bit.kind {
                BitKind::Spark => {
                    bit.life -= 0.022 * k;
                    bit.x += bit.vx * k;
                    bit.y += bit.vy * k;
                    bit.vx *= 0.96f32.powf(k);
                    bit.vy = bit.vy * 0.96f32.powf(k) + 0.02 * k;
                    return bit.life > 0.;
                }
                BitKind::Splash => {
                    bit.life -= 0.05 * k;
                    bit.x += bit.vx * k;
                    bit.y += bit.vy * k;
                    bit.vy += 0.16 * k;
                    return bit.life > 0.;
                }
                BitKind::Clump | BitKind::Drop => {}
            }
            bit.age += k;
            bit.prev_y = bit.y;
            bit.vy += if bit.kind == BitKind::Drop { 0.2 } else { 0.13 } * k;
            bit.vx *= 0.995;
            bit.x += bit.vx * k;
            bit.y += bit.vy * k;
            let skip = bit.skip.filter(|_| bit.age < 30.);
            if let Some(ground) = land(grounds, &self.packs, bit.x, bit.prev_y, bit.y, skip) {
                let pack = self.packs.get_mut(&ground.surface).expect("land found it");
                if bit.kind == BitKind::Drop {
                    let column = ((bit.x - ground.left) / COLUMN) as isize;
                    for offset in -2..=2 {
                        if let Some(height) = pack.heights.get_mut((column + offset).max(0) as usize) {
                            *height = (*height - 0.9).max(0.);
                        }
                    }
                    splashes.push((bit.x, bit.y - 1.));
                } else {
                    deposit(pack, &ground, bit.x, bit.r * bit.r * 0.9);
                }
                return false;
            }
            bit.y < height + 10.
        });
        for (x, y) in splashes {
            for _ in 0..5 {
                let vx = self.rng.spread(2.2);
                let vy = -1. - self.rng.next() * 1.6;
                self.bits.push(Bit::new(BitKind::Splash, x, y, vx, vy, 1.3));
            }
        }
    }

    fn step_icicles(&mut self, k: f32) {
        let Some(bottom) = self.tab_bottom else {
            return;
        };
        let width = self.size.0;
        if (width - self.icicle_width).abs() > 1. {
            self.icicle_width = width;
            self.icicles.clear();
            let mut x = 14.;
            while x < width - 14. {
                let reach = 5. + self.rng.next().powf(2.2) * 34.;
                let length = reach * (0.5 + self.rng.next() * 0.4);
                let icicle_width = 2. + self.rng.next() * 3.6;
                let bend = self.rng.spread(2.);
                let drip = self.rng.next();
                self.icicles.push(Icicle::new(x, length, reach, icicle_width, bend, drip, false));
                x += 10. + self.rng.next() * 42.;
            }
        }
        let boost = 1. + self.aurora;
        let pointer = self.pointer;
        let dt = self.dt;
        for icicle in &mut self.icicles {
            let rate = if icicle.growing { 0.035 } else { 0.0007 };
            icicle.length += (icicle.reach - icicle.length) * (rate * k).min(1.);
            if icicle.growing && icicle.reach - icicle.length < 0.6 {
                icicle.growing = false;
            }
            // Ice the agent grew thaws back over a few minutes.
            if !icicle.growing && icicle.reach > 30. {
                icicle.reach -= 0.003 * k;
            }
            let near = pointer.is_some_and(|(x, y)| {
                (x - icicle.x - icicle.bend * 0.5).abs() < icicle.width + 12.
                    && y > bottom - 18.
                    && y < bottom + icicle.length + 14.
            });
            icicle.heat = if near { icicle.heat + dt } else { (icicle.heat - dt * 0.5).max(0.) };
            let warmth = icicle.heat.min(1.);
            if warmth > 0. && icicle.length > 2. {
                icicle.length = (icicle.length - 0.05 * k * warmth).max(2.);
                icicle.reach = icicle.reach.min(icicle.length);
                icicle.growing = false;
            }
            if icicle.heat > 0.45 && icicle.length > 10. {
                let keep = icicle.length * (0.2 + self.rng.next() * 0.25);
                let fraction = keep / icicle.length;
                self.shards.push(Shard {
                    x: icicle.x + icicle.bend * fraction,
                    top: bottom + keep,
                    length: icicle.length - keep,
                    width: icicle.width * (1. - fraction * 0.6),
                    bend: icicle.bend * (1. - fraction),
                    vx: self.rng.spread(0.5),
                    vy: 0.3,
                });
                icicle.length = keep;
                icicle.reach = keep;
                icicle.heat = 0.;
            }
            if icicle.length > 8. || warmth > 0. {
                icicle.drip += self.rng.next() * (0.0035 * boost + 0.09 * warmth) * k;
                if icicle.drip > 1. {
                    icicle.drip = 0.;
                    let tip = bottom + icicle.length + 2.;
                    self.bits.push(Bit::new(BitKind::Drop, icicle.x + icicle.bend, tip, 0., 0.5, 1.4));
                }
            }
        }
    }

    /// Snapped ice falls and shatters on the first snow it meets.
    fn step_shards(&mut self, grounds: &[Ground], k: f32) {
        let height = self.size.1;
        let mut shattered = Vec::new();
        self.shards.retain_mut(|shard| {
            let tip_before = shard.top + shard.length;
            shard.vy += 0.24 * k;
            shard.x += shard.vx * k;
            shard.top += shard.vy * k;
            let tip = shard.top + shard.length;
            if let Some(ground) = land(grounds, &self.packs, shard.x + shard.bend, tip_before, tip, None) {
                shattered.push((shard.x + shard.bend, ground.top - 1., shard.length));
                return false;
            }
            shard.top < height + 10.
        });
        for (x, y, length) in shattered {
            for _ in 0..(6. + length * 0.35) as usize {
                let vx = self.rng.spread(3.4);
                let vy = -1.2 - self.rng.next() * 2.4;
                self.bits.push(Bit::new(BitKind::Splash, x, y, vx, vy, 1.3));
            }
            for _ in 0..3 {
                let (vx, vy) = (self.rng.spread(1.6), -0.4 - self.rng.next());
                self.bits.push(Bit::new(BitKind::Spark, x, y - 2., vx, vy, 1.));
            }
        }
    }

    fn step_glints(&mut self, grounds: &[Ground], k: f32) {
        for ground in grounds {
            if self.rng.next() >= 0.35 * k {
                continue;
            }
            let Some(pack) = self.packs.get(&ground.surface) else {
                continue;
            };
            let column = (self.rng.next() * pack.heights.len() as f32) as usize;
            let height = pack.heights[column];
            if height > 1.5 {
                self.glints.push(Glint {
                    x: ground.left + column as f32 * COLUMN + 1.,
                    y: ground.top + 2. - height + self.rng.next() * (height - 1.).min(3.),
                    life: 1.,
                });
            }
        }
        self.glints.retain_mut(|glint| {
            glint.life -= 0.035 * k;
            glint.life > 0.
        });
    }

    fn step_glass(&mut self, k: f32) {
        let size = self.size;
        let idle = self.last_move.elapsed().as_secs_f32();
        self.frost.grow(self.dt, size, idle);
        if let Some(pointer) = self.pointer {
            self.frost.wipe(pointer, size);
            let moved = self
                .last_pointer
                .is_some_and(|(x, y)| (pointer.0 - x).hypot(pointer.1 - y) > 2.);
            if moved && self.beads.len() < 70 && self.rng.next() < 0.16 {
                self.beads.push(Bead {
                    x: pointer.0 + self.rng.spread(44.),
                    y: pointer.1 + 14. + self.rng.next() * 16.,
                    r: 1.1 + self.rng.next() * 1.8,
                    vy: 0.,
                });
            }
        }
        for bead in &mut self.beads {
            let from = bead.y;
            if self.rng.next() < 0.03 * k {
                bead.vy = 0.5 + self.rng.next() * 1.3 * bead.r / 2.;
            }
            bead.vy *= 0.94f32.powf(k);
            bead.y += bead.vy * k;
            bead.x += self.rng.spread(0.15);
            bead.r -= 0.0012 * k;
            if bead.vy > 0.05 {
                self.frost.streak(bead.x, from, bead.y, size);
            }
        }
        self.beads.retain(|bead| bead.y < size.1 && bead.r > 0.5);
        if let Some(crack) = &mut self.crack {
            crack.age += self.dt;
            if crack.age > 2.4 && !crack.healed {
                crack.healed = true;
                self.frost.freeze(crack.center, 280., 0.5, size);
            }
            if crack.age > 4.8 {
                self.crack = None;
            }
        }
    }

    pub(crate) fn tool_call(&mut self) {
        let Some(bottom) = self.tab_bottom else {
            return;
        };
        for _ in 0..5 {
            if self.icicles.is_empty() {
                break;
            }
            let index = (self.rng.next() * self.icicles.len() as f32) as usize;
            let icicle = &mut self.icicles[index];
            icicle.reach = (icicle.reach + 10. + self.rng.next() * 14.).min(ICICLE_LONGEST);
            icicle.growing = true;
        }
        let room = (self.size.0 / ICICLE_SPACING) as usize;
        for _ in 0..2 {
            if self.icicles.len() >= room {
                break;
            }
            let x = 14. + self.rng.next() * (self.size.0 - 28.);
            let reach = 12. + self.rng.next() * 24.;
            let width = 2. + self.rng.next() * 3.;
            let bend = self.rng.spread(2.);
            self.icicles.push(Icicle::new(x, 0., reach, width, bend, 0., true));
        }
        let mut sparks = Vec::new();
        for icicle in self.icicles.iter().filter(|icicle| icicle.growing) {
            for _ in 0..5 {
                sparks.push((icicle.x + self.rng.spread(8.), bottom + icicle.length * self.rng.next()));
            }
        }
        for (x, y) in sparks {
            let (vx, vy) = (self.rng.spread(0.6), self.rng.spread(0.6));
            self.bits.push(Bit::new(BitKind::Spark, x, y, vx, vy, 1.));
        }
    }

    pub(crate) fn crack(&mut self) {
        let (width, height) = self.size;
        let (left, top, w, h) = self.area.map_or((0., 0., width, height), |area| {
            (
                f32::from(area.left()),
                f32::from(area.top()),
                f32::from(area.size.width),
                f32::from(area.size.height),
            )
        });
        let center = (
            left + w * (0.35 + self.rng.next() * 0.3),
            top + h * (0.3 + self.rng.next() * 0.3),
        );
        let mut lines = Vec::new();
        for ray in 0..12 {
            let angle = ray as f32 / 12. * TAU + self.rng.next() * 0.35;
            let length = 80. + self.rng.next() * 240.;
            crack_ray(&mut self.rng, &mut lines, center, angle, length, 2);
        }
        for radius in [24. + self.rng.next() * 8., 58. + self.rng.next() * 18., 110. + self.rng.next() * 30.] {
            let mut previous: Option<(f32, f32)> = None;
            let mut angle = 0.;
            while angle <= TAU + 0.01 {
                let r = radius * (0.85 + self.rng.next() * 0.3);
                let point = (center.0 + angle.cos() * r, center.1 + angle.sin() * r);
                if let Some(previous) = previous
                    && self.rng.next() < 0.72
                {
                    lines.push(vec![previous, point]);
                }
                previous = Some(point);
                angle += 0.16 + self.rng.next() * 0.1;
            }
        }
        self.crack = Some(Crack { lines, center, age: 0., healed: false });
        for _ in 0..40 {
            let angle = self.rng.next() * TAU;
            let speed = 1. + self.rng.next() * 3.;
            self.bits.push(Bit::new(BitKind::Spark, center.0, center.1, angle.cos() * speed, angle.sin() * speed, 1.));
        }
        // The jolt shakes half the snow off every surface.
        for (surface, pack) in &mut self.packs {
            let Some(top) = pack.top else {
                continue;
            };
            let ground = Ground {
                surface: *surface,
                left: pack.left,
                top,
                width: pack.heights.len() as f32 * COLUMN,
            };
            spill(pack, &ground, 0.5, 4, &mut self.rng, &mut self.bits);
        }
    }
}

impl Bit {
    fn new(kind: BitKind, x: f32, y: f32, vx: f32, vy: f32, r: f32) -> Self {
        Self { kind, x, y, prev_y: y, vx, vy, r, life: 1., skip: None, age: 0. }
    }
}

fn crack_ray(
    rng: &mut Rng,
    lines: &mut Vec<Vec<(f32, f32)>>,
    from: (f32, f32),
    mut angle: f32,
    length: f32,
    depth: u8,
) {
    let mut point = from;
    let mut line = vec![point];
    for _ in 0..(length / 9.).ceil() as usize {
        angle += rng.spread(0.2);
        point = (point.0 + angle.cos() * 9., point.1 + angle.sin() * 9.);
        line.push(point);
        if depth > 0 && rng.next() < 0.12 {
            let turn = if rng.next() < 0.5 { -1. } else { 1. } * (0.45 + rng.next() * 0.6);
            let branch = length * (0.25 + rng.next() * 0.3);
            crack_ray(rng, lines, point, angle + turn, branch, depth - 1);
        }
    }
    lines.push(line);
}

/// The surface a falling particle crosses this frame, if any.
fn land(
    grounds: &[Ground],
    packs: &HashMap<Surface, Pack>,
    x: f32,
    from: f32,
    to: f32,
    skip: Option<Surface>,
) -> Option<Ground> {
    grounds.iter().copied().find(|ground| {
        if Some(ground.surface) == skip || x <= ground.left + 1. || x >= ground.left + ground.width - 1. {
            return false;
        }
        let Some(pack) = packs.get(&ground.surface) else {
            return false;
        };
        let column = ((x - ground.left) / COLUMN) as usize;
        let surface = ground.top + 1. - pack.heights.get(column).copied().unwrap_or(0.);
        from <= surface && to >= surface
    })
}

fn deposit(pack: &mut Pack, ground: &Ground, x: f32, amount: f32) {
    let center = ((x - ground.left) / COLUMN).round() as isize;
    let weights: [f32; 7] = std::array::from_fn(|i| (-((i as f32 - 3.).powi(2)) / 4.).exp());
    let total: f32 = weights.iter().sum();
    for (offset, weight) in weights.iter().enumerate() {
        let column = center + offset as isize - 3;
        if let Some(height) = usize::try_from(column).ok().and_then(|column| pack.heights.get_mut(column)) {
            *height = (*height + amount * weight / total).min(pack.depth);
        }
    }
}

/// Snow slides until no step is steeper than it holds, thins out towards the
/// ends, and what slides over an end falls off as a clump.
fn relax(pack: &mut Pack, ground: &Ground, rng: &mut Rng, bits: &mut Vec<Bit>) {
    let heights = &mut pack.heights;
    let count = heights.len();
    for column in 0..count.saturating_sub(1) {
        let step = heights[column] - heights[column + 1];
        if step.abs() > 0.85 {
            let moved = (step.abs() - 0.85) * 0.5 * step.signum();
            heights[column] -= moved;
            heights[column + 1] += moved;
        }
    }
    for (column, height) in heights.iter_mut().enumerate() {
        let from_end = column.min(count - 1 - column) as f32 * COLUMN;
        let hold = pack.depth.min(1. + from_end * 0.3);
        if *height > hold {
            pack.spill[usize::from(column >= count / 2)] += *height - hold;
            *height = hold;
        }
    }
    for side in 0..2 {
        if pack.spill[side] > 2.4 {
            pack.spill[side] = 0.;
            let (x, push) = if side == 0 {
                (ground.left - 1., -0.3 - rng.next() * 0.4)
            } else {
                (ground.left + ground.width + 1., 0.3 + rng.next() * 0.4)
            };
            let mut clump = Bit::new(BitKind::Clump, x, ground.top - 2., push, 0., 1.1 + rng.next() * 1.3);
            clump.skip = Some(ground.surface);
            bits.push(clump);
        }
    }
}

/// Knocks `fraction` of the snow off in clumps of `stride` columns.
fn spill(pack: &mut Pack, ground: &Ground, fraction: f32, stride: usize, rng: &mut Rng, bits: &mut Vec<Bit>) {
    let count = pack.heights.len();
    for start in (0..count).step_by(stride) {
        if pack.heights[start] < 1.2 {
            continue;
        }
        let mut amount = 0.;
        for height in &mut pack.heights[start..(start + stride).min(count)] {
            let lost = *height * fraction;
            *height -= lost;
            amount += lost;
        }
        let x = ground.left + start as f32 * COLUMN + rng.next() * stride as f32;
        let y = ground.top - pack.heights[start] - 1.;
        let mut clump = Bit::new(BitKind::Clump, x, y, rng.spread(1.2), -rng.next() * 1.8, (0.7 + f32::sqrt(amount) * 0.55).min(3.4));
        clump.skip = Some(ground.surface);
        bits.push(clump);
    }
}
