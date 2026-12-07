//! The 冬夜 theme's live layer: snow falling behind and in front of the
//! window, settling on the composer, the status bar and the user's messages,
//! icicles under the tab strip, and frost the pointer can wipe off. The agent
//! drives the weather: a running turn raises the wind, tool calls grow the
//! icicles, a finished turn sends an aurora across, a failed one cracks the
//! glass.
//!
//! - `frost`: the frost texture and its coverage mask.
//! - `paint`: drawing the scene with GPUI's paint primitives.
//!
//! Elements mark where snow can settle with [`anchor`]. Every frame the back
//! layer (inside the workspace background) advances the clock, the anchors
//! record their bounds while the window prepaints, and the front [`Layer`]
//! steps the simulation and paints it. GPUI runs on one thread, so the scene
//! is a thread-local.

mod frost;
mod paint;

use std::{
    cell::RefCell,
    collections::HashMap,
    f32::consts::TAU,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    App, Bounds, Context, IntoElement, Pixels, Render, RenderImage, Styled, WeakEntity, Window,
    canvas,
};

use frost::Frost;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Surface {
    /// The conversation pane; user messages outside it are not drawn.
    TranscriptArea,
    /// Icicles hang from its lower edge.
    TabBar,
    Composer,
    StatusBar,
    /// A user message, by transcript row.
    Message(usize),
}

impl Surface {
    /// How deep snow may pile on the surface's top edge.
    fn depth(self) -> f32 {
        match self {
            Self::Composer => 11.,
            Self::StatusBar => 15.,
            Self::Message(_) => 9.,
            Self::TranscriptArea | Self::TabBar => 0.,
        }
    }
}

/// Small deterministic generator; the weather needs no more.
pub(crate) struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed | 1)
    }

    /// Uniform in `[0, 1)`.
    pub fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }

    fn spread(&mut self, width: f32) -> f32 {
        (self.next() - 0.5) * width
    }
}

#[derive(Clone, Copy)]
struct Anchor {
    bounds: Bounds<Pixels>,
    frame: u64,
    generation: u64,
}

#[derive(Default)]
struct Scene {
    enabled: bool,
    frame: u64,
    /// Bumped whenever the transcript view lays out again. A cached transcript
    /// skips its anchors, and their last bounds stay valid until it re-renders.
    generation: u64,
    anchors: HashMap<Surface, Anchor>,
    sim: Option<Sim>,
    retired: Vec<Arc<RenderImage>>,
    timer_pending: bool,
}

thread_local! {
    static SCENE: RefCell<Scene> = RefCell::default();
}

fn with<R>(f: impl FnOnce(&mut Scene) -> R) -> R {
    SCENE.with(|scene| f(&mut scene.borrow_mut()))
}

pub fn set_enabled(on: bool) {
    with(|scene| {
        if scene.enabled == on {
            return;
        }
        scene.enabled = on;
        if !on {
            if let Some(sim) = scene.sim.take() {
                scene.retired.extend(sim.frost.into_images());
            }
            scene.anchors.clear();
        }
    });
}

pub fn enabled() -> bool {
    with(|scene| scene.enabled)
}

pub fn set_thinking(on: bool) {
    with(|scene| {
        if let Some(sim) = &mut scene.sim {
            sim.think_target = if on { 1. } else { 0. };
        }
    });
}

pub fn tool_call() {
    with(|scene| {
        if let Some(sim) = &mut scene.sim {
            sim.tool_call();
        }
    });
}

pub fn complete() {
    with(|scene| {
        if let Some(sim) = &mut scene.sim {
            sim.aurora = 1.;
            sim.wave = Some(-0.2);
        }
    });
}

pub fn error() {
    with(|scene| {
        if let Some(sim) = &mut scene.sim {
            sim.crack();
        }
    });
}

/// Records the bounds of the element it is placed in (which must be
/// positioned) as `surface`.
pub fn anchor(surface: Surface) -> impl IntoElement {
    canvas(
        move |bounds, _, _| {
            with(|scene| {
                let anchor = Anchor {
                    bounds,
                    frame: scene.frame,
                    generation: scene.generation,
                };
                scene.anchors.insert(surface, anchor);
            })
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Placed first in the transcript view: marks that it laid out again.
pub fn transcript_root() -> impl IntoElement {
    canvas(|_, _, _| with(|scene| scene.generation += 1), |_, _, _, _| {})
        .absolute()
        .top_0()
        .left_0()
        .size_0()
}

/// Far snow and the aurora, painted behind the interface.
pub fn back_layer() -> impl IntoElement {
    canvas(
        |_, window, _| with(|scene| scene.tick(window)),
        |bounds, (), window, _| {
            with(|scene| {
                if let Some(sim) = &scene.sim {
                    paint::back(sim, bounds, window);
                }
            })
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// The front of the scene, as its own view so that animating it repaints the
/// window without invalidating the desktop's cached views.
pub struct Layer;

impl Render for Layer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layer = cx.entity().downgrade();
        canvas(
            |_, _, _| {},
            move |bounds, (), window, cx| {
                let animate = with(|scene| {
                    for image in scene.retired.drain(..) {
                        let _ = window.drop_image(image);
                    }
                    scene.enabled && {
                        scene.paint_front(bounds, window);
                        true
                    }
                });
                if animate {
                    keep_animating(layer, window, cx);
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}

fn keep_animating(layer: WeakEntity<Layer>, window: &mut Window, cx: &mut App) {
    if window.is_window_active() {
        window.request_animation_frame();
        return;
    }
    // A window in the background keeps snowing at a lower rate.
    if with(|scene| std::mem::replace(&mut scene.timer_pending, true)) {
        return;
    }
    let timer = cx.background_executor().timer(Duration::from_millis(66));
    cx.spawn(async move |cx| {
        timer.await;
        with(|scene| scene.timer_pending = false);
        let _ = layer.update(cx, |_, cx| cx.notify());
    })
    .detach();
}

impl Scene {
    fn tick(&mut self, window: &Window) {
        let size = window.viewport_size();
        let size = (f32::from(size.width), f32::from(size.height));
        let sim = self.sim.get_or_insert_with(|| Sim::new(size));
        if sim.ticked == Some(self.frame) {
            return;
        }
        sim.ticked = Some(self.frame);
        sim.tick(size, window);
    }

    fn paint_front(&mut self, bounds: Bounds<Pixels>, window: &mut Window) {
        self.tick(window);
        let frame = self.frame;
        let generation = self.generation;
        let current = |surface: &Surface, anchor: &Anchor| match surface {
            Surface::Message(_) => anchor.generation == generation,
            _ => anchor.frame == frame,
        };
        let mut area = None;
        let mut grounds = Vec::new();
        let mut tab_bottom = None;
        for (surface, anchor) in &self.anchors {
            if !current(surface, anchor) {
                continue;
            }
            let b = anchor.bounds;
            match surface {
                Surface::TranscriptArea => area = Some(b),
                Surface::TabBar => tab_bottom = Some(f32::from(b.bottom())),
                _ => grounds.push(Ground {
                    surface: *surface,
                    left: f32::from(b.left()),
                    top: f32::from(b.top()),
                    width: f32::from(b.size.width),
                }),
            }
        }
        let composer_top = grounds
            .iter()
            .find(|ground| ground.surface == Surface::Composer)
            .map(|ground| ground.top);
        grounds.retain(|ground| match ground.surface {
            Surface::Message(_) => area.is_some_and(|area| {
                let floor = composer_top.unwrap_or(f32::from(area.bottom()));
                ground.top >= f32::from(area.top()) + 2. && ground.top <= floor - 24.
            }),
            _ => true,
        });
        self.anchors.retain(|surface, anchor| {
            current(surface, anchor) || frame.saturating_sub(anchor.frame) < 600
        });
        let sim = self.sim.as_mut().expect("ticked above");
        sim.area = area;
        sim.tab_bottom = tab_bottom;
        sim.step(&grounds);
        paint::front(sim, &grounds, bounds, window);
        for image in sim.frost.take_stale() {
            let _ = window.drop_image(image);
        }
        self.frame += 1;
    }
}

/// A surface snow can settle on this frame.
#[derive(Clone, Copy)]
struct Ground {
    surface: Surface,
    left: f32,
    top: f32,
    width: f32,
}

/// The snow lying on one surface, as heights in 2px columns.
struct Pack {
    heights: Vec<f32>,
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
}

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

struct Sim {
    rng: Rng,
    last: Instant,
    ticked: Option<u64>,
    dt: f32,
    t: f32,
    size: (f32, f32),
    flakes: Vec<Flake>,
    far: Vec<Far>,
    bits: Vec<Bit>,
    glints: Vec<Glint>,
    icicles: Vec<Icicle>,
    icicle_width: f32,
    beads: Vec<Bead>,
    packs: HashMap<Surface, Pack>,
    newest_message: Option<usize>,
    think: f32,
    think_target: f32,
    aurora: f32,
    wave: Option<f32>,
    crack: Option<Crack>,
    frost: Frost,
    pointer: Option<(f32, f32)>,
    last_pointer: Option<(f32, f32)>,
    last_move: Instant,
    area: Option<Bounds<Pixels>>,
    tab_bottom: Option<f32>,
}

impl Sim {
    fn new(size: (f32, f32)) -> Self {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos() as u64)
            ^ 0x9e37_79b9_7f4a_7c15;
        let mut sim = Self {
            rng: Rng::new(seed),
            last: Instant::now(),
            ticked: None,
            dt: 0.,
            t: 0.,
            size,
            flakes: Vec::new(),
            far: Vec::new(),
            bits: Vec::new(),
            glints: Vec::new(),
            icicles: Vec::new(),
            icicle_width: 0.,
            beads: Vec::new(),
            packs: HashMap::new(),
            newest_message: None,
            think: 0.,
            think_target: 0.,
            aurora: 0.,
            wave: None,
            crack: None,
            frost: Frost::new(seed.rotate_left(17)),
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

    fn tick(&mut self, size: (f32, f32), window: &Window) {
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
        self.step_glints(grounds, k);
        self.step_glass(k);
    }

    fn settle_packs(&mut self, grounds: &[Ground]) {
        let now = Instant::now();
        for ground in grounds {
            let depth = ground.surface.depth();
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
        self.packs
            .retain(|_, pack| now.duration_since(pack.seen) < Duration::from_secs(20));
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
                self.icicles.push(Icicle {
                    x,
                    length: reach * (0.5 + self.rng.next() * 0.4),
                    reach,
                    width: 2. + self.rng.next() * 3.6,
                    bend: self.rng.spread(2.),
                    drip: self.rng.next(),
                    growing: false,
                });
                x += 10. + self.rng.next() * 42.;
            }
        }
        let boost = 1. + self.aurora;
        for icicle in &mut self.icicles {
            let rate = if icicle.growing { 0.035 } else { 0.0007 };
            icicle.length += (icicle.reach - icicle.length) * (rate * k).min(1.);
            if icicle.growing && icicle.reach - icicle.length < 0.6 {
                icicle.growing = false;
            }
            if icicle.length > 8. {
                icicle.drip += self.rng.next() * 0.0035 * k * boost;
                if icicle.drip > 1. {
                    icicle.drip = 0.;
                    let tip = bottom + icicle.length + 2.;
                    self.bits.push(Bit::new(BitKind::Drop, icicle.x + icicle.bend, tip, 0., 0.5, 1.4));
                }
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

    fn tool_call(&mut self) {
        let Some(bottom) = self.tab_bottom else {
            return;
        };
        for _ in 0..5 {
            if self.icicles.is_empty() {
                break;
            }
            let index = (self.rng.next() * self.icicles.len() as f32) as usize;
            let icicle = &mut self.icicles[index];
            icicle.reach = (icicle.reach + 10. + self.rng.next() * 14.).min(78.);
            icicle.growing = true;
        }
        for _ in 0..2 {
            let x = 14. + self.rng.next() * (self.size.0 - 28.);
            let reach = 12. + self.rng.next() * 24.;
            let width = 2. + self.rng.next() * 3.;
            let bend = self.rng.spread(2.);
            self.icicles.push(Icicle { x, length: 0., reach, width, bend, drip: 0., growing: true });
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

    fn crack(&mut self) {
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
        let hold = pack.depth.min(1. + from_end * 0.55);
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
